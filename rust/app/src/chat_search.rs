use crate::i18n::{count, t};
use chrono::{Local, NaiveDate, TimeZone};
use eframe::egui::{self, RichText, ScrollArea, TextEdit, Ui};
use reqwest::Method;
use serde::Deserialize;
use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

use crate::{
    App, ChatKind, Update,
    api::{ApiError, ChatMessage, read_json},
    direct::DirectMessage,
    ui::{DANGER, SECONDARY, display_name, semibold},
    ui_style::{self, Icon},
};

const PAGE: usize = 25;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Contains {
    #[default]
    Any,
    File,
    Image,
    Link,
}

impl Contains {
    fn value(self) -> &'static str {
        match self {
            Self::Any => "",
            Self::File => "file",
            Self::Image => "image",
            Self::Link => "link",
        }
    }

    fn label(self) -> &'static str {
        t(match self {
            Self::Any => "search.filters.has.any",
            Self::File => "search.filters.has.file",
            Self::Image => "search.filters.has.image",
            Self::Link => "search.filters.has.link",
        })
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
struct Filters {
    author: String,
    has: Contains,
    before: String,
    after: String,
}

impl Filters {
    fn dates_valid(&self) -> bool {
        let dates = [self.before.trim(), self.after.trim()];
        dates.iter().all(|s| {
            s.is_empty() || (s.len() == 10 && NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
        }) && (dates.contains(&"") || dates[0] > dates[1])
    }
    fn parameters(&self, query: &str) -> Vec<(&'static str, String)> {
        [
            ("q", query.trim()),
            ("from", self.author.trim().trim_start_matches('@').trim()),
            ("has", self.has.value()),
            ("before", self.before.trim()),
            ("after", self.after.trim()),
        ]
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| (key, value.to_owned()))
        .collect()
    }
}

#[derive(Default)]
pub(crate) struct Search {
    query: String,
    filters: Filters,
    pub(crate) filters_open: bool,
    focus: bool,
    deadline: Option<Instant>,
    scroll_to_result: bool,
    submitted: Vec<(&'static str, String)>,
    revision: u64,
    busy: bool,
    results: Vec<ChatMessage>,
    total: usize,
    offset: usize,
    context: Option<(String, Vec<ChatMessage>)>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    results: Vec<T>,
    total_count: usize,
}

pub(crate) enum ResultData {
    Matches {
        messages: Vec<ChatMessage>,
        total: usize,
        append: bool,
    },
    Context {
        target: String,
        messages: Vec<ChatMessage>,
    },
}

enum Request {
    Search(bool),
    Context(String),
}

pub(crate) fn anchor(ctx: &egui::Context, button: egui::Rect) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("chat-search-anchor"), button));
}

impl Search {
    fn changed(&mut self, now: Instant) {
        // Revoke any in-flight result as soon as the field changes.
        self.revision = 0;
        self.busy = false;
        self.error = None;
        self.submitted.clear();
        self.results.clear();
        self.total = 0;
        self.offset = 0;
        self.deadline = (self.filters.dates_valid()
            && !self.filters.parameters(&self.query).is_empty())
        .then(|| now + Duration::from_millis(300));
    }
}

