use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::App;

use super::{Desktop, win};

pub(super) const MAX_LINK: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Bindings {
    pub(super) mute: String,
    pub(super) deafen: String,
    pub(super) talk: String,
    pub(super) camera: String,
    pub(super) share: String,
    pub(super) disconnect: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub(super) enum Hotkey {
    Mute = 1,
    Deafen,
    Talk,
    Camera,
    Share,
    Disconnect,
}

impl Hotkey {
    pub(super) const ALL: [Self; 6] = [
        Self::Mute,
        Self::Deafen,
        Self::Talk,
        Self::Camera,
        Self::Share,
        Self::Disconnect,
    ];
}

impl Bindings {
    pub(super) fn chord(&self, action: Hotkey) -> &str {
        match action {
            Hotkey::Mute => &self.mute,
            Hotkey::Deafen => &self.deafen,
            Hotkey::Talk => &self.talk,
            Hotkey::Camera => &self.camera,
            Hotkey::Share => &self.share,
            Hotkey::Disconnect => &self.disconnect,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub(super) close_to_tray: bool,
    pub(super) system_notifications: bool,
    pub(super) hotkeys: Bindings,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            system_notifications: true,
            hotkeys: Bindings::default(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Shortcut {
    pub(super) modifiers: u32,
    pub(super) key: u32,
}

impl Shortcut {
    pub(super) fn parse(value: &str) -> Result<Option<Self>, String> {
        let value = value.trim();
        if value.is_empty() {
            return Ok(None);
        }
        let invalid = || format!("Укажите сочетание клавиш, например Ctrl+Alt+M: {value}");
        let mut parts = value.split('+').map(str::trim).peekable();
        let mut modifiers = 0;
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                let key = part.to_ascii_uppercase();
                let key = match key.as_bytes() {
                    [key] if key.is_ascii_alphanumeric() && modifiers != 0 => u32::from(*key),
                    [b'F', ..] => key[1..]
                        .parse::<u32>()
                        .ok()
                        .filter(|number| (1..=24).contains(number) && *number != 12)
                        .map(|number| 0x6f + number)
                        .ok_or_else(invalid)?,
                    _ => return Err(invalid()),
                };
                return Ok(Some(Self { modifiers, key }));
            }
            let modifier = match part.to_ascii_lowercase().as_str() {
                "alt" => 1,
                "ctrl" => 2,
                "shift" => 4,
                _ => return Err(invalid()),
            };
            if modifiers & modifier != 0 {
                return Err(invalid());
            }
            modifiers |= modifier;
        }
        Err(invalid())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Link {
    Show,
    Channel {
        space: String,
        channel: String,
    },
    Invite {
        code: String,
        server: Option<String>,
    },
}

impl Link {
    pub(super) fn parse(value: &str) -> Option<Self> {
        if value.len() > MAX_LINK {
            return None;
        }
        let link = Url::parse(value).ok()?;
        if link.scheme() != "backspace"
            || !link.username().is_empty()
            || link.password().is_some()
            || link.port().is_some()
            || link.query().is_some()
            || link.fragment().is_some()
        {
            return None;
        }
        let parts = link
            .path()
            .strip_prefix('/')?
            .split('/')
            .collect::<Vec<_>>();
        let is_id = |id: &str| {
            !id.is_empty() && id.len() <= 32 && id.bytes().all(|byte| byte.is_ascii_digit())
        };
        match (link.host_str()?, parts.as_slice()) {
            ("channel", [space, channel]) if is_id(space) && is_id(channel) => {
                Some(Self::Channel {
                    space: (*space).into(),
                    channel: (*channel).into(),
                })
            }
            ("join", [address]) => {
                let (code, server) = match address.split_once('@') {
                    Some((code, server)) => (code, Some(server)),
                    None => (*address, None),
                };
                if code.is_empty()
                    || code.len() > 128
                    || !code
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                {
                    return None;
                }
                let server = if let Some(server) = server {
                    let parsed = Url::parse(&format!("https://{server}/")).ok()?;
                    if !parsed.username().is_empty()
                        || parsed.password().is_some()
                        || parsed.path() != "/"
                        || parsed.query().is_some()
                        || parsed.fragment().is_some()
                    {
                        return None;
                    }
                    Some(parsed.authority().to_owned())
                } else {
                    None
                };
                Some(Self::Invite {
                    code: code.to_owned(),
                    server,
                })
            }
            _ => None,
        }
    }
}

#[derive(Clone)]
enum Destination {
    Channel { space: String, channel: String },
    Direct { channel: String },
}

#[derive(Clone)]
pub(super) struct Target {
    session_id: u64,
    destination: Destination,
}

pub(super) struct Notice {
    pub(super) title: String,
    pub(super) body: String,
    pub(super) target: Target,
}

pub(super) struct ChannelActivation {
    space: String,
    channel: String,
    session_id: Option<u64>,
    requested: bool,
    expires: Instant,
}

pub(crate) struct DesktopMessage<'a> {
    pub(crate) channel: &'a str,
    pub(crate) direct: bool,
    pub(crate) author: &'a str,
    pub(crate) body: &'a str,
}

pub(crate) struct Launch {
    desktop: Desktop,
    link: Option<Link>,
    pub(crate) hidden: bool,
    pub(crate) minimized: bool,
}

impl Launch {
    pub(crate) fn start() -> Result<Option<Self>, String> {
        let mut hidden = false;
        let mut link = None;
        let mut raw = None;
        for argument in std::env::args_os().skip(1) {
            if argument == "--hidden" {
                hidden = true;
            } else if link.is_none()
                && let Some(text) = argument.to_str()
                && let Some(route) = Link::parse(text)
            {
                link = Some(route);
                raw = Some(argument);
            }
        }
        let preferences = crate::profile::Profile::current().preferences().desktop;
        let start = win::start(
            raw.as_deref().and_then(std::ffi::OsStr::to_str),
            preferences.hotkeys,
        )?;
        let win::Start::Running(worker) = start else {
            return Ok(None);
        };
        let hide = hidden && link.is_none() && worker.tray;
        let minimized = hidden && link.is_none() && !worker.tray;
        Ok(Some(Self {
            desktop: Desktop {
                tray_available: worker.tray,
                worker: Some(worker),
                hidden: hide,
                ..Desktop::default()
            },
            link,
            hidden: hide,
            minimized,
        }))
    }

    pub(crate) fn initialize(self, app: &mut App, context: &eframe::CreationContext<'_>) {
        app.desktop = self.desktop;
        if let Some(worker) = &app.desktop.worker {
            let window = context
                .window_handle()
                .ok()
                .and_then(|handle| match handle.as_raw() {
                    RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
                    _ => None,
                });
            let _ = worker.send(win::Command::Context(context.egui_ctx.clone(), window));
        }
        if let Some(link) = self.link {
            app.handle_desktop_link(link);
        }
    }
}

impl App {
    pub(crate) fn desktop_tick(&mut self, ctx: &egui::Context) -> bool {
        self.desktop.focused = ctx.input(|input| input.viewport().focused == Some(true));
        while let Some(event) = self
            .desktop
            .worker
            .as_ref()
            .and_then(|worker| worker.events.try_recv().ok())
        {
            match event {
                win::Event::Visible(true) => self.show_desktop_window(ctx),
                win::Event::Visible(false) => self.hide_desktop_window(ctx),
                win::Event::Route(link) => {
                    self.show_desktop_window(ctx);
                    self.handle_desktop_link(link);
                }
                win::Event::Quit => self.desktop.quitting = true,
                win::Event::Hotkey(action) => self.desktop_hotkey(action, ctx),
                win::Event::PushToTalk { generation, held }
                    if generation == self.desktop.talk_generation
                        && self.desktop.talk_session.is_some() =>
                {
                    self.voice_wanted.muted =
                        !(held && self.desktop.talk_held.load(Ordering::Acquire));
                    self.voice_status = None;
                    self.sync_voice();
                }
                win::Event::PushToTalk { .. } => {}
                win::Event::Tray(available) => {
                    self.desktop.tray_available = available;
                    if !available && self.desktop.hidden {
                        self.show_desktop_window(ctx);
                    }
                }
                win::Event::Hotkeys { active, error } => {
                    self.desktop.changing_hotkeys = false;
                    if error.is_none() && self.preferences.desktop.hotkeys != active {
                        self.preferences.desktop.hotkeys = active.clone();
                        self.save_preferences();
                    }
                    self.desktop.error = error;
                    let registered = !active.talk.trim().is_empty();
                    if self.desktop.talk_registered != registered {
                        self.desktop.talk_registered = registered;
                        self.voice_wanted.muted = true;
                        self.sync_voice();
                    }
                }
                win::Event::Activated(target) => {
                    if self.session_id == target.session_id && self.session.is_some() {
                        self.show_desktop_window(ctx);
                        match target.destination {
                            Destination::Channel { space, channel } => {
                                self.queue_channel(space, channel, Some(target.session_id));
                            }
                            Destination::Direct { channel } => {
                                if self.session_for_space(&channel).is_some() {
                                    self.select_direct(channel);
                                    self.load_direct_channels();
                                }
                            }
                        }
                    }
                }
            }
        }
        if self.desktop.updater.poll() {
            self.desktop.quitting = true;
        }
        if self.desktop.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return false;
        }
        if self.desktop.tray_available
            && self.preferences.desktop.close_to_tray
            && ctx.input(|input| input.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_desktop_window(ctx);
        }
        self.poll_desktop_navigation(ctx);
        true
    }

    fn desktop_hotkey(&mut self, action: Hotkey, ctx: &egui::Context) {
        match action {
            Hotkey::Mute => self.toggle_voice_mute(),
            Hotkey::Deafen => self.toggle_voice_deafen(),
            Hotkey::Talk => {}
            Hotkey::Camera => {
                let was_active = self.camera.is_broadcasting();
                let room = self
                    .media_room
                    .as_deref()
                    .filter(|_| self.voice_socket_ready() && !self.permission_muted);
                if self.camera.toggle(ctx, self.runtime.handle(), room) {
                    self.show_desktop_window(ctx);
                }
                if was_active != self.camera.is_broadcasting() {
                    self.sync_voice();
                }
            }
            Hotkey::Share => {
                if self.share_phase == crate::SharePhase::Active {
                    self.stop_screen_share();
                } else {
                    self.open_share_menu();
                    if self.share_setup.is_some() {
                        self.show_desktop_window(ctx);
                    }
                }
            }
            Hotkey::Disconnect if self.voice_channel.is_some() => self.leave_voice(),
            Hotkey::Disconnect => {}
        }
    }

    pub(crate) fn sync_desktop_talk(&mut self) {
        let session =
            (self.desktop.talk_registered && self.voice_active && self.voice_socket_ready())
                .then_some(self.voice_revision);
        if self.desktop.talk_session == session {
            return;
        }
        self.desktop.talk_session = session;
        self.desktop.talk_held.store(false, Ordering::Release);
        self.desktop.talk_generation = self.desktop.talk_generation.wrapping_add(1);
        self.voice_wanted.muted = true;
        if let Some(worker) = &self.desktop.worker {
            let talk = session
                .and_then(|_| self.voice_control.clone())
                .map(|control| win::TalkSession {
                    generation: self.desktop.talk_generation,
                    held: self.desktop.talk_held.clone(),
                    control,
                });
            let _ = worker.send(win::Command::TalkSession(talk));
        }
    }

    pub(crate) fn desktop_talk_blocks_mic(&self) -> bool {
        self.desktop.talk_registered && !self.desktop.talk_held.load(Ordering::Acquire)
    }

    fn show_desktop_window(&mut self, ctx: &egui::Context) {
        self.desktop.hidden = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    pub(crate) fn close_desktop_window(&mut self, ctx: &egui::Context) {
        if self.desktop.tray_available && self.preferences.desktop.close_to_tray {
            self.hide_desktop_window(ctx);
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn hide_desktop_window(&mut self, ctx: &egui::Context) {
        self.desktop.hidden = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn handle_desktop_link(&mut self, link: Link) {
        match link {
            Link::Show => {}
            Link::Channel { space, channel } => self.queue_channel(space, channel, None),
            Link::Invite { code, server } => self.desktop.pending_invite = Some((code, server)),
        }
    }

    fn queue_channel(&mut self, space: String, channel: String, session_id: Option<u64>) {
        self.desktop.pending_channel = Some(ChannelActivation {
            space,
            channel,
            session_id,
            requested: false,
            expires: Instant::now() + Duration::from_secs(8),
        });
    }

    fn poll_desktop_navigation(&mut self, ctx: &egui::Context) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if let Some((code, server)) = self.desktop.pending_invite.take() {
            let value = match server {
                Some(authority) if session.origin.authority() != authority => {
                    let origin = self
                        .connected_origins()
                        .find(|url| url.authority() == authority)
                        .map_or_else(
                            || format!("https://{authority}/"),
                            |url| url.as_str().to_owned(),
                        );
                    format!("{origin}join/{code}")
                }
                _ => code,
            };
            crate::space_actions::open_invite(self, value);
        }
        let Some(mut pending) = self.desktop.pending_channel.take() else {
            return;
        };
        let expires_at = if let Some(id) = pending.session_id {
            if id != self.session_id {
                return;
            }
            pending.expires
        } else {
            pending.session_id = Some(self.session_id);
            pending.expires = Instant::now() + Duration::from_secs(8);
            pending.expires
        };
        let time_left = expires_at.saturating_duration_since(Instant::now());
        if time_left.is_zero() {
            self.status = Some("Канал из ссылки недоступен.".into());
            return;
        }
        if self.selected_space.as_deref() == Some(pending.space.as_str()) && !self.loading_channels
        {
            if self
                .channels
                .iter()
                .any(|channel| channel.id == pending.channel)
            {
                self.select_channel(pending.channel);
            } else {
                self.status = Some("Канал из ссылки недоступен.".into());
            }
            return;
        }
        if !pending.requested && self.spaces.iter().any(|space| space.id == pending.space) {
            pending.requested = true;
            self.select_space(pending.space.clone());
        }
        ctx.request_repaint_after(time_left);
        self.desktop.pending_channel = Some(pending);
    }

    pub(crate) fn desktop_message_notice(&self, message: DesktopMessage<'_>) {
        if self.desktop.focused || !self.preferences.desktop.system_notifications {
            return;
        }
        let Some(worker) = &self.desktop.worker else {
            return;
        };
        let destination = if message.direct {
            Destination::Direct {
                channel: message.channel.into(),
            }
        } else {
            let Some(space) = self.voice_roster.space_for_channel(message.channel) else {
                return;
            };
            Destination::Channel {
                space: space.into(),
                channel: message.channel.into(),
            }
        };
        let author = self
            .session_for_space(message.channel)
            .map(|session| self.channel_key(&session.origin, message.author));
        let title = author
            .as_ref()
            .and_then(|key| self.updated_profiles.get(key))
            .map(crate::ui::display_name)
            .map_or_else(|| "Новое сообщение".into(), |author| author.to_owned());
        let _ = worker.send(win::Command::Notify(Notice {
            title,
            body: crate::message_text(message.body).into_owned(),
            target: Target {
                session_id: self.session_id,
                destination,
            },
        }));
    }

    pub(crate) fn dismiss_desktop_notifications(&mut self) {
        if let Some(worker) = &self.desktop.worker {
            let _ = worker.send(win::Command::Dismiss);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_allow_only_supported_routes_and_plain_invites() {
        assert_eq!(
            Link::parse("backspace://channel/123/456"),
            Some(Link::Channel {
                space: "123".into(),
                channel: "456".into()
            })
        );
        assert_eq!(
            Link::parse("backspace://join/Invite_9"),
            Some(Link::Invite {
                code: "Invite_9".into(),
                server: None
            })
        );
        assert_eq!(
            Link::parse("backspace://join/Invite_9@chat.example:8000"),
            Some(Link::Invite {
                code: "Invite_9".into(),
                server: Some("chat.example:8000".into())
            })
        );
        for link in [
            "backspace://join/Invite@user@chat.example",
            "backspace://join/invite%2fother",
            "backspace://channel/123/456/789",
            "backspace://channel/123/456?foo=bar",
            "https://join/Invite_9",
        ] {
            assert_eq!(Link::parse(link), None);
        }
    }

    #[test]
    fn shortcuts_require_supported_keys_and_deduplicate_modifiers() {
        let shortcut = Shortcut::parse("Ctrl + Shift + M").unwrap().unwrap();
        assert_eq!(shortcut.modifiers, 6);
        assert_eq!(shortcut.key, u32::from(b'M'));
        assert!(Shortcut::parse("F8").is_ok());
        assert!(Shortcut::parse("F12").is_err());
        assert!(Shortcut::parse("Ctrl+Ctrl+M").is_err());
        assert!(Shortcut::parse("M").is_err());
        assert!(Shortcut::parse("").unwrap().is_none());
    }
}
