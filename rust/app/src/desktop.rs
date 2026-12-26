use crate::i18n::t;
use std::{
    io,
    os::windows::ffi::OsStrExt,
    sync::{Arc, atomic::AtomicBool},
};

use eframe::egui::{self, RichText, Ui};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
            RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    App,
    ui::{DANGER, SECONDARY, semibold},
};

mod installer;
mod integration;
mod protocol;
mod update;
mod win;

use integration::{Bindings, ChannelActivation, Hotkey, Link, MAX_LINK, Notice, Shortcut, Target};
pub(crate) use integration::{DesktopMessage, Launch, Preferences};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("BackspaceNative");

#[derive(Default)]
pub(crate) struct Desktop {
    worker: Option<win::Worker>,
    tray_available: bool,
    hidden: bool,
    focused: bool,
    quitting: bool,
    enabled: Option<bool>,
    protocol: Option<bool>,
    error: Option<String>,
    hotkeys: Option<Bindings>,
    changing_hotkeys: bool,
    talk_registered: bool,
    talk_held: Arc<AtomicBool>,
    talk_session: Option<u64>,
    talk_generation: u64,
    pending_channel: Option<ChannelActivation>,
    pending_invite: Option<(String, Option<String>)>,
    updater: update::Updater,
}

pub(crate) fn exit_for_portable_update() -> Option<i32> {
    installer::run()
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: this wrapper owns the opened key handle.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn enabled() -> windows::core::Result<bool> {
    let mut length = 0;
    // SAFETY: the string literals and size pointer are valid throughout the call.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut length),
        )
    };
    match result {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND => Ok(false),
        error => {
            error.ok()?;
            Ok(false)
        }
    }
}

fn set_autostart(enable: bool, minimized: bool) -> Result<(), String> {
    let suffix = if minimized { " --hidden" } else { "" };
    let command = enable
        .then(|| executable_command(suffix))
        .transpose()
        .map_err(|error| error.to_string())?;
    reg_value(RUN, NAME, command.as_deref())
}

fn reg_value(path: PCWSTR, name: PCWSTR, value: Option<&[u8]>) -> Result<(), String> {
    let mut handle = HKEY::default();
    // SAFETY: inputs are NUL-terminated strings. The output handle slot remains live.
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            path,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut handle,
            None,
        )
    }
    .ok()
    .map_err(|error| error.to_string())?;
    let key = Key(handle);
    if let Some(bytes) = value {
        // SAFETY: the key and NUL-terminated UTF-16 value live throughout this call.
        unsafe { RegSetValueExW(key.0, name, None, REG_SZ, Some(bytes)) }
            .ok()
            .map_err(|error| error.to_string())
    } else {
        // SAFETY: the key and value name live throughout this call.
        let result = unsafe { RegDeleteValueW(key.0, name) };
        if result == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            result.ok().map_err(|error| error.to_string())
        }
    }
}

fn executable_command(suffix: &str) -> io::Result<Vec<u8>> {
    let exe = std::env::current_exe()?;
    let quote = '"' as u16;
    Ok(std::iter::once(quote)
        .chain(exe.as_os_str().encode_wide())
        .chain(std::iter::once(quote))
        .chain(suffix.encode_utf16())
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect())
}

pub(crate) fn render(ui: &mut Ui, app: &mut App) {
    let state = &mut app.desktop;
    if state.enabled.is_none() && state.error.is_none() {
        match enabled() {
            Ok(value) => state.enabled = Some(value),
            Err(error) => state.error = Some(error.to_string()),
        }
    }
    ui.label(RichText::new("Запуск Windows").font(semibold(16.0)));
    let mut enable = state.enabled.unwrap_or(false);
    let mut minimized = app.preferences.start_minimized;
    let changed = ui
        .checkbox(&mut enable, "Запускать Backspace при входе в Windows")
        .changed();
    let mode_changed = ui
        .add_enabled(
            enable,
            egui::Checkbox::new(
                &mut minimized,
                t("settings.desktop.autoLaunch.startMinimized.label"),
            ),
        )
        .changed();
    if changed || mode_changed {
        match set_autostart(enable, minimized) {
            Ok(()) => {
                state.enabled = Some(enable);
                state.error = None;
                app.preferences.start_minimized = minimized;
            }
            Err(error) => state.error = Some(error),
        }
    }
    ui.label(
        RichText::new(
            "Для автозапуска используется текущий EXE. После перемещения файла включите его снова.",
        )
        .color(SECONDARY),
    );
    ui.separator();
    let preferences = &mut app.preferences.desktop;
    ui.checkbox(
        &mut preferences.close_to_tray,
        "Сворачивать в область уведомлений при закрытии",
    );
    if ui
        .checkbox(
            &mut preferences.system_notifications,
            "Уведомления Windows о новых сообщениях",
        )
        .changed()
        && !preferences.system_notifications
        && let Some(worker) = &state.worker
    {
        let _ = worker.send(win::Command::Dismiss);
    }
    if state.protocol.is_none() {
        match protocol::registered() {
            Ok(value) => state.protocol = Some(value),
            Err(error) => state.error = Some(error.to_string()),
        }
    }
    let mut handler = state.protocol.unwrap_or(false);
    if ui
        .checkbox(
            &mut handler,
            "Предлагать Backspace Native для ссылок backspace://",
        )
        .changed()
    {
        match protocol::set_enabled(handler) {
            Ok(()) => {
                state.protocol = Some(handler);
                state.error = None;
            }
            Err(error) => state.error = Some(error),
        }
    }
    if state.protocol == Some(true) && ui.button("Приложения по умолчанию в Windows").clicked()
    {
        protocol::open_settings();
    }
    ui.separator();
    state
        .updater
        .render(ui, app.runtime.handle(), app.voice_channel.is_some());
    if let Some(error) = &state.error {
        ui.label(RichText::new(error).color(DANGER));
    }
}

pub(crate) fn keybinds(ui: &mut Ui, app: &mut App) {
    let state = &mut app.desktop;
    let preferences = &app.preferences.desktop;
    ui.label(RichText::new("Глобальные сочетания клавиш").font(semibold(16.0)));
    ui.label(
        RichText::new("Пример Ctrl+Alt+M. Оставьте поле пустым, чтобы снять назначение.")
            .color(SECONDARY),
    );
    let bindings = state
        .hotkeys
        .get_or_insert_with(|| preferences.hotkeys.clone());
    for (label, chord) in [
        ("Включить или выключить микрофон", &mut bindings.mute),
        ("Включить или выключить звук", &mut bindings.deafen),
        ("Удерживать для разговора", &mut bindings.talk),
        ("Включить или выключить камеру", &mut bindings.camera),
        ("Начать или остановить демонстрацию", &mut bindings.share),
        (t("voice.mobileCall.disconnect"), &mut bindings.disconnect),
    ] {
        ui.label(label);
        ui.add_enabled(
            !state.changing_hotkeys,
            egui::TextEdit::singleline(chord).char_limit(24),
        );
    }
    if ui
        .add_enabled(
            !state.changing_hotkeys && state.worker.is_some(),
            egui::Button::new("Применить сочетания"),
        )
        .clicked()
        && let Some(worker) = &state.worker
    {
        match worker.send(win::Command::Hotkeys(bindings.clone())) {
            Ok(()) => state.changing_hotkeys = true,
            Err(error) => state.error = Some(error),
        }
    }
    ui.separator();
    if let Some(error) = &state.error {
        ui.label(RichText::new(error).color(DANGER));
    }
}
