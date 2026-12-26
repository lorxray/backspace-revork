use crate::i18n::t;
use std::{path::PathBuf, sync::OnceLock};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use eframe::egui::{self, ComboBox, Context, Id, RichText, ScrollArea, Sense, TextEdit, Ui, vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use url::Url;

use crate::{
    App, ChatKind, Update,
    api::{ApiError, read_json},
    ui::{DANGER, SECONDARY, semibold},
    ui_gifs,
    ui_style::{self, Icon},
};

type Emoji = (String, String);
type EmojiCategory = (String, Vec<Emoji>);
const MAX_STICKER_BYTES: u64 = 5 * 1024 * 1024;
const MAX_STICKER_NAME: usize = 100;
const MAX_STICKER_COLLECTION: usize = 200;

fn categories() -> &'static [EmojiCategory] {
    static CATEGORIES: OnceLock<Vec<EmojiCategory>> = OnceLock::new();
    CATEGORIES.get_or_init(|| {
        // Unicode emoji and search names from the WebView's Emoji Mart data.
        // See assets/emoji-mart.LICENSE.
        serde_json::from_str(include_str!("../assets/emoji-mart.json")).expect("bundled emoji data")
    })
}

#[derive(Deserialize)]
pub(crate) struct PersonalSticker {
    id: String,
    name: String,
    token: String,
}

#[derive(Default)]
pub(crate) struct State {
    open: Option<Picker>,
    stickers: Vec<PersonalSticker>,
    loading: bool,
    mutating: bool,
    error: Option<String>,
}

struct Picker {
    channel: String,
    kind: ChatKind,
    purpose: Purpose,
    category: usize,
    query: String,
    stickers: bool,
    sticker_query: String,
    editor: Option<StickerEdit>,
}

enum Purpose {
    Composer(Id),
    Reaction(String),
}

#[derive(Clone)]
enum StickerEdit {
    Upload { path: PathBuf, name: String },
    Rename { id: String, name: String },
}

enum Action {
    Close,
    RefreshStickers,
    Emoji(&'static str),
    Sticker(String),
    Browse,
    Edit(StickerEdit),
    Save(StickerEdit),
    Remove(String),
    CancelEdit,
}

pub(crate) enum StickerUpdate {
    Picked(Result<Option<PathBuf>, String>),
    Saved(Result<StickerChange, String>),
}

pub(crate) enum StickerChange {
    Uploaded(PersonalSticker),
    Renamed(PersonalSticker),
    Removed(String),
}

impl App {
    pub(crate) fn open_chat_media(&mut self, composer: Id) {
        self.open_media_for(Purpose::Composer(composer), false);
    }

    pub(crate) fn choose_message_reaction(&mut self, message_id: String) {
        self.open_media_for(Purpose::Reaction(message_id), true);
        self.refresh_chat_stickers();
    }

    fn open_media_for(&mut self, purpose: Purpose, stickers: bool) {
        let Some(channel) = self.selected_channel.clone() else {
            return;
        };
        self.chat_media.open = Some(Picker {
            channel,
            kind: self.chat_kind,
            purpose,
            category: 0,
            query: String::new(),
            stickers,
            sticker_query: String::new(),
            editor: None,
        });
    }

    fn refresh_chat_stickers(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.chat_media.loading {
            return;
        }
        self.chat_media.loading = true;
        self.chat_media.error = None;
        let api = self.api.clone();
        self.launch(async move {
            let result = async {
                read_json(api.authorized(&session, Method::GET, ["api", "stickers"])?).await
            }
            .await;
            Update::ChatStickers(result)
        });
    }

    pub(crate) fn apply_chat_stickers(&mut self, result: Result<Vec<PersonalSticker>, ApiError>) {
        self.chat_media.loading = false;
        match result {
            Ok(stickers) => self.chat_media.stickers = stickers,
            Err(error) => self.chat_media.error = Some(error.to_string()),
        }
    }