fn fields(ui: &mut Ui, search: &mut Search) -> bool {
    let before = search.filters.clone();
    let mut changed = false;
    let mut editing = false;
    egui::Frame::NONE
        .fill(egui::Color32::from_rgb(16, 16, 23))
        .corner_radius(8)
        .stroke(egui::Stroke::new(1.0_f32, ui_style::BORDER))
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (icon, _) =
                    ui.allocate_exact_size(egui::vec2(16.0, 27.0), egui::Sense::hover());
                ui_style::paint_icon(ui, icon.center(), Icon::Search, ui_style::MUTED);
                let width = (ui.available_width() - 35.0).max(56.0);
                let query = ui.add(
                    TextEdit::singleline(&mut search.query)
                        .desired_width(width)
                        .frame(false)
                        .char_limit(200)
                        .font(egui::FontId::proportional(14.0))
                        .hint_text(t("search.input.placeholder")),
                );
                if std::mem::take(&mut search.focus) {
                    query.request_focus();
                }
                editing = query.has_focus() || query.lost_focus();
                changed = query.changed();
                if !search.query.is_empty()
                    && ui_style::icon_button(
                        ui,
                        Icon::Close,
                        t("common.actions.clear"),
                        [22., 22.],
                        true,
                    )
                    .clicked()
                {
                    search.query.clear();
                    query.request_focus();
                    changed = true;
                }
            });
        });
    let filters = &mut search.filters;
    ui.horizontal_wrapped(|ui| {
        let active = filters != &Filters::default();
        let (arrow, response) = ui.allocate_exact_size(egui::vec2(14., 21.), egui::Sense::click());
        ui_style::paint_icon(
            ui,
            arrow.center(),
            if search.filters_open {
                Icon::Down
            } else {
                Icon::Right
            },
            SECONDARY,
        );
        let text = RichText::new(t("search.filters.toggle"))
            .size(12.)
            .color(SECONDARY);
        if ui.add(egui::Button::new(text).frame(false)).clicked() || response.clicked() {
            search.filters_open = !search.filters_open;
        }
        if active {
            let (dot, _) = ui.allocate_exact_size(egui::vec2(7., 10.), egui::Sense::hover());
            ui.painter()
                .circle_filled(dot.center(), 3., crate::ui::ACCENT);
        }
        if active && ui.small_button(t("common.actions.reset")).clicked() {
            *filters = Filters::default();
        }
    });
    if search.filters_open {
        ui.columns(2, |cols| {
            let from = &mut cols[0];
            from.label(
                RichText::new(t("search.filters.from.label"))
                    .color(SECONDARY)
                    .size(12.),
            );
            let author = from.add(
                TextEdit::singleline(&mut filters.author)
                    .desired_width(f32::INFINITY)
                    .char_limit(64)
                    .hint_text(t("search.filters.from.placeholder")),
            );
            editing |= author.has_focus() || author.lost_focus();
            let has = &mut cols[1];
            has.label(
                RichText::new(t("search.filters.has.label"))
                    .color(SECONDARY)
                    .size(12.),
            );
            egui::ComboBox::from_id_salt("search-has")
                .width(has.available_width())
                .selected_text(filters.has.label())
                .show_ui(has, |ui| {
                    for choice in [
                        Contains::Any,
                        Contains::File,
                        Contains::Image,
                        Contains::Link,
                    ] {
                        ui.selectable_value(&mut filters.has, choice, choice.label());
                    }
                });
        });
        ui.columns(2, |cols| {
            for (ui, (key, value)) in cols.iter_mut().zip([
                ("search.filters.before.label", &mut filters.before),
                ("search.filters.after.label", &mut filters.after),
            ]) {
                ui.label(RichText::new(t(key)).color(SECONDARY).size(12.));
                let date = ui.add(
                    TextEdit::singleline(value)
                        .desired_width(f32::INFINITY)
                        .char_limit(10)
                        .hint_text("YYYY-MM-DD"),
                );
                editing |= date.has_focus() || date.lost_focus();
            }
        });
    }
    let valid = filters.dates_valid();
    if !valid {
        ui.label(RichText::new(t("native.invalidDate")).color(DANGER));
    }
    ui_style::rule(ui);
    let now = Instant::now();
    if changed || search.filters != before {
        search.changed(now);
    }
    let enter = editing && crate::ui::plain_enter(ui);
    let due = search.deadline.is_some_and(|when| when <= now);
    if enter || due {
        search.deadline = None;
        return valid && !search.busy && !search.filters.parameters(&search.query).is_empty();
    }
    if let Some(deadline) = search.deadline {
        ui.ctx()
            .request_repaint_after(deadline.saturating_duration_since(now));
    }
    false
}

