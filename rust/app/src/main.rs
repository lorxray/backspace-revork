#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    future::Future,
    io::Write,
    path::PathBuf,
};

use eframe::egui;
use tokio::{runtime::Runtime, sync::mpsc, task::JoinHandle};
use zeroize::Zeroizing;

use crate::api::{Api, ApiError, Channel, ChatMessage, Session, Space};

mod api;
#[cfg(test)]
mod server_smoke;
mod socket;
mod ui;

#[path = "../../stickers-rs/src/port.rs"]
#[allow(
    dead_code,
    reason = "Both sticker helpers are exercised by the compatibility gate"
)]
mod sticker;

const HISTORY_PAGE: usize = 50;
const MESSAGE_LIMIT: usize = 4_000;

enum Update {
    Login(Result<Session, ApiError>),
    Spaces(Result<Vec<Space>, ApiError>),
    Channels {
        space: String,
        selection: u64,
        result: Result<Vec<Channel>, ApiError>,
    },
    History {
        channel: String,
        selection: u64,
        older: bool,
        result: Result<Vec<ChatMessage>, ApiError>,
    },
    Sent {
        channel: String,
        text: String,
        result: Result<ChatMessage, ApiError>,
    },
    Socket {
        revision: u64,
        event: socket::Event,
    },
}

struct Envelope {
    session: u64,
    update: Update,
}

pub(crate) struct App {
    runtime: Runtime,
    api: Api,
    repaint: egui::Context,
    tx: mpsc::Sender<Envelope>,
    rx: mpsc::Receiver<Envelope>,
    socket_task: Option<JoinHandle<()>>,
    session_id: u64,
    space_selection: u64,
    channel_selection: u64,
    socket_revision: u64,
    connected_once: bool,
    deleted_messages: HashSet<String>,
    saved_drafts: HashMap<String, String>,
    pub(crate) server: String,
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) session: Option<Session>,
    pub(crate) spaces: Vec<Space>,
    pub(crate) channels: Vec<Channel>,
    pub(crate) messages: Vec<ChatMessage>,
    pub(crate) selected_space: Option<String>,
    pub(crate) selected_channel: Option<String>,
    pub(crate) draft: String,
    pub(crate) status: Option<String>,
    pub(crate) socket_ready: bool,
    pub(crate) has_older: bool,
    pub(crate) logging_in: bool,
    pub(crate) loading_channels: bool,
    pub(crate) loading_messages: bool,
    pub(crate) sending: bool,
}