    fn pick_sticker_file(&mut self, frame: &eframe::Frame) {
        let owner = frame
            .window_handle()
            .ok()
            .and_then(|window| match window.as_raw() {
                RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
                _ => None,
            });
        self.chat_media.mutating = true;
        self.chat_media.error = None;
        self.launch(async move {
            let result =
                tokio::task::spawn_blocking(move || crate::attachments::select_files(owner))
                    .await
                    .map_err(|_| "Не удалось открыть выбор файлов.".to_owned())
                    .and_then(|result| result)
                    .and_then(|paths| {
                        if paths.len() > 1 {
                            Err("Выберите один файл для стикера.".into())
                        } else {
                            Ok(paths.into_iter().next())
                        }
                    });
            Update::StickerMutation(StickerUpdate::Picked(result))
        });
    }

    fn save_sticker(&mut self, edit: StickerEdit) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let api = self.api.clone();
        self.chat_media.mutating = true;
        self.chat_media.error = None;
        self.launch(async move {
            let result = async {
                match edit {
                    StickerEdit::Upload { path, name } => {
                        let file = tokio::fs::File::open(path)
                            .await
                            .map_err(|error| format!("Не удалось открыть изображение: {error}"))?;
                        let mut bytes = Vec::new();
                        file.take(MAX_STICKER_BYTES + 1)
                            .read_to_end(&mut bytes)
                            .await
                            .map_err(|error| {
                                format!("Не удалось прочитать изображение: {error}")
                            })?;
                        if bytes.is_empty() || bytes.len() as u64 > MAX_STICKER_BYTES {
                            return Err("Размер изображения должен быть от 1 байта до 5 МБ.".into());
                        }
                        let request = api
                            .authorized(&session, Method::POST, ["api", "stickers"])
                            .map_err(|error| error.to_string())?
                            .json(&json!({"name": name.trim(), "image": STANDARD.encode(bytes)}));
                        read_json(request)
                            .await
                            .map(StickerChange::Uploaded)
                            .map_err(|error| error.to_string())
                    }
                    StickerEdit::Rename { id, name } => {
                        let request = api
                            .authorized(&session, Method::PATCH, ["api", "stickers", &id])
                            .map_err(|error| error.to_string())?
                            .json(&json!({"name": name.trim()}));
                        read_json(request)
                            .await
                            .map(StickerChange::Renamed)
                            .map_err(|error| error.to_string())
                    }
                }
            }
            .await;
            Update::StickerMutation(StickerUpdate::Saved(result))
        });
    }

    fn remove_sticker(&mut self, id: String) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let api = self.api.clone();
        self.chat_media.mutating = true;
        self.chat_media.error = None;
        self.launch(async move {
            let result = async {
                read_json::<Value>(api.authorized(
                    &session,
                    Method::DELETE,
                    ["api", "stickers", &id],
                )?)
                .await
            }
            .await;
            Update::StickerMutation(StickerUpdate::Saved(
                result
                    .map(|_| StickerChange::Removed(id))
                    .map_err(|error| error.to_string()),
            ))
        });
    }

    pub(crate) fn apply_sticker_update(&mut self, update: StickerUpdate) {
        self.chat_media.mutating = false;
        let outcome = match update {
            StickerUpdate::Picked(Ok(Some(path))) => {
                if let Some(picker) = &mut self.chat_media.open {
                    let name = path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .map_or_else(String::new, |stem| {
                            stem.chars().take(MAX_STICKER_NAME).collect()
                        });
                    picker.editor = Some(StickerEdit::Upload { path, name });
                }
                return;
            }
            StickerUpdate::Picked(Ok(None)) => return,
            StickerUpdate::Picked(Err(error)) => Err(error),
            StickerUpdate::Saved(result) => result,
        };
        match outcome {
            Ok(change) => {
                if let Some(picker) = &mut self.chat_media.open {
                    picker.editor = None;
                }
                match change {
                    StickerChange::Uploaded(sticker) | StickerChange::Renamed(sticker) => {
                        if let Some(current) = self
                            .chat_media
                            .stickers
                            .iter_mut()
                            .find(|row| row.id == sticker.id)
                        {
                            *current = sticker;
                        } else {
                            self.chat_media.stickers.insert(0, sticker);
                        }
                    }
                    StickerChange::Removed(id) => {
                        self.chat_media.stickers.retain(|row| row.id != id)
                    }
                }
            }
            Err(error) => self.chat_media.error = Some(error),
        }
    }
}