pub(crate) fn render(ctx: &egui::Context, app: &mut App) {
    if app.selected_channel.is_none() {
        app.chat_search = None;
    } else if app.settings_page.is_none()
        && !app.direct.search_open
        && ctx.memory(|memory| memory.top_modal_layer().is_none())
        && ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
    {
        app.open_chat_search();
    }
    let Some(search) = app.chat_search.as_mut() else {
        return;
    };
    let mut request = None;
    let bounds = ctx.content_rect();
    let id = egui::Id::new("chat-search");
    let width = (bounds.width() - 44.).clamp(170., 394.);
    let anchor = ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("chat-search-anchor")));
    let right = anchor
        .map_or(10., |r| bounds.right() - r.right())
        .clamp(8., (bounds.width() - width - 34.).max(8.));
    let top = anchor
        .map_or(80., |r| r.bottom() + 8.)
        .min((bounds.height() - 230.).max(8.));
    let area =
        egui::Modal::default_area(id).anchor(egui::Align2::RIGHT_TOP, egui::vec2(-right, top));
    let dialog = egui::Modal::new(id)
        .area(area)
        .backdrop_color(egui::Color32::TRANSPARENT)
        .frame(ui_style::modal_frame(ctx).inner_margin(12))
        .show(ctx, |ui| {
            ui.set_width(width);
            ScrollArea::vertical()
                .id_salt(("search-body", search.context.is_some()))
                .max_height((bounds.height() - top - 42.0).clamp(32.0, 474.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if search.context.is_none() {
                        if fields(ui, search) {
                            request = Some(Request::Search(false));
                        }
                    } else if ui.button(t("common.actions.back")).clicked() {
                        search.context = None;
                    }
                    if let Some(error) = &search.error {
                        ui.label(RichText::new(error).color(DANGER));
                    }
                    if search.busy {
                        ui.spinner();
                    }
                    if let Some((id, messages)) = &search.context {
                        for message in messages {
                            if *id == message.id {
                                let target = egui::Frame::NONE
                                    .fill(ui_style::ELEVATED)
                                    .inner_margin(egui::Margin::same(6))
                                    .show(ui, |ui| message_preview(ui, message));
                                if std::mem::take(&mut search.scroll_to_result) {
                                    target.response.scroll_to_me(Some(egui::Align::Center));
                                }
                            } else {
                                message_preview(ui, message);
                            }
                            ui_style::rule(ui);
                        }
                    } else if search.submitted.is_empty() {
                        if !search.busy && search.deadline.is_none() && search.error.is_none() {
                            ui.vertical_centered(|ui| {
                                ui.add_space(16.);
                                ui.label(
                                    RichText::new(t("search.results.hint"))
                                        .color(SECONDARY)
                                        .size(13.),
                                );
                                ui.add_space(16.);
                            });
                        }
                    } else if search.results.is_empty() && !search.busy && search.error.is_none() {
                        ui.weak(t("search.results.empty"));
                    } else if !search.results.is_empty() {
                        ui.label(
                            RichText::new(count("search.results.count", search.total))
                                .color(SECONDARY),
                        );
                        for message in &search.results {
                            ui.push_id(&message.id, |ui| {
                                message_preview(ui, message);
                                if ui
                                    .add_enabled(
                                        !search.busy,
                                        egui::Button::new(t("native.showContext")).frame(false),
                                    )
                                    .clicked()
                                {
                                    request = Some(Request::Context(message.id.clone()));
                                }
                                ui_style::rule(ui);
                            });
                        }
                        if search.offset < search.total
                            && ui
                                .add_enabled(
                                    !search.busy,
                                    egui::Button::new(t("search.results.loadMore").replace(
                                        "{{remaining}}",
                                        &(search.total - search.offset).to_string(),
                                    )),
                                )
                                .clicked()
                        {
                            request = Some(Request::Search(true));
                        }
                    }
                });
        });
    if dialog.should_close() {
        app.chat_search = None;
    } else if let Some(request) = request {
        app.request_chat_search(request);
    }
}

fn message_preview(ui: &mut Ui, message: &ChatMessage) {
    let name = message
        .user
        .as_ref()
        .map_or(t("native.member"), display_name);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(name).font(semibold(13.0)));
        if let Some(time) = Local.timestamp_millis_opt(message.created_at).single() {
            ui.weak(time.format("%d.%m.%Y %H:%M").to_string());
        }
        if !message.attachments.is_empty() {
            ui.weak(count(
                "search.results.attachments",
                message.attachments.len(),
            ));
        }
    });
    let body = crate::message_text(&message.content);
    let preview: Cow<'_, str> = if body.chars().nth(800).is_some() {
        Cow::Owned(body.chars().take(800).chain(['…']).collect())
    } else {
        body
    };
    ui.add(egui::Label::new(preview.as_ref()).wrap().selectable(true));
}

