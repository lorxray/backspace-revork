#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    future::Future,
    sync::Arc,
};

use eframe::egui;
use livekit::prelude::{ConnectionState, Room};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tokio::{
    runtime::Runtime,
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use zeroize::Zeroizing;

use crate::api::{Api, ApiError, Channel, ChatMessage, Session, Space, User};
use crate::direct::Directory;

mod account;
mod api;
mod attachments;
mod audio_capture;
mod audio_devices;
mod camera_capture;
mod camera_share;
mod camera_ui;
mod chat_media;
mod chat_search;
mod chat_text;
mod desktop;
mod direct;
mod dm_call;
#[cfg(test)]
mod dm_call_smoke;
mod gifs;
mod group_dm;
#[cfg(test)]
mod media_smoke;
mod message_actions;
mod moderation;
mod notifications;
mod profile;
mod remote_video;
mod screen_capture;
mod screen_share;
#[cfg(test)]
mod screen_smoke;
#[cfg(test)]
mod server_smoke;
mod social;
mod socket;
mod sounds;
mod space_actions;
mod typing;
mod ui;
mod ui_assets;
mod ui_audio_devices;
mod ui_chat;
mod ui_friends;
mod ui_gifs;
mod ui_login;
mod ui_navigation;
mod ui_roster;
mod ui_settings;
mod ui_share;
mod ui_stream;
mod ui_style;
mod ui_vibe;
mod ui_voice;
mod voice;
mod voice_control;
mod voice_roster;
#[cfg(test)]
mod voice_smoke;

#[path = "../../stickers-rs/src/port.rs"]
#[allow(
    dead_code,
    reason = "Both sticker helpers are exercised by the compatibility gate"
)]
mod sticker;

const HISTORY_PAGE: usize = api::HISTORY_LIMIT as usize;
const MESSAGE_LIMIT: usize = 4_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ChatKind {
    Channel,
    Direct,
}

enum Update {
    Moderation(moderation::Update),
    NotificationList {
        revision: u64,
        result: Result<notifications::List, ApiError>,
    },
    NotificationSaved {
        target: notifications::Target,
        result: Result<notifications::Setting, ApiError>,
    },
    GroupDm(group_dm::Update),
    Attachment(attachments::Event),
    ChatStickers(Result<Vec<chat_media::PersonalSticker>, ApiError>),
    Login(Result<Session, ApiError>),
    ProfileSaved(Result<User, ApiError>),
    SearchChat {
        revision: u64,
        result: Result<chat_search::ResultData, ApiError>,
    },
    RestoredSession(Result<Session, ApiError>),
    GifAvailability(Result<bool, ApiError>),
    GifCategories(Vec<Option<gifs::Gif>>),
    GifResults {
        revision: u64,
        more: bool,
        result: Result<gifs::Page, ApiError>,
    },
    VoiceVibe {
        space: String,
        channel: String,
        result: Result<Channel, ApiError>,
        saved_url: Option<String>,
    },
    Spaces(Result<Vec<Space>, ApiError>),
    SpaceAction(Result<space_actions::ResultData, ApiError>),
    Direct(direct::Update),
    Social(Result<social::List, ApiError>),
    SocialChanged {
        sent: bool,
        result: Result<(), ApiError>,
    },
    Channels {
        space: String,
        selection: u64,
        result: Result<Vec<Channel>, ApiError>,
    },
    SpaceDetails {
        space: String,
        selection: u64,
        result: Result<ui_roster::SpaceDetails, ApiError>,
    },
    AudioDevices(Result<audio_devices::AudioDevices, String>),
    History {
        channel: String,
        selection: u64,
        older: bool,
        result: Result<Vec<ChatMessage>, ApiError>,
    },
    Sent {
        kind: ChatKind,
        channel: String,
        text: String,
        clear_draft: bool,
        reply_to_id: Option<String>,
        attachments: Vec<String>,
        result: Result<ChatMessage, ApiError>,
    },
    MessageMutation(message_actions::MutationResult),
    Socket {
        revision: u64,
        event: socket::Event,
    },
    Voice {
        revision: u64,
        event: voice_control::Event,
    },
    Share {
        revision: u64,
        event: ShareEvent,
    },
}

enum ShareEvent {
    Selected(Result<Option<screen_capture::ScreenSelection>, String>),
    Active,
    Finished(Result<(), String>),
}

#[derive(Clone)]
struct ShareReporter {
    tx: mpsc::Sender<Envelope>,
    repaint: egui::Context,
    session: u64,
    revision: u64,
}

impl ShareReporter {
    async fn send(&self, event: ShareEvent) {
        let envelope = Envelope {
            session: self.session,
            update: Update::Share {
                revision: self.revision,
                event,
            },
        };
        if self.tx.send(envelope).await.is_ok() {
            self.repaint.request_repaint();
        }
    }
}

#[derive(Default, PartialEq, Eq)]
pub(crate) enum SharePhase {
    #[default]
    Idle,
    Selecting,
    Starting,
    Active,
    Stopping,
}

pub(crate) struct VideoView {
    target: voice::VideoTarget,
    sid: String,
    pub(crate) receiver: remote_video::RemoteVideo,
    pub(crate) texture: Option<egui::TextureHandle>,
    pub(crate) texture_revision: u64,
}

struct Envelope {
    session: u64,
    update: Update,
}

pub(crate) struct App {
    notifications: notifications::State,
    attachments: attachments::Drafts,
    profile: profile::Profile,
    pub(crate) preferences: profile::Preferences,
    pub(crate) settings_page: Option<ui_settings::Page>,
    pub(crate) settings_error: Option<String>,
    pub(crate) desktop: desktop::Desktop,
    sound_player: sounds::SoundPlayer,
    voice_sounds: sounds::VoiceSounds,
    recent_alerts: sounds::RecentAlerts,
    stream_watchers: HashSet<String>,
    account_presence: Option<ui_roster::Presence>,
    pub(crate) gif_picker: gifs::Picker,
    gif_assets: gifs::MediaCache,
    runtime: Runtime,
    api: Api,
    repaint: egui::Context,
    ui_images: ui_assets::ProfileImages,
    tx: mpsc::Sender<Envelope>,
    rx: mpsc::Receiver<Envelope>,
    socket_task: Option<JoinHandle<()>>,
    socket_control: watch::Sender<socket::Control>,
    dm_commands: Option<mpsc::Sender<dm_call::Command>>,
    pub(crate) chat_commands: Option<mpsc::Sender<socket::ChatCommand>>,
    unread_counts: HashMap<String, u32>,
    requested_reads: HashMap<String, String>,
    typing: typing::Typing,
    pub(crate) dm_call: dm_call::State,
    dm_call_deadline: Option<std::time::Instant>,
    voice_task: Option<JoinHandle<()>>,
    voice_control: Option<watch::Sender<Option<voice_control::Preferences>>>,
    voice_revision: u64,
    pub(crate) voice_roster: voice_roster::VoiceRoster,
    updated_profiles: HashMap<String, User>,
    voice_active: bool,
    voice_space: Option<String>,
    voice_wanted: voice_control::Preferences,
    voice_applied: voice_control::Preferences,
    audio_selection: watch::Sender<audio_devices::Selection>,
    audio_devices: audio_devices::AudioDevices,
    audio_loading: bool,
    pub(crate) audio_error: Option<String>,
    space_muted: bool,
    space_deafened: bool,
    permission_muted: bool,
    session_id: u64,
    space_selection: u64,
    channel_selection: u64,
    socket_revision: u64,
    connected_once: bool,
    deleted_messages: HashSet<String>,
    saved_drafts: HashMap<(ChatKind, String), String>,
    message_actions: message_actions::State,
    pub(crate) server: String,
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) session: Option<Session>,
    pub(crate) spaces: Vec<Space>,
    pub(crate) channels: Vec<Channel>,
    pub(crate) space_details: Option<ui_roster::SpaceDetails>,
    pub(crate) loading_space_details: bool,
    pub(crate) direct: Directory,
    pub(crate) chat_kind: ChatKind,
    pub(crate) messages: Vec<ChatMessage>,
    pub(crate) selected_space: Option<String>,
    pub(crate) selected_channel: Option<String>,
    pub(crate) draft: String,
    pub(crate) status: Option<String>,
    pub(crate) socket_ready: bool,
    pub(crate) has_older: bool,
    pub(crate) logging_in: bool,
    pub(crate) registering: bool,
    pub(crate) registration_invite: String,
    pub(crate) profile_draft: Option<account::ProfileDraft>,
    pub(crate) chat_search: Option<chat_search::Search>,
    chat_media: chat_media::State,
    chat_search_revision: u64,
    pub(crate) space_action: Option<space_actions::Dialog>,
    pub(crate) moderation: moderation::State,
    pub(crate) loading_channels: bool,
    pub(crate) loading_messages: bool,
    pub(crate) sending: bool,
    pub(crate) voice_channel: Option<String>,
    pub(crate) viewing_voice: bool,
    voice_channel_name: Option<String>,
    pub(crate) voice_connecting: bool,
    pub(crate) voice_muted: bool,
    pub(crate) voice_deafened: bool,
    pub(crate) voice_status: Option<String>,
    media_room: Option<Arc<Room>>,
    input_level: Option<Arc<std::sync::atomic::AtomicU16>>,
    camera: camera_ui::CameraUi,
    videos_control: Option<watch::Sender<Option<voice::VideoRequest>>>,
    pub(crate) video_offers: Vec<voice::VideoOffer>,
    pub(crate) watched_video: Option<voice::VideoTarget>,
    pub(crate) video_requested_at: Option<std::time::Instant>,
    pub(crate) video_view: Option<VideoView>,
    pub(crate) stream_viewer: ui_stream::Viewer,
    pub(crate) voice_chat_open: bool,
    pub(crate) share_phase: SharePhase,
    pub(crate) share_setup: Option<ui_share::Setup>,
    pub(crate) share_config: screen_share::Config,
    pub(crate) share_system_audio: bool,
    pub(crate) share_status: Option<String>,
    pick_window: bool,
    picker_task: Option<JoinHandle<()>>,
    share_stop: Option<oneshot::Sender<()>>,
    share_revision: u64,
}

