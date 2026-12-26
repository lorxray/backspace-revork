use eframe::egui::{self, RichText, ScrollArea, TextEdit, Ui};
use reqwest::Method;
use serde::Deserialize;
use std::borrow::Cow;

use crate::{
    App, ChatKind, Update,
    api::{ApiError, ChatMessage, read_json},
    direct::DirectMessage,
    ui::{DANGER, SECONDARY, display_name, semibold},
    ui_style::{self, Icon},
};

const PAGE: usize = 25;

#[derive(Default)]
pub(crate) struct Search {
    query: String,
    author: String,
    submitted: (String, String),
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

pub(crate) fn render(ctx: &egui::Context, app: &mut App) {
    if app.selected_channel.is_none() {
        app.chat_search = None;
    } else if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
        app.open_chat_search();
    }
    let Some(search) = app.chat_search.as_mut() else {
        return;
    };
    let mut request = None;
    let dialog = egui::Modal::new(egui::Id::new("chat-search"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 66.0).clamp(245.0, 545.0));
            let mut close = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Поиск по сообщениям").font(semibold(19.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui_style::icon_button(ui, Icon::Close, "Закрыть", [26.0, 26.0], true)
                        .clicked();
                });
            });
            if search.context.is_none() {
                let query = ui.add(
                    TextEdit::singleline(&mut search.query)
                        .desired_width(f32::INFINITY)
                        .char_limit(200)
                        .hint_text("Фраза или слово"),
                );
                let author = ui.add(
                    TextEdit::singleline(&mut search.author)
                        .desired_width(f32::INFINITY)
                        .char_limit(64)
                        .hint_text("Имя автора (необязательно)"),
                );
                let enter = (query.has_focus()
                    || query.lost_focus()
                    || author.has_focus()
                    || author.lost_focus())
                    && crate::ui::plain_enter(ui);
                let enabled = !search.busy
                    && (!search.query.trim().is_empty() || !search.author.trim().is_empty());
                if (ui_style::primary(ui, "Найти", enabled).clicked() || enter) && enabled {
                    request = Some(Request::Search(false));
                }
            } else if ui.button("‹ К результатам").clicked() {
                search.context = None;
            }
            if let Some(error) = &search.error {
                ui.label(RichText::new(error).color(DANGER));
            }
            if search.busy {
                ui.spinner();
            }
            ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 215.0).clamp(60.0, 440.0))
                .show(ui, |ui| {
                    if let Some((id, messages)) = &search.context {
                        for message in messages {
                            if *id == message.id {
                                egui::Frame::NONE
                                    .fill(ui_style::ELEVATED)
                                    .inner_margin(egui::Margin::same(6))
                                    .show(ui, |ui| message_preview(ui, message));
                            } else {
                                message_preview(ui, message);
                            }
                            ui_style::rule(ui);
                        }
                    } else if !search.submitted.0.is_empty() || !search.submitted.1.is_empty() {
                        ui.label(
                            RichText::new(format!("Найдено: {}", search.total)).color(SECONDARY),
                        );
                        for message in &search.results {
                            ui.push_id(&message.id, |ui| {
                                message_preview(ui, message);
                                if ui
                                    .add_enabled(
                                        !search.busy,
                                        egui::Button::new("Показать в контексте").frame(false),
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
                                .add_enabled(!search.busy, egui::Button::new("Ещё результаты"))
                                .clicked()
                        {
                            request = Some(Request::Search(true));
                        }
                    }
                });
            close
        });
    if dialog.inner || dialog.should_close() {
        app.chat_search = None;
    } else if let Some(request) = request {
        app.request_chat_search(request);
    }
}

fn message_preview(ui: &mut Ui, message: &ChatMessage) {
    let name = message.user.as_ref().map_or("Участник", display_name);
    ui.label(RichText::new(name).font(semibold(13.0)));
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
            self.chat_search = Some(Search::default());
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
            search.submitted = (
                search.query.trim().to_owned(),
                search.author.trim().trim_start_matches('@').to_owned(),
            );
            search.offset = 0;
        }
        let offset = search.offset;
        let (query, author) = search.submitted.clone();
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
                            .query(&[
                                ("q", query),
                                ("from", author),
                                ("limit", PAGE.to_string()),
                                ("offset", offset.to_string()),
                            ]);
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
                search.offset += messages.len();
                search.total = total;
                if !append {
                    search.results.clear();
                }
                search.results.extend(messages);
            }
            Ok(ResultData::Context { target, messages }) => {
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
    let query = "Текст для нативного поиска";
    app.draft = query.into();
    app.send_message();
    wait_for(
        &mut app,
        &mut events,
        "save searchable message",
        |app, _| !app.sending && app.messages.iter().any(|message| message.content == query),
    );
    app.open_chat_search();
    app.chat_search.as_mut().unwrap().query = query.into();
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