pub(crate) fn render(ctx: &Context, app: &mut App, frame: &eframe::Frame) {
    let Some(mut picker) = app.chat_media.open.take() else {
        return;
    };
    if app.selected_channel.as_deref() != Some(&picker.channel) || app.chat_kind != picker.kind {
        return;
    }
    let response = egui::Modal::new(Id::new("chat-media"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 65.0).clamp(225.0, 410.0));
            let mut action = None;
            ui.horizontal(|ui| {
                let heading = match picker.purpose {
                    Purpose::Composer(_) => t("native.emotes"),
                    Purpose::Reaction(_) => t("common.actions.addReaction"),
                };
                ui.label(RichText::new(heading).font(semibold(18.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui_style::icon_button(
                        ui,
                        Icon::Close,
                        t("common.actions.close"),
                        [26.0, 26.0],
                        !app.chat_media.mutating,
                    )
                    .clicked()
                    {
                        action = Some(Action::Close);
                    }
                });
            });
            ui.horizontal(|ui| {
                if ui_style::tab(ui, t("chat.composer.emoji"), !picker.stickers).clicked()
                    && !app.chat_media.mutating
                {
                    picker.stickers = false;
                }
                if ui_style::tab(ui, "Стикеры", picker.stickers).clicked()
                    && !picker.stickers
                    && !app.chat_media.mutating
                {
                    picker.stickers = true;
                    action = Some(Action::RefreshStickers);
                }
            });
            let height = (ctx.content_rect().height() - 200.0).clamp(62.0, 300.0);
            if picker.stickers {
                show_stickers(ui, app, &mut picker, height).or(action)
            } else {
                show_emojis(ui, &mut picker, height)
                    .map(Action::Emoji)
                    .or(action)
            }
        });
    if response.should_close() && !app.chat_media.mutating {
        return;
    }
    match response.inner {
        Some(Action::Close) => {}
        Some(Action::Emoji(emoji)) => match picker.purpose {
            Purpose::Composer(composer) => crate::chat_mentions::insert(app, ctx, composer, emoji),
            Purpose::Reaction(message) => app.react_from_picker(message, emoji.into()),
        },
        Some(Action::Sticker(token)) => match picker.purpose {
            Purpose::Composer(_) => app.send_chat_text(token, false),
            Purpose::Reaction(message) => app.react_from_picker(message, token),
        },
        Some(Action::RefreshStickers) => {
            app.chat_media.open = Some(picker);
            app.refresh_chat_stickers();
        }
        Some(Action::Browse) => {
            app.chat_media.open = Some(picker);
            app.pick_sticker_file(frame);
        }
        Some(Action::Edit(edit)) => {
            picker.editor = Some(edit);
            app.chat_media.error = None;
            app.chat_media.open = Some(picker);
        }
        Some(Action::CancelEdit) => {
            picker.editor = None;
            app.chat_media.error = None;
            app.chat_media.open = Some(picker);
        }
        Some(Action::Save(edit)) => {
            app.chat_media.open = Some(picker);
            app.save_sticker(edit);
        }
        Some(Action::Remove(id)) => {
            app.chat_media.open = Some(picker);
            app.remove_sticker(id);
        }
        None => app.chat_media.open = Some(picker),
    }
}