impl App {
    fn new(ctx: &egui::Context) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        ui::configure(ctx);
        let (tx, rx) = mpsc::channel(128);
        Ok(Self {
            runtime: Runtime::new()?,
            api: Api::new()?,
            repaint: ctx.clone(),
            tx,
            rx,
            socket_task: None,
            session_id: 0,
            space_selection: 0,
            channel_selection: 0,
            socket_revision: 0,
            connected_once: false,
            deleted_messages: HashSet::new(),
            saved_drafts: HashMap::new(),
            server: profile_path()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .unwrap_or_default(),
            username: String::new(),
            password: String::new(),
            session: None,
            spaces: Vec::new(),
            channels: Vec::new(),
            messages: Vec::new(),
            selected_space: None,
            selected_channel: None,
            draft: String::new(),
            status: None,
            socket_ready: false,
            has_older: false,
            logging_in: false,
            loading_channels: false,
            loading_messages: false,
            sending: false,
        })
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
        self.launch(async move { Update::Login(api.login(&address, &username, &password).await) });
    }

    pub(crate) fn logout(&mut self) {
        if let Some(task) = self.socket_task.take() {
            task.abort();
        }
        self.session_id += 1;
        self.session = None;
        self.selected_space = None;
        self.selected_channel = None;
        self.spaces.clear();
        self.channels.clear();
        self.messages.clear();
        self.deleted_messages.clear();
        self.saved_drafts.clear();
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
        self.status = None;
        let revision = self.socket_revision;
        let session_id = self.session_id;
        let tx = self.tx.clone();
        let repaint = self.repaint.clone();
        self.socket_task = Some(self.runtime.spawn(async move {
            socket::run(session, move |event| {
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

    fn load_spaces(&self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let api = self.api.clone();
        self.launch(async move { Update::Spaces(api.spaces(&session).await) });
    }

    fn switch_channel(&mut self, channel: Option<String>) {
        if let Some(previous) = self.selected_channel.take() {
            let draft = std::mem::take(&mut self.draft);
            if !draft.is_empty() {
                self.saved_drafts.insert(previous, draft);
            }
        }
        self.draft = channel
            .as_ref()
            .and_then(|id| self.saved_drafts.remove(id))
            .unwrap_or_default();
        self.selected_channel = channel;
        self.channel_selection += 1;
        self.messages.clear();
        self.deleted_messages.clear();
        self.loading_messages = false;
        self.has_older = false;
    }

    pub(crate) fn select_space(&mut self, space: String) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.selected_space.as_deref() != Some(&space) {
            self.switch_channel(None);
            self.channels.clear();
        }
        self.selected_space = Some(space.clone());
        self.space_selection += 1;
        self.loading_channels = true;
        self.status = None;
        let selection = self.space_selection;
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
        if self.selected_channel.as_deref() == Some(&channel) && self.loading_messages {
            return;
        }
        if self.selected_channel.as_deref() != Some(&channel) {
            self.switch_channel(Some(channel));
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
        let api = self.api.clone();
        self.launch(async move {
            let result = api.messages(&session, &channel, before.as_deref()).await;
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

    pub(crate) fn send_message(&mut self) {
        if self.sending || self.draft.trim().is_empty() {
            return;
        }
        if self.draft.encode_utf16().count() > MESSAGE_LIMIT {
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
        let text = self.draft.clone();
        let api = self.api.clone();
        self.launch(async move {
            let result = api.send(&session, &channel, &text).await;
            Update::Sent {
                channel,
                text,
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
            socket::Event::Ready => {
                self.socket_ready = true;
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
            socket::Event::Reconnecting => self.socket_ready = false,
            socket::Event::AuthenticationFailed => {
                self.socket_ready = false;
                self.status = Some("Сессия завершилась. Войдите снова.".into());
            }
            socket::Event::Changed(message) => self.upsert_message(message),
            socket::Event::Deleted {
                channel_id,
                message_id,
            } => {
                if self.selected_channel.as_deref() == Some(&channel_id) {
                    self.messages.retain(|message| message.id != message_id);
                    self.deleted_messages.insert(message_id);
                }
            }
        }
    }

    fn apply(&mut self, update: Update) {
        match update {
            Update::Login(result) => {
                self.logging_in = false;
                match result {
                    Ok(session) => {
                        self.server = session.origin.as_str().to_owned();
                        if let Err(error) = save_server(&self.server) {
                            eprintln!("could not save the server address: {error}");
                        }
                        self.session = Some(session);
                        self.reconnect();
                    }
                    Err(error) => self.report(error),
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
                        self.select_space(id);
                    } else {
                        self.selected_space = None;
                        self.channels.clear();
                        self.switch_channel(None);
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
                        let chosen = self
                            .selected_channel
                            .clone()
                            .filter(|id| channels.iter().any(|c| &c.id == id && c.kind == "text"))
                            .or_else(|| {
                                channels
                                    .iter()
                                    .find(|channel| channel.kind == "text")
                                    .map(|channel| channel.id.clone())
                            });
                        self.channels = channels;
                        if let Some(id) = chosen {
                            self.select_channel(id);
                        } else {
                            self.switch_channel(None);
                        }
                    }
                    Err(error) => self.report(error),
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
            }
            Update::Sent {
                channel,
                text,
                result,
            } => {
                self.sending = false;
                match result {
                    Ok(message) => {
                        if self.selected_channel.as_deref() == Some(&channel) {
                            if self.draft == text {
                                self.draft.clear();
                            }
                            self.upsert_message(message);
                        } else if self.saved_drafts.get(&channel) == Some(&text) {
                            self.saved_drafts.remove(&channel);
                        }
                    }
                    Err(error) => self.report(error),
                }
            }
            Update::Socket { revision, event } if revision == self.socket_revision => {
                self.update_socket(event);
            }
            _ => {}
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
        ui::render(ctx, self);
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

fn profile_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|path| path.join("BackspaceNative").join("server-url"))
}

fn save_server(address: &str) -> std::io::Result<()> {
    let Some(path) = profile_path() else {
        return Ok(());
    };
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(parent)?;
    let mut pending = tempfile::NamedTempFile::new_in(parent)?;
    pending.write_all(address.as_bytes())?;
    pending.as_file().sync_all()?;
    pending.persist(path)?;
    Ok(())
}

fn main() -> eframe::Result<()> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!(
        "../../../packages/desktop/build/icon.png"
    ))
    .ok();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1140.0, 760.0])
        .with_min_inner_size([800.0, 520.0]);
    if let Some(icon) = icon {
        viewport = viewport.with_icon(icon);
    }
    eframe::run_native(
        "Backspace",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|context| Ok(Box::new(App::new(&context.egui_ctx)?))),
    )
}