impl App {
    pub(crate) fn open_chat_search(&mut self) {
        if self.selected_channel.is_some() && self.chat_search.is_none() {
            self.chat_search = Some(Search {
                focus: true,
                ..Default::default()
            });
        }
    }

    pub(crate) fn jump_to_message(&mut self, target: String) {
        self.open_chat_search();
        self.request_chat_search(Request::Context(target));
    }

    fn request_chat_search(&mut self, request: Request) {
        let session = self.chat_session().cloned();
        let (Some(search), Some(session), Some(channel)) = (
            self.chat_search.as_mut(),
            session,
            self.selected_channel.clone(),
        ) else {
            return;
        };
        let append = matches!(request, Request::Search(true));
        if search.busy {
            return;
        }
        if matches!(request, Request::Search(false)) {
            let params = search.filters.parameters(&search.query);
            if params.is_empty() || !search.filters.dates_valid() {
                return;
            }
            search.submitted = params;
            search.offset = 0;
            search.total = 0;
            search.results.clear();
        }
        let mut params = search.submitted.clone();
        params.extend([
            ("limit", PAGE.to_string()),
            ("offset", search.offset.to_string()),
        ]);
        search.busy = true;
        search.error = None;
        self.chat_search_revision = self.chat_search_revision.wrapping_add(1);
        search.revision = self.chat_search_revision;
        let revision = search.revision;
        let kind = self.chat_kind;
        let api = self.api.clone();
        self.launch(async move {
            let result = async {
                let root = if kind == ChatKind::Channel {
                    "channels"
                } else {
                    "dm"
                };
                match request {
                    Request::Search(_) => {
                        let req = api
                            .authorized(&session, Method::GET, ["api", root, &channel, "search"])?
                            .query(&params);
                        let (mut messages, total) = if kind == ChatKind::Channel {
                            let page: Page<ChatMessage> = read_json(req).await?;
                            (page.results, page.total_count)
                        } else {
                            let page: Page<DirectMessage> = read_json(req).await?;
                            (
                                page.results.into_iter().map(ChatMessage::from).collect(),
                                page.total_count,
                            )
                        };
                        for message in &mut messages {
                            message.channel_id.clone_from(&channel);
                        }
                        Ok(ResultData::Matches {
                            messages,
                            total,
                            append,
                        })
                    }
                    Request::Context(target) => {
                        let req = api
                            .authorized(
                                &session,
                                Method::GET,
                                ["api", root, &channel, "messages", "around"],
                            )?
                            .query(&[("messageId", target.as_str()), ("limit", "12")]);
                        let mut messages: Vec<ChatMessage> = if kind == ChatKind::Channel {
                            read_json(req).await?
                        } else {
                            read_json::<Vec<DirectMessage>>(req)
                                .await?
                                .into_iter()
                                .map(ChatMessage::from)
                                .collect()
                        };
                        for message in &mut messages {
                            message.channel_id.clone_from(&channel);
                        }
                        messages.sort_by(crate::message_order);
                        Ok(ResultData::Context { target, messages })
                    }
                }
            }
            .await;
            Update::SearchChat { revision, result }
        });
    }

