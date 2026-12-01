use std::{io, os::windows::ffi::OsStrExt};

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

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("BackspaceNative");

#[derive(Default)]
pub(crate) struct Desktop {
    enabled: Option<bool>,
    error: Option<String>,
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
    let command = enable
        .then(|| startup_command(minimized))
        .transpose()
        .map_err(|error| error.to_string())?;
    let mut handle = HKEY::default();
    // SAFETY: inputs are static strings. The output handle slot remains live.
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN,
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
    if let Some(command) = command {
        // SAFETY: the key is live and command is a nul-terminated UTF-16 string in registry byte order.
        unsafe { RegSetValueExW(key.0, NAME, None, REG_SZ, Some(&command)) }
            .ok()
            .map_err(|error| error.to_string())
    } else {
        // SAFETY: the key is live and the value name is a static string.
        let result = unsafe { RegDeleteValueW(key.0, NAME) };
        if result == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            result.ok().map_err(|error| error.to_string())
        }
    }
}

fn startup_command(minimized: bool) -> io::Result<Vec<u8>> {
    let exe = std::env::current_exe()?;
    let quote = '"' as u16;
    let suffix = if minimized { " --hidden" } else { "" };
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
            egui::Checkbox::new(&mut minimized, "Запускать свёрнутым"),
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
    if let Some(error) = &state.error {
        ui.label(RichText::new(error).color(DANGER));
    }
}