impl App {
    fn new(ctx: &egui::Context) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        ui::configure(ctx);
        let profile = profile::Profile::current();
        let preferences = profile.preferences();
        ctx.set_zoom_factor(f32::from(preferences.zoom) / 100.0);
        let server = profile.address();
        let audio = preferences.audio.clone();
        let (tx, rx) = mpsc::channel(128);
        let mut app = Self {
            profile,
            preferences,
            settings_page: None,
            settings_error: None,
            desktop: desktop::Desktop::default(),
            sound_player: sounds::SoundPlayer::default(),
            voice_sounds: sounds::VoiceSounds::default(),
            recent_alerts: sounds::RecentAlerts::default(),
            stream_watchers: HashSet::new(),
            account_presence: None,
            notifications: notifications::State::default(),
            gif_picker: gifs::Picker::default(),
            gif_assets: gifs::MediaCache::default(),
            runtime: Runtime::new()?,
            api: Api::new()?,
            repaint: ctx.clone(),
            ui_images: ui_assets::ProfileImages::default(),
            tx,
            rx,
            socket_task: None,
            socket_control: watch::Sender::new(socket::Control::default()),
            dm_commands: None,
            chat_commands: None,
            unread_counts: HashMap::new(),
            requested_reads: HashMap::new(),
            typing: typing::Typing::default(),
            dm_call: dm_call::State::Idle,
            dm_call_deadline: None,
            voice_task: None,
            voice_control: None,
            voice_revision: 0,
            voice_roster: voice_roster::VoiceRoster::default(),
            updated_profiles: HashMap::new(),
            voice_active: false,
            voice_space: None,
            voice_wanted: voice_control::Preferences::default(),
            voice_applied: voice_control::Preferences::default(),
            audio_selection: watch::Sender::new(audio),
            audio_devices: audio_devices::AudioDevices::default(),
            audio_loading: false,
            audio_error: None,
            space_muted: false,
            space_deafened: false,
            permission_muted: false,
            session_id: 0,
            space_selection: 0,
            channel_selection: 0,
            socket_revision: 0,
            connected_once: false,
            deleted_messages: HashSet::new(),
            saved_drafts: HashMap::new(),
            message_actions: message_actions::State::default(),
            attachments: attachments::Drafts::default(),
            server,
            username: String::new(),
            password: String::new(),
            session: None,
            spaces: Vec::new(),
            channels: Vec::new(),
            space_details: None,
            loading_space_details: false,
            direct: Directory::default(),
            chat_kind: ChatKind::Channel,
            messages: Vec::new(),
            selected_space: None,
            selected_channel: None,
            draft: String::new(),
            status: None,
            socket_ready: false,
            has_older: false,
            logging_in: false,
            registering: false,
            registration_invite: String::new(),
            profile_draft: None,
            chat_search: None,
            chat_media: chat_media::State::default(),
            chat_search_revision: 0,
            space_action: None,
            moderation: moderation::State::default(),
            loading_channels: false,
            loading_messages: false,
            sending: false,
            voice_channel: None,
            viewing_voice: false,
            voice_channel_name: None,
            voice_connecting: false,
            voice_muted: true,
            voice_deafened: false,
            voice_status: None,
            media_room: None,
            input_level: None,
            camera: camera_ui::CameraUi::default(),
            videos_control: None,
            video_offers: Vec::new(),
            watched_video: None,
            video_requested_at: None,
            video_view: None,
            stream_viewer: ui_stream::Viewer::default(),
            voice_chat_open: false,
            share_phase: SharePhase::Idle,
            share_setup: None,
            share_config: screen_share::Config::default(),
            share_system_audio: false,
            share_status: None,
            pick_window: false,
            picker_task: None,
            share_stop: None,
            share_revision: 0,
        };
        app.restore_saved_session();
        Ok(app)
    }

    fn restore_saved_session(&mut self) {
        if !self.preferences.remember {
            return;
        }
        match self.profile.session() {
            Ok(Some(saved)) => {
                self.server = saved.origin.clone();
                self.logging_in = true;
                let api = self.api.clone();
                self.launch(
                    async move { Update::RestoredSession(api.restore_session(saved).await) },
                );
            }
            Ok(None) => {}
            Err(_) => {
                self.status = Some("Сохранённый вход не удалось открыть. Войдите снова.".into())
            }
        }
    }

    pub(crate) fn save_preferences(&mut self) {
        self.settings_error = self
            .profile
            .save_preferences(&self.preferences)
            .err()
            .map(|_| "Не удалось сохранить настройки на этом ПК.".into());
    }

    fn zoom_shortcuts(&mut self, ctx: &egui::Context) {
        let changed = ctx.input_mut(|input| {
            let modifiers = egui::Modifiers::COMMAND;
            if input.consume_key(modifiers, egui::Key::Num0) {
                return Some(100);
            }
            if input.consume_key(modifiers, egui::Key::Plus)
                || input.consume_key(modifiers, egui::Key::Equals)
            {
                return Some(self.preferences.zoom.saturating_add(10).min(150));
            }
            if input.consume_key(modifiers, egui::Key::Minus) {
                return Some(self.preferences.zoom.saturating_sub(10).max(75));
            }
            None
        });
        if let Some(zoom) = changed {
            self.preferences.zoom = zoom;
            ctx.set_zoom_factor(f32::from(zoom) / 100.0);
            self.save_preferences();
        }
    }

    pub(crate) fn update_remember_session(&mut self) {
        let result = if self.preferences.remember {
            self.session
                .as_ref()
                .map_or(Ok(()), |session| self.profile.save_session(session))
        } else {
            self.profile.forget_session()
        };
        if result.is_err() {
            self.settings_error = Some("Не удалось обновить сохранённый вход.".into());
        }
    }

    fn launch(&self, future: impl Future<Output = Update> + Send + 'static) {
        let tx = self.tx.clone();
        let repaint = self.repaint.clone();
        let session = self.session_id;
        self.runtime.spawn(async move {
            let update = future.await;
            if tx.send(Envelope { session, update }).await.is_ok() {
                repaint.request_repaint();
            }
        });
    }

    pub(crate) fn login(&mut self) {
        if self.logging_in {
            return;
        }
        if self.server.trim().is_empty()
            || self.username.trim().is_empty()
            || self.password.is_empty()
        {
            self.status = Some("Укажите сервер, имя пользователя и пароль.".into());
            return;
        }
        self.session_id += 1;
        self.logging_in = true;
        self.status = None;
        let api = self.api.clone();
        let address = self.server.clone();
        let username = self.username.trim().to_owned();
        let password = Zeroizing::new(std::mem::take(&mut self.password));
        let registration = self.registering;
        let invite = registration
            .then(|| account::invite_token(&self.registration_invite))
            .flatten();
        self.launch(async move {
            Update::Login(if registration {
                api.register(&address, &username, &password, invite.as_deref())
                    .await
            } else {
                api.login(&address, &username, &password).await
            })
        });
    }

    pub(crate) fn logout(&mut self) {
        let failed = self.profile.forget_session().is_err();
        self.clear_active_session();
        if failed {
            self.status = Some("Не удалось удалить сохранённый вход Windows.".into());
        }
    }

    fn clear_active_session(&mut self) {
        self.attachments = attachments::Drafts::default();
        self.leave_voice();
        self.dm_commands = None;
        self.chat_commands = None;
        self.unread_counts.clear();
        self.requested_reads.clear();
        self.typing = typing::Typing::default();
        self.dm_call = dm_call::State::Idle;
        self.dm_call_deadline = None;
        self.audio_loading = false;
        self.audio_error = None;
        self.settings_page = None;
        self.profile_draft = None;
        self.chat_search = None;
        self.chat_media = chat_media::State::default();
        self.space_action = None;
        self.moderation = moderation::State::default();
        self.settings_error = None;
        self.sound_player.stop();
        self.voice_sounds = sounds::VoiceSounds::default();
        self.recent_alerts = sounds::RecentAlerts::default();
        self.account_presence = None;
        self.notifications = notifications::State::default();
        self.gif_picker = gifs::Picker::default();
        self.gif_assets = gifs::MediaCache::default();
        let previous = std::mem::replace(
            &mut self.socket_control,
            watch::Sender::new(socket::Control::default()),
        );
        previous.send_modify(|control| control.close = true);
        self.socket_task.take();
        self.session_id += 1;
        self.session = None;
        self.selected_space = None;
        self.selected_channel = None;
        self.spaces.clear();
        self.channels.clear();
        self.space_details = None;
        self.loading_space_details = false;
        self.ui_images = ui_assets::ProfileImages::default();
        self.voice_roster = voice_roster::VoiceRoster::default();
        self.updated_profiles.clear();
        self.direct = Directory::default();
        self.chat_kind = ChatKind::Channel;
        self.messages.clear();
        self.deleted_messages.clear();
        self.saved_drafts.clear();
        self.message_actions = message_actions::State::default();
        self.draft.clear();
        self.status = None;
        self.socket_ready = false;
        self.connected_once = false;
        self.has_older = false;
        self.loading_channels = false;
        self.loading_messages = false;
        self.sending = false;
    }

    pub(crate) fn reconnect(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if let Some(task) = self.socket_task.take() {
            task.abort();
        }
        self.socket_revision += 1;
        self.socket_ready = false;
        self.voice_roster = voice_roster::VoiceRoster::default();
        self.status = None;
        let revision = self.socket_revision;
        let session_id = self.session_id;
        let tx = self.tx.clone();
        let repaint = self.repaint.clone();
        let control = self.socket_control.subscribe();
        self.sync_voice();
        self.socket_task = Some(self.runtime.spawn(async move {
            socket::run(session, control, move |event| {
                let tx = tx.clone();
                let repaint = repaint.clone();
                async move {
                    let ok = tx
                        .send(Envelope {
                            session: session_id,
                            update: Update::Socket { revision, event },
                        })
                        .await
                        .is_ok();
                    if ok {
                        repaint.request_repaint();
                    }
                    ok
                }
            })
            .await;
        }));
        self.load_spaces();
    }

    pub(crate) fn join_voice(&mut self, channel: String) {
        if self.voice_channel.as_deref() == Some(&channel) {
            self.viewing_voice = true;
            return;
        }
        if !self.socket_ready
            || !self
                .channels
                .iter()
                .any(|item| item.id == channel && item.kind == "voice")
        {
            return;
        }
        let Some(space) = self.selected_space.clone() else {
            return;
        };
        self.leave_voice();
        self.begin_voice(channel, Some(space));
    }

    pub(crate) fn show_channel_gif(&self, channel: &str) -> bool {
        self.voice_active
            && self.voice_space.is_some()
            && self.voice_channel.as_deref() == Some(channel)
    }

    pub(crate) fn voice_is_space(&self) -> bool {
        self.voice_space.is_some()
    }

    pub(crate) fn voice_title(&self) -> String {
        let Some(channel) = self.voice_channel.as_deref() else {
            return String::new();
        };
        if self.voice_is_space() {
            self.channels
                .iter()
                .find(|item| item.id == channel)
                .map(|item| item.name.clone())
                .or_else(|| self.voice_channel_name.clone())
                .unwrap_or_else(|| "Голосовой канал".to_owned())
        } else {
            self.dm_title(channel)
        }
    }

    pub(crate) fn show_text_view(&mut self) {
        if self.viewing_voice {
            self.stream_viewer.minimized = false;
        }
        self.viewing_voice = false;
        self.set_stream_fullscreen(false);
    }

    fn begin_voice(&mut self, channel: String, space: Option<String>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let previous = self.voice_task.take();
        self.voice_channel_name = self
            .channels
            .iter()
            .find(|item| item.id == channel)
            .map(|item| item.name.clone());
        self.voice_channel = Some(channel.clone());
        self.viewing_voice = true;
        let target = if space.is_some() {
            voice_control::Target::Space(channel)
        } else {
            voice_control::Target::Direct(channel)
        };
        self.voice_space = space;
        self.voice_connecting = true;
        self.audio_error = None;
        let (control, settings) = watch::channel(Some(self.voice_wanted));
        self.voice_control = Some(control);
        let (videos_control, videos) = watch::channel(None);
        self.videos_control = Some(videos_control);
        let api = self.api.clone();
        let tx = self.tx.clone();
        let repaint = self.repaint.clone();
        let session_id = self.session_id;
        let revision = self.voice_revision;
        let devices = self.audio_selection.subscribe();
        self.voice_task = Some(self.runtime.spawn(async move {
            // LiveKit uses a shared platform audio device in this process.
            if let Some(mut previous) = previous
                && tokio::time::timeout(std::time::Duration::from_secs(3), &mut previous)
                    .await
                    .is_err()
            {
                previous.abort();
                let _ = previous.await;
            }
            voice_control::run(
                api,
                session,
                target,
                settings,
                videos,
                devices,
                move |event| {
                    let tx = tx.clone();
                    let repaint = repaint.clone();
                    async move {
                        let ok = tx
                            .send(Envelope {
                                session: session_id,
                                update: Update::Voice { revision, event },
                            })
                            .await
                            .is_ok();
                        if ok {
                            repaint.request_repaint();
                        }
                        ok
                    }
                },
            )
            .await;
        }));
    }

    pub(crate) fn leave_voice(&mut self) {
        self.hang_up_dm();
        self.stop_voice_media();
    }

    fn stop_voice_media(&mut self) {
        if let Some(control) = self.voice_control.take() {
            control.send_replace(None);
        }
        self.stop_screen_share();
        self.camera.stop();
        self.camera = camera_ui::CameraUi::default();
        self.share_revision += 1;
        self.share_phase = SharePhase::Idle;
        self.share_status = None;
        self.media_room = None;
        self.input_level = None;
        self.videos_control = None;
        self.video_offers.clear();
        self.watched_video = None;
        self.video_requested_at = None;
        self.video_view = None;
        self.set_stream_fullscreen(false);
        self.stream_viewer = ui_stream::Viewer::default();
        self.voice_chat_open = false;
        self.voice_revision += 1;
        self.voice_active = false;
        self.voice_channel = None;
        self.voice_channel_name = None;
        self.viewing_voice = false;
        self.voice_space = None;
        self.voice_connecting = false;
        self.voice_status = None;
        self.voice_wanted = voice_control::Preferences::default();
        self.voice_applied = voice_control::Preferences::default();
        self.space_muted = false;
        self.space_deafened = false;
        self.permission_muted = false;
        self.sync_voice();
    }

    pub(crate) fn toggle_voice_mute(&mut self) {
        if self.microphone_blocker().is_none() {
            self.voice_wanted.muted = !self.voice_wanted.muted;
            self.voice_status = None;
            self.sync_voice();
        }
    }

    pub(crate) fn microphone_blocker(&self) -> Option<&'static str> {
        if !self.voice_active {
            Some("Микрофон доступен после подключения к звонку.")
        } else if !self.socket_ready {
            Some("Дождитесь подключения к серверу.")
        } else if self.space_muted {
            Some("Микрофон выключен модератором.")
        } else if self.microphone_permission_denied() {
            Some("В этом канале вам запрещено говорить.")
        } else if self.voice_deafened {
            Some("Сначала включите звук.")
        } else {
            None
        }
    }

    fn microphone_permission_denied(&self) -> bool {
        self.permission_muted
            || self
                .media_room
                .as_deref()
                .is_some_and(|room| !voice::microphone_allowed(room))
    }

    pub(crate) fn open_audio_devices(&mut self) {
        if self.audio_loading {
            return;
        }
        self.audio_loading = true;
        self.launch(async {
            let result = tokio::task::spawn_blocking(audio_devices::enumerate)
                .await
                .unwrap_or_else(|_| Err("Не удалось получить список устройств Windows.".into()));
            Update::AudioDevices(result)
        });
    }

    pub(crate) fn microphone_speaking(&self) -> bool {
        !self.voice_muted
            && self
                .media_room
                .as_ref()
                .is_some_and(|room| room.local_participant().is_speaking())
    }

    pub(crate) fn user_speaking(&self, channel: &str, user_id: &str, user: Option<&User>) -> bool {
        if self.voice_channel.as_deref() != Some(channel) || self.voice_deafened {
            return false;
        }
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.user.id == user_id)
        {
            return self.microphone_speaking();
        }
        self.media_room.as_ref().is_some_and(|room| {
            room.remote_participants().values().any(|participant| {
                let identity = participant.identity();
                let id = identity
                    .as_str()
                    .split_once(':')
                    .map_or(identity.as_str(), |(id, _)| id);
                participant.is_speaking()
                    && (id == user_id
                        || (self.voice_space.is_none()
                            && user.and_then(|user| user.home_user_id.as_deref()) == Some(id)))
            })
        })
    }

    pub(crate) fn microphone_starting(&self) -> bool {
        !self.voice_muted && self.voice_applied.muted
    }

    pub(crate) fn audio_settings(&mut self, ui: &mut egui::Ui, scope: ui_audio_devices::Scope) {
        let selection = self.audio_selection.borrow().clone();
        let status = if self.voice_active {
            self.microphone_blocker().or_else(|| {
                (!self.voice_muted).then_some("Выключите микрофон, чтобы поменять устройства.")
            })
        } else {
            None
        };
        let menu = ui_audio_devices::State {
            inputs: &self.audio_devices.inputs,
            outputs: &self.audio_devices.outputs,
            default_input: self.audio_devices.default_input.as_deref(),
            default_output: self.audio_devices.default_output.as_deref(),
            input: selection.input.as_deref(),
            output: selection.output.as_deref(),
            loading: self.audio_loading,
            can_select: self.voice_muted && self.voice_applied.muted,
            microphone_status: status,
            error: self.audio_error.as_deref(),
            volume: selection.input_volume,
            level: self
                .input_level
                .as_ref()
                .filter(|_| !self.voice_muted)
                .map_or(0, |level| level.load(std::sync::atomic::Ordering::Relaxed)),
            measuring: self.input_level.is_some() && !self.voice_muted,
        };
        match ui_audio_devices::show(ui, menu, scope) {
            Some(ui_audio_devices::Action::Refresh) => self.open_audio_devices(),
            Some(ui_audio_devices::Action::SelectInput(input)) => {
                self.audio_error = None;
                self.audio_selection
                    .send_modify(|devices| devices.input = input);
                self.preferences.audio = self.audio_selection.borrow().clone();
                self.save_preferences();
            }
            Some(ui_audio_devices::Action::SelectOutput(output)) => {
                self.audio_error = None;
                self.audio_selection
                    .send_modify(|devices| devices.output = output);
                self.preferences.audio = self.audio_selection.borrow().clone();
                self.save_preferences();
            }
            Some(ui_audio_devices::Action::InputVolume(volume)) => {
                self.audio_selection
                    .send_modify(|devices| devices.input_volume = volume);
                self.preferences.audio = self.audio_selection.borrow().clone();
                self.save_preferences();
            }
            None => {}
        }
    }

    pub(crate) fn toggle_voice_deafen(&mut self) {
        if self.voice_active && !self.space_deafened {
            self.voice_wanted.deafened = !self.voice_wanted.deafened;
            self.voice_status = None;
            self.sync_voice();
        }
    }

    pub(crate) fn can_share_screen(&self, audio: bool) -> bool {
        self.socket_ready
            && self.media_room.as_ref().is_some_and(|room| {
                room.connection_state() == ConnectionState::Connected
                    && screen_share::can_publish(room, audio)
            })
    }

    pub(crate) fn open_share_menu(&mut self) {
        if !self.can_share_screen(false) || self.share_phase != SharePhase::Idle {
            return;
        }
        self.share_status = None;
        self.share_system_audio = false;
        self.share_setup = Some(ui_share::Setup::open());
    }

    pub(crate) fn choose_window(&mut self) {
        self.share_setup = None;
        self.share_system_audio = false;
        self.pick_window = true;
    }

    fn launch_screen_picker(&mut self, frame: &eframe::Frame) {
        if !std::mem::take(&mut self.pick_window) || !self.can_share_screen(false) {
            return;
        }
        let Ok(handle) = frame.window_handle() else {
            self.share_status = Some("Не удалось открыть выбор источника Windows.".into());
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let picker = match screen_capture::begin_picker(handle.hwnd) {
            Ok(picker) => picker,
            Err(error) => {
                self.share_status = Some(error.to_string());
                return;
            }
        };
        self.share_revision += 1;
        self.share_phase = SharePhase::Selecting;
        let report = self.share_reporter();
        self.picker_task = Some(self.runtime.spawn(async move {
            report
                .send(ShareEvent::Selected(
                    picker.await.map_err(|error| error.to_string()),
                ))
                .await;
        }));
    }

    fn share_reporter(&self) -> ShareReporter {
        ShareReporter {
            tx: self.tx.clone(),
            repaint: self.repaint.clone(),
            session: self.session_id,
            revision: self.share_revision,
        }
    }

    pub(crate) fn start_screen_share(
        &mut self,
        selection: screen_capture::ScreenSelection,
        audio: bool,
    ) {
        if (audio && !selection.is_monitor()) || !self.can_share_screen(audio) {
            self.share_phase = SharePhase::Idle;
            self.share_status = Some("Демонстрация экрана сейчас недоступна.".into());
            return;
        }
        let Some(room) = self.media_room.clone() else {
            return;
        };
        self.share_revision += 1;
        self.share_system_audio = audio;
        self.share_phase = SharePhase::Starting;
        self.share_status = None;
        let (stop, stopped) = oneshot::channel();
        self.share_stop = Some(stop);
        let report = self.share_reporter();
        let ready = report.clone();
        let config = self.share_config;
        self.runtime.spawn(async move {
            let result =
                screen_share::run(room, selection, audio, config, stopped, async move || {
                    ready.send(ShareEvent::Active).await;
                })
                .await;
            report.send(ShareEvent::Finished(result)).await;
        });
    }

    pub(crate) fn stop_screen_share(&mut self) {
        self.stream_watchers.clear();
        self.share_setup = None;
        self.pick_window = false;
        if let Some(picker) = self.picker_task.take() {
            picker.abort();
            self.share_revision += 1;
            self.share_phase = SharePhase::Idle;
        }
        if let Some(stop) = self.share_stop.take() {
            let _ = stop.send(());
            self.share_phase = SharePhase::Stopping;
            self.sync_voice();
        }
    }

    pub(crate) fn watch_video(&mut self, target: Option<voice::VideoTarget>) {
        if self.watched_video == target {
            return;
        }
        self.video_view = None;
        self.video_requested_at = target.as_ref().map(|_| std::time::Instant::now());
        self.watched_video = target;
        self.stream_viewer.playback = voice::VideoPlayback::default();
        self.stream_viewer.minimized = false;
        if self.watched_video.is_none() {
            self.set_stream_fullscreen(false);
        }
        self.sync_video_playback();
    }

    pub(crate) fn sync_video_playback(&self) {
        if let Some(control) = &self.videos_control {
            let request = self
                .watched_video
                .clone()
                .map(|target| voice::VideoRequest {
                    target,
                    playback: self.stream_viewer.playback,
                });
            control.send_if_modified(|previous| {
                if *previous == request {
                    return false;
                }
                *previous = request;
                true
            });
        }
    }

    pub(crate) fn set_stream_fullscreen(&mut self, fullscreen: bool) {
        if self.stream_viewer.fullscreen != fullscreen {
            self.stream_viewer.fullscreen = fullscreen;
            self.repaint
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(fullscreen));
        }
    }

    pub(crate) fn toggle_voice_chat(&mut self) {
        let Some(channel) = self.voice_channel.clone() else {
            return;
        };
        let kind = if self.voice_is_space() {
            ChatKind::Channel
        } else {
            ChatKind::Direct
        };
        if self.voice_chat_visible() {
            self.voice_chat_open = false;
        } else {
            self.viewing_voice = true;
            self.voice_chat_open = true;
            self.select_chat(channel, kind);
        }
    }

    pub(crate) fn voice_chat_visible(&self) -> bool {
        self.viewing_voice
            && self.voice_chat_open
            && self
                .selected_channel
                .as_ref()
                .is_some_and(|id| self.voice_channel.as_ref() == Some(id))
            && self.voice_is_space() == (self.chat_kind == ChatKind::Channel)
    }

    pub(crate) fn camera_button(&mut self, ui: &mut egui::Ui) {
        let active = self.camera.is_broadcasting();
        let room = self
            .media_room
            .as_deref()
            .filter(|_| self.socket_ready && !self.permission_muted);
        self.camera.button(ui, self.runtime.handle(), room);
        if active != self.camera.is_broadcasting() {
            self.sync_voice();
        }
    }

    fn apply_share(&mut self, event: ShareEvent) {
        match event {
            ShareEvent::Selected(result) => {
                self.picker_task = None;
                self.share_phase = SharePhase::Idle;
                match result {
                    Ok(Some(selection)) => self.start_screen_share(selection, false),
                    Ok(None) => {}
                    Err(error) => self.share_status = Some(error),
                }
            }
            ShareEvent::Active if self.share_phase == SharePhase::Starting => {
                self.share_phase = SharePhase::Active;
            }
            ShareEvent::Active => {}
            ShareEvent::Finished(result) => {
                self.stream_watchers.clear();
                self.share_stop = None;
                self.share_phase = SharePhase::Idle;
                self.share_status = result.err();
            }
        }
        self.sync_voice();
    }

    fn effective_voice(&self) -> voice_control::Preferences {
        voice_control::Preferences {
            muted: self.voice_wanted.muted
                || self.space_muted
                || self.microphone_permission_denied()
                || !self.socket_ready,
            deafened: self.voice_wanted.deafened || self.space_deafened,
        }
    }

    fn sync_voice(&mut self) {
        let effective = self.effective_voice();
        self.voice_muted = effective.muted || effective.deafened;
        self.voice_deafened = effective.deafened;
        if let Some(control) = &self.voice_control {
            control.send_if_modified(|current| {
                if *current == Some(effective) {
                    return false;
                }
                *current = Some(effective);
                true
            });
        }
        self.socket_control.send_if_modified(|state| {
            let presence = self
                .voice_channel
                .as_ref()
                .filter(|_| self.voice_active)
                .map(|channel| socket::VoicePresence {
                    channel: channel.clone(),
                    direct: self.voice_space.is_none(),
                    muted: self.voice_applied.muted
                        || self.voice_applied.deafened
                        || self.space_muted
                        || self.microphone_permission_denied(),
                    deafened: self.voice_applied.deafened || self.space_deafened,
                    sharing: self.share_phase == SharePhase::Active,
                    camera: self.camera.is_broadcasting(),
                });
            if state.voice == presence {
                return false;
            }
            state.voice = presence;
            true
        });
    }

    fn apply_voice(&mut self, event: voice_control::Event) {
        match event {
            voice_control::Event::Connected { room, input_level } => {
                if let dm_call::State::Connecting { dm_channel_id } = &self.dm_call
                    && self.voice_space.is_none()
                    && self.voice_channel.as_ref() == Some(dm_channel_id)
                {
                    self.dm_call = dm_call::State::Active {
                        dm_channel_id: dm_channel_id.clone(),
                    };
                }
                self.media_room = Some(room);
                self.input_level = Some(input_level);
                self.voice_active = true;
                self.voice_connecting = false;
                self.voice_status = None;
            }
            voice_control::Event::Reconnecting => {
                self.stop_screen_share();
                self.camera.stop();
                self.voice_status = Some("Переподключение к голосовому серверу…".into());
            }
            voice_control::Event::Reconnected => self.voice_status = None,
            voice_control::Event::StreamEnded(identity) => {
                if self.watched_video.as_ref().is_some_and(|target| {
                    target.source == livekit::prelude::TrackSource::Screenshare
                        && target.identity == identity
                }) {
                    self.watch_video(None);
                }
            }
            voice_control::Event::AudioProblem(problem) => self.audio_error = problem,
            voice_control::Event::SpeakersChanged => {}
            voice_control::Event::StreamWatcher { identity, watching } => {
                if self.share_phase == SharePhase::Active {
                    let changed = if watching {
                        self.stream_watchers.insert(identity)
                    } else {
                        self.stream_watchers.remove(&identity)
                    };
                    if changed {
                        self.play_sound(if watching {
                            sounds::Cue::WatchStart
                        } else {
                            sounds::Cue::WatchEnd
                        });
                    }
                }
            }
            voice_control::Event::Applied {
                requested,
                preferences,
                problem,
            } => {
                self.voice_applied = preferences;
                if let Some(problem) = problem
                    && requested == self.effective_voice()
                {
                    self.voice_status = Some(problem);
                    if requested.muted != preferences.muted {
                        self.voice_wanted.muted = preferences.muted;
                    }
                    if requested.deafened != preferences.deafened {
                        self.voice_wanted.deafened = preferences.deafened;
                    }
                }
            }
            voice_control::Event::Ended(problem) => {
                self.leave_voice();
                self.voice_status = problem;
            }
            voice_control::Event::Videos { offers, current } => {
                self.video_offers = offers;
                if self.watched_video.as_ref().is_some_and(|target| {
                    let participant_left = self.media_room.as_ref().is_some_and(|room| {
                        room.connection_state() == ConnectionState::Connected
                            && !room
                                .remote_participants()
                                .keys()
                                .any(|identity| identity.as_str() == target.identity)
                    });
                    participant_left
                        || target.source != livekit::prelude::TrackSource::Screenshare
                            && !self
                                .video_offers
                                .iter()
                                .any(|offer| &offer.target == target)
                }) {
                    self.watch_video(None);
                }
                if let Some((target, track)) = current {
                    let sid = track.sid().to_string();
                    if self.watched_video.as_ref() == Some(&target)
                        && !self.video_view.as_ref().is_some_and(|view| {
                            view.sid == sid && view.target == target && !view.receiver.is_finished()
                        })
                    {
                        let repaint = self.repaint.clone();
                        let _runtime = self.runtime.enter();
                        self.video_view = Some(VideoView {
                            target,
                            sid,
                            receiver: remote_video::spawn(track, move || repaint.request_repaint()),
                            texture: None,
                            texture_revision: 0,
                        });
                    }
                } else {
                    self.video_view = None;
                }
            }
            voice_control::Event::PublishPermissionsChanged => {
                if !self.can_share_screen(
                    self.share_system_audio && self.share_phase != SharePhase::Selecting,
                ) {
                    self.stop_screen_share();
                }
                if !self
                    .media_room
                    .as_deref()
                    .is_some_and(camera_share::can_publish)
                {
                    self.camera.stop();
                }
            }
        }
        self.sync_voice();
    }

    fn load_spaces(&self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let api = self.api.clone();
        self.launch(async move { Update::Spaces(api.spaces(&session).await) });
    }

    pub(crate) fn unread_count(&self, channel: &str) -> u32 {
        self.unread_counts.get(channel).copied().unwrap_or_default()
    }

    pub(crate) fn acknowledge_visible_chat(&mut self) {
        let (Some(channel), Some(last), Some(commands)) = (
            self.selected_channel.as_ref(),
            self.messages.last(),
            self.chat_commands.as_ref(),
        ) else {
            return;
        };
        if last.channel_id != *channel
            || !last.id.bytes().all(|byte| byte.is_ascii_digit())
            || self.requested_reads.get(channel) == Some(&last.id)
        {
            return;
        }
        if commands
            .try_send(socket::ChatCommand::Ack {
                channel: channel.clone(),
                message: last.id.clone(),
            })
            .is_ok()
        {
            self.requested_reads
                .insert(channel.clone(), last.id.clone());
        }
    }

    fn switch_channel(&mut self, channel: Option<String>, kind: ChatKind) {
        self.typing = typing::Typing::default();
        self.chat_search = None;
        self.message_actions.switched_chat();
        if let Some(previous) = self.selected_channel.take() {
            let draft = std::mem::take(&mut self.draft);
            if !draft.is_empty() {
                self.saved_drafts.insert((self.chat_kind, previous), draft);
            }
        }
        self.draft = channel
            .as_ref()
            .and_then(|id| self.saved_drafts.remove(&(kind, id.clone())))
            .unwrap_or_default();
        self.selected_channel = channel;
        self.chat_kind = kind;
        self.channel_selection += 1;
        self.messages.clear();
        self.deleted_messages.clear();
        self.loading_messages = false;
        self.has_older = false;
    }

    pub(crate) fn select_space(&mut self, space: String) {
        self.show_text_view();
        if self.chat_kind == ChatKind::Direct {
            self.switch_channel(None, ChatKind::Channel);
        }
        self.load_channels(space);
    }

    fn load_channels(&mut self, space: String) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.selected_space.as_deref() != Some(&space) {
            if self.chat_kind == ChatKind::Channel {
                self.switch_channel(None, ChatKind::Channel);
            }
            self.channels.clear();
            self.space_details = None;
        }
        self.selected_space = Some(space.clone());
        self.space_selection += 1;
        self.loading_channels = true;
        self.status = None;
        let selection = self.space_selection;
        self.loading_space_details = true;
        let details_api = self.api.clone();
        let details_space = space.clone();
        let details_session = session.clone();
        self.launch(async move {
            let result = details_api
                .space_details(&details_session, &details_space)
                .await;
            Update::SpaceDetails {
                space: details_space,
                selection,
                result,
            }
        });
        let api = self.api.clone();
        self.launch(async move {
            let result = api.channels(&session, &space).await;
            Update::Channels {
                space,
                selection,
                result,
            }
        });
    }

    pub(crate) fn select_channel(&mut self, channel: String) {
        self.show_text_view();
        self.select_chat(channel, ChatKind::Channel);
    }

    fn select_chat(&mut self, channel: String, kind: ChatKind) {
        if self.chat_kind != kind || self.selected_channel.as_deref() != Some(&channel) {
            self.switch_channel(Some(channel), kind);
        }
        self.load_history(false);
    }

    fn load_history(&mut self, older: bool) {
        let (Some(session), Some(channel)) = (self.session.clone(), self.selected_channel.clone())
        else {
            return;
        };
        if self.loading_messages {
            return;
        }
        let before = if older {
            let Some(first) = self.messages.first() else {
                return;
            };
            Some(first.id.clone())
        } else {
            None
        };
        self.loading_messages = true;
        self.status = None;
        let selection = self.channel_selection;
        let kind = self.chat_kind;
        let api = self.api.clone();
        self.launch(async move {
            let result = match kind {
                ChatKind::Channel => api.messages(&session, &channel, before.as_deref()).await,
                ChatKind::Direct => api
                    .direct_messages(&session, &channel, before.as_deref())
                    .await
                    .map(|messages| messages.into_iter().map(ChatMessage::from).collect()),
            };
            Update::History {
                channel,
                selection,
                older,
                result,
            }
        });
    }

    pub(crate) fn load_older(&mut self) {
        if self.has_older {
            self.load_history(true);
        }
    }

    pub(crate) fn profile_image(&self, reference: &str) -> Option<egui::TextureHandle> {
        self.ui_images.get(
            &self.repaint,
            self.runtime.handle(),
            &self.api,
            &self.session.as_ref()?.origin,
            reference,
        )
    }

    pub(crate) fn current_profile<'a>(&'a self, user: &'a User) -> &'a User {
        self.updated_profiles.get(&user.id).unwrap_or(user)
    }

    pub(crate) fn send_message(&mut self) {
        self.send_chat_text(self.draft.clone(), true);
    }

    pub(crate) fn send_chat_text(&mut self, text: String, clear_draft: bool) {
        if self.sending || (clear_draft && !self.can_send_attachments()) {
            return;
        }
        let attachments = if clear_draft {
            self.ready_attachment_ids()
        } else {
            Vec::new()
        };
        if text.trim().is_empty() && attachments.is_empty() {
            return;
        }
        if text.encode_utf16().count() > MESSAGE_LIMIT {
            self.status = Some(format!(
                "Сообщение должно содержать не более {MESSAGE_LIMIT} символов."
            ));
            return;
        }
        let (Some(session), Some(channel)) = (self.session.clone(), self.selected_channel.clone())
        else {
            return;
        };
        self.status = None;
        self.sending = true;
        let kind = self.chat_kind;
        let reply_to_id = self
            .message_actions
            .reply_to(kind, &channel)
            .map(str::to_owned);
        let api = self.api.clone();
        self.launch(async move {
            let outgoing = message_actions::Outgoing {
                content: &text,
                attachments: &attachments,
                reply_to_id: reply_to_id.as_deref(),
            };
            let result = match kind {
                ChatKind::Channel => api.send(&session, &channel, outgoing).await,
                ChatKind::Direct => api
                    .send_direct(&session, &channel, outgoing)
                    .await
                    .map(ChatMessage::from),
            };
            Update::Sent {
                kind,
                channel,
                text,
                clear_draft,
                reply_to_id,
                attachments,
                result,
            }
        });
    }

    fn report(&mut self, error: ApiError) {
        self.status = Some(error.to_string());
    }

    fn upsert_message(&mut self, message: ChatMessage) {
        if self.selected_channel.as_deref() != Some(&message.channel_id)
            || self.deleted_messages.contains(&message.id)
        {
            return;
        }
        if let Some(existing) = self
            .messages
            .iter_mut()
            .find(|current| current.id == message.id)
        {
            *existing = message;
        } else {
            self.messages.push(message);
        }
        self.messages.sort_unstable_by(message_order);
    }

    fn delete_message(&mut self, channel_id: &str, message_id: String) {
        self.message_actions
            .clear_reply(self.chat_kind, channel_id, &message_id);
        if self.selected_channel.as_deref() == Some(channel_id) {
            self.messages.retain(|message| message.id != message_id);
            self.deleted_messages.insert(message_id);
        }
    }

    fn merge_history(&mut self, page: Vec<ChatMessage>, older: bool) {
        let mut seen: HashSet<String> = self
            .messages
            .iter()
            .map(|message| message.id.clone())
            .collect();
        if older || self.messages.len() < HISTORY_PAGE {
            self.has_older = page.len() == HISTORY_PAGE;
        }
        self.messages.extend(page.into_iter().filter(|message| {
            self.selected_channel.as_deref() == Some(&message.channel_id)
                && !self.deleted_messages.contains(&message.id)
                && seen.insert(message.id.clone())
        }));
        self.messages.sort_unstable_by(message_order);
    }

    fn update_socket(&mut self, event: socket::Event) {
        match event {
            socket::Event::Ready {
                commands,
                reads,
                unread,
                voice,
                spaces,
            } => {
                self.socket_ready = true;
                self.dm_commands = Some(commands);
                self.chat_commands = Some(reads);
                self.unread_counts = unread;
                self.requested_reads.clear();
                self.voice_roster.reset(voice, spaces);
                self.load_notifications();
                self.sync_voice();
                if self.chat_kind == ChatKind::Direct || self.direct.has_loaded() {
                    self.load_direct_channels();
                }
                if self.chat_kind == ChatKind::Direct {
                    self.load_social();
                }
                if self.connected_once {
                    // Fetch authoritative history again after missing live updates.
                    self.channel_selection += 1;
                    self.messages.clear();
                    self.deleted_messages.clear();
                    self.has_older = false;
                    self.loading_messages = false;
                    self.load_history(false);
                }
                self.connected_once = true;
            }
            socket::Event::Unread(counts) => {
                for (channel, count) in counts {
                    if count == 0 {
                        self.unread_counts.remove(&channel);
                    } else {
                        self.unread_counts.insert(channel, count);
                    }
                }
            }
            socket::Event::Typing {
                channel,
                user,
                name,
            } => self.apply_typing(channel, user, name),
            socket::Event::Reconnecting => {
                self.socket_ready = false;
                self.voice_roster = voice_roster::VoiceRoster::default();
                self.dm_commands = None;
                self.chat_commands = None;
                self.drop_dm_call();
                self.stop_screen_share();
                self.camera.stop();
                self.sync_voice();
            }
            socket::Event::AuthenticationFailed => {
                self.logout();
                self.status = Some("Сессия завершилась. Войдите снова.".into());
            }
            socket::Event::Changed(message) => {
                if self.chat_kind == ChatKind::Channel {
                    self.upsert_message(message);
                }
            }
            socket::Event::Reaction(change) => self.apply_message_reaction(change),
            socket::Event::NotificationSetting(setting) => self.notifications.receive(setting),
            socket::Event::Received(message) => {
                self.realtime_message_sound(
                    &message.id,
                    &message.user_id,
                    Some(&message.channel_id),
                    &message.content,
                    message.mention_everyone,
                    &message.mention_role_ids,
                );
                if self.chat_kind == ChatKind::Channel {
                    self.upsert_message(message);
                }
            }
            socket::Event::Deleted {
                channel_id,
                message_id,
            } => {
                if self.chat_kind == ChatKind::Channel {
                    self.delete_message(&channel_id, message_id);
                }
            }
            socket::Event::Direct(event) => self.apply_direct_event(event),
            socket::Event::SocialChanged => {
                if self.chat_kind == ChatKind::Direct {
                    self.load_social();
                }
            }
            socket::Event::DirectCall(event) => self.apply_dm_call(event),
            socket::Event::UserUpdated(user) => {
                self.updated_profiles.insert(user.id.clone(), user);
            }
            socket::Event::ChannelUpdated { space, channel } => {
                self.apply_channel_update(&space, channel)
            }
            socket::Event::MemberChanged { space, member } => {
                if let Some(details) = &mut self.space_details
                    && details.id == space
                {
                    if let Some(current) = details
                        .members
                        .iter_mut()
                        .find(|item| item.user_id == member.user_id)
                    {
                        *current = member;
                    } else {
                        details.members.push(member);
                    }
                }
            }
            socket::Event::MemberLeft { space, user } => {
                if let Some(details) = &mut self.space_details
                    && details.id == space
                {
                    details.members.retain(|member| member.user_id != user);
                }
            }
            socket::Event::VoiceOccupant {
                channel,
                user,
                action,
                elapsed,
            } => {
                self.voice_roster.update(channel, user, action, elapsed);
            }
            socket::Event::VoiceStatus { user, status } => {
                self.voice_roster.set_status(user, status);
            }
            socket::Event::SpaceVoice { space, voice } => {
                self.voice_roster.replace_space(&space, voice);
            }
            socket::Event::Presence { user_id, status } => {
                self.direct.social.set_presence(&user_id, status);
                if self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.user.id == user_id)
                {
                    self.account_presence = Some(status);
                }
                if let Some(member) = self.space_details.as_mut().and_then(|details| {
                    details
                        .members
                        .iter_mut()
                        .find(|member| member.user_id == user_id)
                }) {
                    member.user.status = status;
                }
            }
            socket::Event::VoiceDisconnected { channel, reason } => {
                if self.voice_channel.as_deref() == Some(&channel) {
                    self.leave_voice();
                    self.voice_status = Some(
                        match reason.as_str() {
                            "displaced" => {
                                "Этот аккаунт подключился к голосовому каналу на другом устройстве."
                            }
                            "rejected" => "Сервер отклонил подключение к голосовому каналу.",
                            _ => "Сервер завершил соединение с голосовым каналом.",
                        }
                        .into(),
                    );
                }
            }
            socket::Event::VoiceRestriction {
                space,
                restriction,
                active,
            } => {
                if self.voice_space.as_deref() == Some(&space) {
                    match restriction {
                        socket::Restriction::Mute => self.space_muted = active,
                        socket::Restriction::Deafen => self.space_deafened = active,
                        socket::Restriction::SpeakPermission => {
                            self.permission_muted = active;
                            if active {
                                self.camera.stop();
                            }
                        }
                    }
                    self.sync_voice();
                }
            }
        }
    }

    fn quiet_alerts(&self) -> bool {
        self.account_presence.map_or_else(
            || {
                self.session
                    .as_ref()
                    .and_then(|session| self.current_profile(&session.user).status.as_deref())
                    == Some("dnd")
            },
            |status| status == ui_roster::Presence::Dnd,
        )
    }

    pub(crate) fn play_sound(&mut self, cue: sounds::Cue) {
        let output = self.audio_selection.borrow().output.clone();
        self.sound_player
            .configure(output, self.preferences.sound_effects);
        self.sound_player.cue(cue);
    }

    pub(crate) fn realtime_message_sound(
        &mut self,
        id: &str,
        author: &str,
        channel: Option<&str>,
        content: &str,
        everyone: bool,
        roles: &[String],
    ) {
        let Some(user) = self.session.as_ref().map(|session| &session.user) else {
            return;
        };
        if self.quiet_alerts() || user.id == author {
            return;
        }
        let alert = channel.is_none_or(|channel| {
            let space = self.voice_roster.space_for_channel(channel);
            let role = self
                .space_details
                .as_ref()
                .filter(|details| Some(details.id.as_str()) == space)
                .and_then(|details| {
                    details
                        .members
                        .iter()
                        .find(|member| member.user_id == user.id)
                })
                .is_some_and(|member| member.has_any_role(roles));
            self.notifications.play_channel_sound(
                space,
                channel,
                chrono::Utc::now().timestamp_millis(),
                self.preferences.all_message_sounds,
                notifications::Mentions {
                    direct: content.contains(&format!("<@{}>", user.id)),
                    everyone,
                    role,
                },
            )
        });
        if alert && self.recent_alerts.insert(id) {
            self.play_sound(sounds::Cue::Message);
        }
    }

    fn update_audio_cues(&mut self) {
        let output = self.audio_selection.borrow().output.clone();
        self.sound_player
            .configure(output, self.preferences.sound_effects);
        let ring = match self.dm_call {
            dm_call::State::Incoming { .. } if !self.quiet_alerts() => {
                Some(sounds::Cue::IncomingCall)
            }
            dm_call::State::Outgoing { .. } => Some(sounds::Cue::OutgoingCall),
            _ => None,
        };
        self.sound_player.ring(ring);
        let Some(room) = self.media_room.as_ref() else {
            for cue in self.voice_sounds.update(sounds::VoiceSounds::default()) {
                self.sound_player.cue(cue);
            }
            return;
        };
        let ready = room.connection_state() == ConnectionState::Connected;
        let remotes = room.remote_participants();
        let participants = remotes
            .keys()
            .map(ToString::to_string)
            .collect::<HashSet<_>>();
        if ready && self.share_phase == SharePhase::Active {
            let before = self.stream_watchers.len();
            self.stream_watchers.retain(|id| participants.contains(id));
            if before != self.stream_watchers.len() {
                self.sound_player.cue(sounds::Cue::WatchEnd);
            }
        }
        let mut shares = remotes
            .values()
            .filter(|participant| {
                participant
                    .track_publications()
                    .values()
                    .any(|publication| {
                        publication.source() == livekit::prelude::TrackSource::Screenshare
                            && !publication.is_muted()
                    })
            })
            .map(|participant| participant.identity().to_string())
            .collect::<HashSet<_>>();
        if self.share_phase == SharePhase::Active {
            shares.insert(room.local_participant().identity().to_string());
        }
        for cue in self.voice_sounds.update(sounds::VoiceSounds {
            channel: self.voice_channel.clone(),
            ready,
            muted: self.voice_applied.muted,
            deafened: self.voice_applied.deafened,
            camera: self.camera.is_broadcasting(),
            participants,
            shares,
        }) {
            self.sound_player.cue(cue);
        }
    }

    fn apply(&mut self, update: Update) {
        match update {
            Update::NotificationList { revision, result } => {
                self.apply_notification_list(revision, result)
            }
            Update::NotificationSaved { target, result } => {
                self.apply_notification_save(target, result)
            }
            Update::Attachment(event) => self.apply_attachment(event),
            Update::ChatStickers(result) => self.apply_chat_stickers(result),
            Update::AudioDevices(result) => {
                self.audio_loading = false;
                match result {
                    Ok(devices) => self.audio_devices = devices,
                    Err(error) => self.audio_error = Some(error),
                }
            }
            Update::Direct(update) => self.apply_direct_update(update),
            Update::GroupDm(update) => self.apply_group_dm(update),
            Update::Social(result) => self.apply_social(result),
            Update::SocialChanged { sent, result } => self.apply_social_change(sent, result),
            Update::ProfileSaved(result) => self.apply_profile_change(result),
            Update::SearchChat { revision, result } => self.apply_chat_search(revision, result),
            Update::SpaceAction(result) => self.apply_space_action(result),
            Update::Moderation(update) => self.apply_moderation(update),
            update @ (Update::Login(_) | Update::RestoredSession(_)) => {
                let restored = matches!(update, Update::RestoredSession(_));
                let result = match update {
                    Update::Login(result) | Update::RestoredSession(result) => result,
                    _ => unreachable!(),
                };
                self.logging_in = false;
                match result {
                    Ok(session) => {
                        self.server = session.origin.as_str().to_owned();
                        let persistence = self.profile.save_address(&self.server).and_then(|()| {
                            if self.preferences.remember && !restored {
                                self.profile.save_session(&session)
                            } else {
                                Ok(())
                            }
                        });
                        self.session = Some(session);
                        self.registering = false;
                        zeroize::Zeroize::zeroize(&mut self.registration_invite);
                        self.reconnect();
                        if let Some(session) = self.session.clone() {
                            let api = self.api.clone();
                            self.launch(async move {
                                Update::GifAvailability(api.gif_enabled(&session).await)
                            });
                        }
                        if persistence.is_err() {
                            self.status = Some("Не удалось сохранить вход на этом ПК.".into());
                        }
                    }
                    Err(
                        ApiError::Rejected {
                            status: 401 | 403, ..
                        }
                        | ApiError::InvalidAddress,
                    ) if restored => {
                        let _ = self.profile.forget_session();
                        self.status = Some("Сессия завершилась. Войдите снова.".into());
                    }
                    Err(error) => self.report(error),
                }
            }
            Update::GifAvailability(result) => {
                self.gif_picker.enabled = result.unwrap_or(false);
            }
            Update::GifCategories(previews) => {
                self.gif_picker.loading_categories = false;
                self.gif_picker.category_previews = Some(previews);
            }
            Update::GifResults {
                revision,
                more,
                result,
            } => self.gif_picker.apply(revision, more, result),
            Update::VoiceVibe {
                space,
                channel,
                result,
                saved_url,
            } => {
                self.gif_picker
                    .complete_vibe(&channel, result.as_ref().err());
                if let Ok(channel) = result {
                    self.apply_channel_update(&space, channel);
                    if let Some(url) = saved_url {
                        let recents = &mut self.preferences.recent_voice_gifs;
                        recents.retain(|existing| existing != &url);
                        recents.insert(0, url);
                        recents.truncate(9);
                        self.save_preferences();
                    }
                }
            }
            Update::Spaces(result) => match result {
                Ok(spaces) => {
                    let chosen = self
                        .selected_space
                        .clone()
                        .filter(|id| spaces.iter().any(|s| &s.id == id))
                        .or_else(|| spaces.first().map(|space| space.id.clone()));
                    self.spaces = spaces;
                    if let Some(id) = chosen {
                        self.load_channels(id);
                    } else {
                        self.selected_space = None;
                        self.channels.clear();
                        self.space_details = None;
                        self.loading_space_details = false;
                        if self.chat_kind == ChatKind::Channel {
                            self.switch_channel(None, ChatKind::Channel);
                        }
                        self.loading_channels = false;
                    }
                }
                Err(error) => self.report(error),
            },
            Update::Channels {
                space,
                selection,
                result,
            } if self.selected_space.as_deref() == Some(&space)
                && self.space_selection == selection =>
            {
                self.loading_channels = false;
                match result {
                    Ok(channels) => {
                        self.voice_roster
                            .remember_space(&space, channels.iter().map(|channel| &channel.id));
                        let chosen = self
                            .selected_channel
                            .clone()
                            .filter(|id| {
                                channels.iter().any(|c| {
                                    &c.id == id && matches!(c.kind.as_str(), "text" | "voice")
                                })
                            })
                            .or_else(|| {
                                channels
                                    .iter()
                                    .find(|channel| channel.kind == "text")
                                    .map(|channel| channel.id.clone())
                            });
                        self.channels = channels;
                        if self.chat_kind == ChatKind::Channel {
                            if let Some(id) = chosen {
                                self.select_chat(id, ChatKind::Channel);
                            } else {
                                self.switch_channel(None, ChatKind::Channel);
                            }
                        }
                    }
                    Err(error) => self.report(error),
                }
            }
            Update::SpaceDetails {
                space,
                selection,
                result,
            } if self.selected_space.as_deref() == Some(&space)
                && self.space_selection == selection =>
            {
                self.loading_space_details = false;
                if let Ok(details) = result {
                    self.space_details = Some(details);
                }
            }
            Update::History {
                channel,
                selection,
                older,
                result,
            } if self.selected_channel.as_deref() == Some(&channel)
                && self.channel_selection == selection =>
            {
                self.loading_messages = false;
                match result {
                    Ok(page) => self.merge_history(page, older),
                    Err(error) => self.report(error),
                }
                self.apply_pending_reactions();
            }
            Update::Sent {
                kind,
                channel,
                text,
                clear_draft,
                reply_to_id,
                attachments,
                result,
            } => {
                self.sending = false;
                match result {
                    Ok(message) => {
                        if let Some(reply) = reply_to_id {
                            self.message_actions.clear_reply(kind, &channel, &reply);
                        }
                        if !attachments.is_empty() {
                            self.remove_sent_attachments(kind, &channel, &attachments);
                        }
                        if self.chat_kind == kind
                            && self.selected_channel.as_deref() == Some(&channel)
                        {
                            if clear_draft && self.draft == text {
                                self.draft.clear();
                            }
                            if !self.messages.iter().any(|row| row.id == message.id) {
                                self.upsert_message(message);
                            }
                        } else if clear_draft {
                            let previous = (kind, channel);
                            if self.saved_drafts.get(&previous) == Some(&text) {
                                self.saved_drafts.remove(&previous);
                            }
                        }
                        if kind == ChatKind::Direct && !self.socket_ready {
                            self.load_direct_channels();
                        }
                    }
                    Err(error) => self.report(error),
                }
            }
            Update::MessageMutation(update) => self.apply_message_mutation(update),
            Update::Socket { revision, event } if revision == self.socket_revision => {
                self.update_socket(event);
            }
            Update::Voice { revision, event } if revision == self.voice_revision => {
                self.apply_voice(event)
            }
            Update::Share { revision, event } if revision == self.share_revision => {
                self.apply_share(event)
            }
            _ => {}
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.zoom_shortcuts(ctx);
        for _ in 0..128 {
            let Ok(Envelope { session, update }) = self.rx.try_recv() else {
                break;
            };
            if session == self.session_id {
                self.apply(update);
            }
        }
        if !self.rx.is_empty() {
            ctx.request_repaint();
        }
        if self.camera.poll() {
            self.sync_voice();
        }
        self.poll_dm_call(ctx);
        ui::render(ctx, self);
        ui_settings::render(ctx, self);
        space_actions::render(ctx, self);
        moderation::render(ctx, self);
        chat_search::render(ctx, self);
        group_dm::render(ctx, self);
        ui_gifs::render(ctx, self);
        chat_media::render(ctx, self);
        message_actions::show_dialog(ctx, self);
        let room = self
            .media_room
            .clone()
            .filter(|_| self.socket_ready && !self.permission_muted);
        self.camera.menu(ctx, self.runtime.handle(), room);
        self.launch_screen_picker(frame);
        self.launch_attachment_picker(frame);
        self.update_audio_cues();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let voice = self.voice_task.take();
        let socket = self.socket_task.take();
        self.clear_active_session();
        let _ = self.runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(1), async {
                let finish = |task: Option<JoinHandle<()>>| async move {
                    if let Some(task) = task {
                        let _ = task.await;
                    }
                };
                tokio::join!(finish(voice), finish(socket));
            })
            .await
        });
    }
}

fn message_order(left: &ChatMessage, right: &ChatMessage) -> std::cmp::Ordering {
    left.created_at
        .cmp(&right.created_at)
        .then_with(|| left.id.len().cmp(&right.id.len()))
        .then_with(|| left.id.cmp(&right.id))
}

pub(crate) fn message_text(content: &str) -> Cow<'_, str> {
    if content.is_empty() {
        return Cow::Borrowed("Вложение");
    }
    if content.starts_with("sticker:")
        && sticker::sticker_url(content.to_owned()).is_ok_and(|url| url.is_some())
    {
        return Cow::Borrowed("Стикер");
    }
    Cow::Borrowed(content)
}

fn main() -> eframe::Result<()> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!(
        "../../../packages/desktop/build/icon.png"
    ))
    .ok();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1200.0, 800.0])
        .with_min_inner_size([640.0, 420.0]);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    eframe::run_native(
        "Backspace",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|context| {
            if std::env::args_os().any(|arg| arg == "--hidden") {
                context
                    .egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            Ok(Box::new(App::new(&context.egui_ctx)?))
        }),
    )
}
