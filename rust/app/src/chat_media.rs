use std::{ops::Range, sync::OnceLock};

use eframe::egui::{self, ComboBox, Context, Id, RichText, ScrollArea, Sense, TextEdit, Ui, vec2};
use reqwest::Method;
use serde::Deserialize;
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
    name: String,
    token: String,
}

#[derive(Default)]
pub(crate) struct State {
    open: Option<Picker>,
    stickers: Vec<PersonalSticker>,
    loading: bool,
    error: Option<String>,
}

struct Picker {
    channel: String,
    kind: ChatKind,
    composer: Id,
    category: usize,
    query: String,
    stickers: bool,
}

enum Action {
    Close,
    RefreshStickers,
    Emoji(&'static str),
    Sticker(String),
}

impl App {
    pub(crate) fn open_chat_media(&mut self, composer: Id) {
        let Some(channel) = self.selected_channel.clone() else {
            return;
        };
        self.chat_media.open = Some(Picker {
            channel,
            kind: self.chat_kind,
            composer,
            category: 0,
            query: String::new(),
            stickers: false,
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
}

pub(crate) fn render(ctx: &Context, app: &mut App) {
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
                ui.label(RichText::new("Эмодзи и стикеры").font(semibold(18.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui_style::icon_button(ui, Icon::Close, "Закрыть", [26.0, 26.0], true)
                        .clicked()
                    {
                        action = Some(Action::Close);
                    }
                });
            });
            ui.horizontal(|ui| {
                if ui_style::tab(ui, "Эмодзи", !picker.stickers).clicked() {
                    picker.stickers = false;
                }
                if ui_style::tab(ui, "Стикеры", picker.stickers).clicked() && !picker.stickers
                {
                    picker.stickers = true;
                    action = Some(Action::RefreshStickers);
                }
            });
            let height = (ctx.content_rect().height() - 200.0).clamp(62.0, 300.0);
            if picker.stickers {
                show_stickers(ui, app, height).or(action)
            } else {
                show_emojis(ui, &mut picker, height)
                    .map(Action::Emoji)
                    .or(action)
            }
        });
    if response.should_close() {
        return;
    }
    match response.inner {
        Some(Action::Close) => {}
        Some(Action::Emoji(emoji)) => insert_emoji(ctx, picker.composer, &mut app.draft, emoji),
        Some(Action::Sticker(token)) => app.send_chat_text(token, false),
        Some(Action::RefreshStickers) => {
            app.chat_media.open = Some(picker);
            app.refresh_chat_stickers();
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

fn show_stickers(ui: &mut Ui, app: &App, height: f32) -> Option<Action> {
    if app.chat_media.loading {
        ui.spinner();
    }
    if let Some(error) = &app.chat_media.error {
        ui.label(RichText::new(error).color(DANGER));
        if ui.button("Обновить").clicked() {
            return Some(Action::RefreshStickers);
        }
    } else if app.chat_media.stickers.is_empty() && !app.chat_media.loading {
        ui.label(RichText::new("В коллекции пока нет стикеров").color(SECONDARY));
    }
    let columns = (ui.available_width() / 66.0).max(1.0).floor() as usize;
    ScrollArea::vertical()
        .id_salt("chat-sticker-gallery")
        .max_height(height)
        .show(ui, |ui| {
            let mut choice = None;
            for group in app.chat_media.stickers.chunks(columns) {
                ui.horizontal(|ui| {
                    for sticker in group {
                        let Some(url) = sticker_url(&sticker.token) else {
                            continue;
                        };
                        let (tile, response) = ui.allocate_exact_size(
                            vec2(60.0, 60.0),
                            if app.sending {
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
                                !app.sending,
                                &sticker.name,
                            )
                        });
                        if response.on_hover_text(&sticker.name).clicked() {
                            choice = Some(Action::Sticker(sticker.token.clone()));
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
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Стикер"));
    if response.on_hover_text("Открыть стикер").clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url.to_string()));
    }
    true
}

fn insert_emoji(ctx: &Context, composer: Id, draft: &mut String, emoji: &str) {
    use egui::{
        text::{CCursor, CCursorRange},
        text_edit::TextEditState,
    };

    let mut state = TextEditState::load(ctx, composer).unwrap_or_default();
    let range = state.cursor.char_range().map_or_else(
        || {
            let end = draft.chars().count();
            end..end
        },
        |range| range.as_sorted_char_range(),
    );
    let cursor = replace_chars(draft, range, emoji);
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
    state.store(ctx, composer);
    ctx.memory_mut(|memory| memory.request_focus(composer));
}

fn replace_chars(draft: &mut String, range: Range<usize>, text: &str) -> usize {
    let byte_index = |char_index| {
        draft
            .char_indices()
            .nth(char_index)
            .map_or(draft.len(), |(i, _)| i)
    };
    let bytes = byte_index(range.start)..byte_index(range.end);
    let position = draft[..bytes.start].chars().count() + text.chars().count();
    draft.replace_range(bytes, text);
    position
}

#[test]
fn emoji_selection_replaces_a_unicode_range() {
    let mut draft = "Привет 🙂 мир".to_owned();
    assert_eq!(replace_chars(&mut draft, 7..8, "🫶"), 8);
    assert_eq!(draft, "Привет 🫶 мир");
    assert!(
        categories()
            .iter()
            .any(|(_, entries)| entries.iter().any(|(emoji, _)| emoji == "🫶"))
    );
}

#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_sticker_picker_round_trip() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use std::{collections::HashSet, io::Cursor};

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

    let session = app.session.as_ref().unwrap();
    let mut image = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(RgbaImage::from_pixel(16, 16, Rgba([124, 108, 246, 255])))
        .write_to(&mut image, ImageFormat::Png)
        .unwrap();
    let request = app.api.authorized(session, Method::POST, ["api", "stickers"]).unwrap()
        .json(&serde_json::json!({"name": "Проверка стикера", "image": STANDARD.encode(image.into_inner())}));
    let sticker: PersonalSticker = app.runtime.block_on(read_json(request)).unwrap();
    assert!(sticker_url(&sticker.token).is_some());

    app.refresh_chat_stickers();
    wait_for(&mut app, &mut events, "load personal stickers", |app, _| {
        app.chat_media
            .stickers
            .iter()
            .any(|entry| entry.token == sticker.token)
    });
    app.draft = "Черновик".to_owned();
    app.send_chat_text(sticker.token.clone(), false);
    wait_for(
        &mut app,
        &mut events,
        "send a sticker without replacing the draft",
        |app, _| {
            !app.sending
                && app
                    .messages
                    .iter()
                    .any(|message| message.content == sticker.token)
        },
    );
    assert_eq!(app.draft, "Черновик");
}