fn show_emojis(ui: &mut Ui, picker: &mut Picker, height: f32) -> Option<&'static str> {
    let groups = categories();
    ui.add(
        TextEdit::singleline(&mut picker.query)
            .hint_text("Найти эмодзи")
            .desired_width(f32::INFINITY)
            .char_limit(64),
    );
    let terms = picker.query.to_lowercase();
    let emojis: Vec<_> = if terms.trim().is_empty() {
        ComboBox::from_id_salt("emoji-category")
            .selected_text(&groups[picker.category].0)
            .show_ui(ui, |ui| {
                for (i, (name, _)) in groups.iter().enumerate() {
                    ui.selectable_value(&mut picker.category, i, name);
                }
            });
        groups[picker.category].1.iter().collect()
    } else {
        groups
            .iter()
            .flat_map(|(_, emojis)| emojis)
            .filter(|(emoji, words)| {
                *emoji == terms || terms.split_whitespace().all(|term| words.contains(term))
            })
            .collect()
    };
    if emojis.is_empty() {
        ui.label(RichText::new("Эмодзи не найдены").color(SECONDARY));
        return None;
    }
    let columns = (ui.available_width() / 40.0).max(1.0).floor() as usize;
    let mut selected = None;
    ScrollArea::vertical()
        .id_salt(("emoji-rows", picker.category, terms))
        .max_height(height)
        .show_rows(ui, 34.0, emojis.len().div_ceil(columns), |ui, rows| {
            for row in rows {
                ui.horizontal(|ui| {
                    for (emoji, name) in emojis.iter().skip(row * columns).take(columns).copied() {
                        if ui
                            .add_sized(
                                vec2(34.0, 34.0),
                                egui::Button::new(RichText::new(emoji).size(20.0)),
                            )
                            .on_hover_text(name)
                            .clicked()
                        {
                            selected = Some(emoji.as_str());
                        }
                    }
                });
            }
        });
    selected
}

fn show_stickers(ui: &mut Ui, app: &App, picker: &mut Picker, height: f32) -> Option<Action> {
    let busy = app.chat_media.loading || app.chat_media.mutating;
    if busy {
        ui.spinner();
    }
    if let Some(error) = &app.chat_media.error {
        ui.label(RichText::new(error).color(DANGER));
        if picker.editor.is_none()
            && ui
                .add_enabled(!busy, egui::Button::new(t("common.actions.refresh")))
                .clicked()
        {
            return Some(Action::RefreshStickers);
        }
    }
    if let Some(edit) = &mut picker.editor {
        return show_sticker_editor(ui, edit, busy);
    }

    ui.horizontal(|ui| {
        let width = (ui.available_width() - 112.0).max(85.0);
        ui.add(
            TextEdit::singleline(&mut picker.sticker_query)
                .desired_width(width)
                .hint_text("Найти стикер")
                .char_limit(MAX_STICKER_NAME),
        );
        ui.add_enabled(
            !busy && app.chat_media.stickers.len() < MAX_STICKER_COLLECTION,
            egui::Button::new("Добавить…"),
        )
        .on_hover_text("Загрузить PNG, JPEG, GIF или WebP до 5 МБ")
    })
    .inner
    .clicked()
    .then_some(Action::Browse)
    .map_or_else(
        || sticker_grid(ui, app, height, busy, &picker.sticker_query),
        Some,
    )
}

fn show_sticker_editor(ui: &mut Ui, edit: &mut StickerEdit, busy: bool) -> Option<Action> {
    let (name, submit) = match edit {
        StickerEdit::Upload { path, name } => {
            if let Some(file) = path.file_name() {
                ui.add(egui::Label::new(file.to_string_lossy()).truncate());
            }
            (name, t("spaces.create.icon.upload"))
        }
        StickerEdit::Rename { name, .. } => (name, "Сохранить имя"),
    };
    ui.add_enabled(
        !busy,
        TextEdit::singleline(name)
            .hint_text(t("chat.stickers.name"))
            .char_limit(MAX_STICKER_NAME)
            .desired_width(f32::INFINITY),
    );
    let valid = valid_sticker_name(name);
    ui.horizontal(|ui| {
        if ui_style::primary(ui, submit, !busy && valid).clicked() {
            return Some(Action::Save(edit.clone()));
        }
        ui.add_enabled(!busy, egui::Button::new(t("common.actions.cancel")))
            .clicked()
            .then_some(Action::CancelEdit)
    })
    .inner
}