    pub(crate) fn apply_chat_search(
        &mut self,
        revision: u64,
        result: Result<ResultData, ApiError>,
    ) {
        let Some(search) = self
            .chat_search
            .as_mut()
            .filter(|search| search.revision == revision)
        else {
            return;
        };
        search.busy = false;
        match result {
            Ok(ResultData::Matches {
                messages,
                total,
                append,
            }) => {
                if messages.is_empty() {
                    search.offset = total;
                } else {
                    search.offset += messages.len();
                }
                search.total = total;
                if !append {
                    search.results.clear();
                }
                search.results.extend(messages);
            }
            Ok(ResultData::Context { target, messages }) => {
                search.scroll_to_result = true;
                search.context = Some((target, messages))
            }
            Err(error) => search.error = Some(error.to_string()),
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_search_messages_and_context() {
    use crate::server_smoke::wait_for;
    use std::collections::HashSet;
    let mut app = App::new(&egui::Context::default()).unwrap();
    app.server = std::env::var("BACKSPACE_NATIVE_TEST_ORIGIN").unwrap();
    assert!(app.server.starts_with("http://127.0.0.1:"));
    app.username = std::env::var("BACKSPACE_NATIVE_TEST_USERNAME").unwrap();
    app.password = std::env::var("BACKSPACE_NATIVE_TEST_PASSWORD").unwrap();
    let mut events = HashSet::new();
    app.login();
    wait_for(
        &mut app,
        &mut events,
        "load text chat before search",
        |app, _| app.socket_ready && app.selected_channel.is_some() && !app.loading_messages,
    );
    app.select_channel(std::env::var("BACKSPACE_NATIVE_TEST_SEARCH_CHANNEL").unwrap());
    wait_for(
        &mut app,
        &mut events,
        "open dedicated search channel",
        |app, _| !app.loading_messages,
    );
    let query = "Текст для нативного поиска https://example.org/";
    app.draft = query.into();
    app.send_message();
    wait_for(
        &mut app,
        &mut events,
        "save searchable message",
        |app, _| !app.sending && app.messages.iter().any(|message| message.content == query),
    );
    app.open_chat_search();
    let search = app.chat_search.as_mut().unwrap();
    search.query = query.into();
    search.filters = Filters {
        has: Contains::Link,
        author: format!("@{}", app.session.as_ref().unwrap().user.username),
        before: "2099-01-01".into(),
        after: "2000-01-01".into(),
    };
    app.request_chat_search(Request::Search(false));
    wait_for(
        &mut app,
        &mut events,
        "find the message through the server",
        |app, _| {
            app.chat_search.as_ref().is_some_and(|search| {
                !search.busy
                    && search
                        .results
                        .iter()
                        .any(|message| message.content == query)
            })
        },
    );
    let target = app.chat_search.as_ref().unwrap().results[0].id.clone();
    app.request_chat_search(Request::Context(target.clone()));
    wait_for(
        &mut app,
        &mut events,
        "show the result in context",
        |app, _| {
            app.chat_search
                .as_ref()
                .and_then(|search| search.context.as_ref())
                .is_some_and(|(id, messages)| {
                    id == &target && messages.iter().any(|message| message.id == target)
                })
        },
    );
}

#[cfg(test)]
#[test]
fn filters_use_iso_dates_and_omit_blank_fields() {
    let mut filters = Filters::default();
    assert!(filters.parameters("  ").is_empty());
    filters.has = Contains::Image;
    filters.author = "  @sam ".into();
    assert_eq!(
        filters.parameters(" "),
        [("from", "sam".into()), ("has", "image".into())]
    );
    filters.after = "2024-02-29".into();
    assert!(filters.dates_valid());
    filters.before = "2024-02-28".into();
    assert!(!filters.dates_valid());
    filters.before = "2025-02-29".into();
    assert!(!filters.dates_valid());
    filters.before = "2025-04-04".into();
    assert!(filters.dates_valid());
}

#[cfg(test)]
#[test]
fn edits_cancel_stale_results_before_the_next_debounce() {
    let mut app = crate::ui_preview::fixture(&egui::Context::default());
    app.open_chat_search();
    let search = app.chat_search.as_mut().unwrap();
    search.revision = 12;
    search.busy = true;
    let now = Instant::now();
    search.query = "new".into();
    search.changed(now);
    assert_eq!(search.deadline, Some(now + Duration::from_millis(300)));
    app.apply_chat_search(
        12,
        Ok(ResultData::Matches {
            messages: vec![],
            total: 7,
            append: false,
        }),
    );
    let search = app.chat_search.as_mut().unwrap();
    assert_eq!(search.total, 0);
    search.query.clear();
    search.changed(now);
    assert!(search.deadline.is_none());
}