fn valid_sticker_name(value: &str) -> bool {
    let value = value.trim();
    value.encode_utf16().count() <= MAX_STICKER_NAME
        && !value.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && value
            .chars()
            .any(|c| !c.is_whitespace() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{feff}'))
}

fn sticker_grid(ui: &mut Ui, app: &App, height: f32, busy: bool, search: &str) -> Option<Action> {
    let search = search.trim().to_lowercase();
    let filtered: Vec<_> = app
        .chat_media
        .stickers
        .iter()
        .filter(|sticker| sticker.name.to_lowercase().contains(&search))
        .collect();
    if filtered.is_empty() && !busy {
        let label = if search.is_empty() {
            "В коллекции пока нет стикеров"
        } else {
            t("chat.stickers.noResults")
        };
        ui.label(RichText::new(label).color(SECONDARY));
    }
    let columns = (ui.available_width() / 66.0).max(1.0).floor() as usize;
    ScrollArea::vertical()
        .id_salt("chat-sticker-gallery")
        .max_height(height)
        .show(ui, |ui| {
            let mut choice = None;
            for group in filtered.chunks(columns) {
                ui.horizontal(|ui| {
                    for sticker in group {
                        let Some(url) = sticker_url(&sticker.token) else {
                            continue;
                        };
                        let (tile, response) = ui.allocate_exact_size(
                            vec2(60.0, 60.0),
                            if app.sending || busy {
                                Sense::hover()
                            } else {
                                Sense::click()
                            },
                        );
                        if ui.is_rect_visible(tile) {
                            ui_gifs::paint(ui, app, Some(&url), tile, false, response.hovered());
                        }
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                !app.sending && !busy,
                                &sticker.name,
                            )
                        });
                        if response.clone().on_hover_text(&sticker.name).clicked() {
                            choice = Some(Action::Sticker(sticker.token.clone()));
                        }
                        if !busy {
                            response.context_menu(|ui| {
                                if ui.button(t("chat.stickers.rename")).clicked() {
                                    choice = Some(Action::Edit(StickerEdit::Rename {
                                        id: sticker.id.clone(),
                                        name: sticker.name.clone(),
                                    }));
                                    ui.close();
                                }
                                if ui.button("Убрать из коллекции").clicked() {
                                    choice = Some(Action::Remove(sticker.id.clone()));
                                    ui.close();
                                }
                            });
                        }
                    }
                });
            }
            choice
        })
        .inner
}

pub(crate) fn sticker_url(content: &str) -> Option<Url> {
    if !content.starts_with("sticker:") {
        return None;
    }
    Url::parse(&crate::sticker::sticker_url(content.to_owned()).ok()??).ok()
}

pub(crate) fn show_message_sticker(ui: &mut Ui, app: &App, content: &str) -> bool {
    let Some(url) = sticker_url(content) else {
        return false;
    };
    let width = ui.available_width().clamp(35.0, 160.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, width), Sense::click());
    if ui.is_rect_visible(rect) {
        ui_gifs::paint(ui, app, Some(&url), rect, false, true);
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, t("chat.stickers.sticker"))
    });
    if response.on_hover_text("Открыть стикер").clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url.to_string()));
    }
    true
}

#[test]
fn bundled_emoji_includes_newer_symbols() {
    assert!(
        categories()
            .iter()
            .any(|(_, entries)| entries.iter().any(|(emoji, _)| emoji == "🫶"))
    );
}

#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_sticker_picker_round_trip() {
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use std::collections::HashSet;

    use crate::server_smoke::{required_env, wait_for};
    let mut app = App::new(&Context::default()).unwrap();
    app.server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    assert!(app.server.starts_with("http://127.0.0.1:"));
    app.username = required_env("BACKSPACE_NATIVE_TEST_USERNAME");
    app.password = required_env("BACKSPACE_NATIVE_TEST_PASSWORD");
    let mut events = HashSet::new();
    app.login();
    wait_for(
        &mut app,
        &mut events,
        "load text chat for sticker",
        |app, _| app.socket_ready && app.selected_channel.is_some() && !app.loading_messages,
    );
    app.select_channel(required_env("BACKSPACE_NATIVE_TEST_STICKERS_CHANNEL"));
    wait_for(
        &mut app,
        &mut events,
        "open dedicated sticker channel",
        |app, _| !app.loading_messages,
    );

    let mut image = tempfile::NamedTempFile::new().unwrap();
    DynamicImage::ImageRgba8(RgbaImage::from_pixel(16, 16, Rgba([124, 108, 246, 255])))
        .write_to(image.as_file_mut(), ImageFormat::Png)
        .unwrap();
    app.save_sticker(StickerEdit::Upload {
        path: image.path().to_path_buf(),
        name: "Проверка стикера".into(),
    });
    wait_for(
        &mut app,
        &mut events,
        "upload a personal sticker",
        |app, _| !app.chat_media.mutating,
    );
    assert!(app.chat_media.error.is_none(), "{:?}", app.chat_media.error);
    let sticker = app.chat_media.stickers.first().unwrap();
    let (id, token) = (sticker.id.clone(), sticker.token.clone());
    assert!(sticker_url(&token).is_some());

    let session = app.session.as_ref().unwrap();
    let instance: Value = app
        .runtime
        .block_on(read_json(
            app.api
                .authorized(session, Method::GET, ["api", "instance", "info"])
                .unwrap(),
        ))
        .unwrap();
    let supports_rename = instance["version"].as_str().is_some_and(|version| {
        let mut parts = version.split('.').map(|part| part.parse::<u32>().ok());
        matches!(
            (parts.next(), parts.next()),
            (Some(Some(1)), Some(Some(12..))) | (Some(Some(2..)), _)
        )
    });
    if supports_rename {
        app.save_sticker(StickerEdit::Rename {
            id: id.clone(),
            name: "Новое имя".into(),
        });
        wait_for(
            &mut app,
            &mut events,
            "rename a personal sticker",
            |app, _| !app.chat_media.mutating,
        );
        assert!(app.chat_media.error.is_none(), "{:?}", app.chat_media.error);
        assert!(
            app.chat_media
                .stickers
                .iter()
                .any(|entry| entry.id == id && entry.name == "Новое имя")
        );
    }

    app.refresh_chat_stickers();
    wait_for(&mut app, &mut events, "load personal stickers", |app, _| {
        !app.chat_media.loading
            && app
                .chat_media
                .stickers
                .iter()
                .any(|entry| entry.token == token)
    });
    app.draft = "Черновик".to_owned();
    app.send_chat_text(token.clone(), false);
    wait_for(
        &mut app,
        &mut events,
        "send a sticker without replacing the draft",
        |app, _| !app.sending && app.messages.iter().any(|message| message.content == token),
    );
    assert_eq!(app.draft, "Черновик");
    let message = app
        .messages
        .iter()
        .find(|message| message.content == token)
        .unwrap()
        .id
        .clone();
    app.react_from_picker(message.clone(), token.clone());
    wait_for(
        &mut app,
        &mut events,
        "react with a personal sticker",
        |app, _| {
            app.messages.iter().any(|row| {
                row.id == message && row.reactions.iter().any(|reaction| reaction.emoji == token)
            })
        },
    );
    app.remove_sticker(id.clone());
    wait_for(
        &mut app,
        &mut events,
        "remove a personal sticker",
        |app, _| {
            !app.chat_media.mutating && app.chat_media.stickers.iter().all(|entry| entry.id != id)
        },
    );
}
