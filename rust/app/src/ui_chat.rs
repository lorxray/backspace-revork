use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};
use eframe::egui::{
    Align, Align2, Button, Color32, Event, FontId, Frame, Key, KeyboardShortcut, Label, Layout,
    Margin, Modifiers, Pos2, Rect, RichText, ScrollArea, Sense, Shadow, Stroke, TextStyle, Ui,
    WidgetInfo, WidgetType,
    epaint::{CubicBezierShape, Shape},
    vec2,
};

use crate::{
    App, ChatKind,
    api::{ChatMessage, User},
    direct::DirectChannel,
    ui::{can_show_members, semibold, user_avatar},
};

const TITLE: Color32 = Color32::from_rgb(239, 239, 239);
const MESSAGE: Color32 = Color32::from_rgb(216, 216, 222);
const SECONDARY: Color32 = Color32::from_rgb(160, 160, 170);
const TERTIARY: Color32 = Color32::from_rgb(92, 92, 104);
const BORDER: Color32 = Color32::from_rgb(34, 34, 44);
const ELEVATED: Color32 = Color32::from_rgb(37, 37, 48);
const PRIMARY: Color32 = Color32::from_rgb(124, 108, 246);
const PRIMARY_HOVER: Color32 = Color32::from_rgb(107, 92, 224);
const ONLINE: Color32 = Color32::from_rgb(134, 239, 172);
const DANGER: Color32 = Color32::from_rgb(252, 165, 165);
const GROUP_GAP_MS: i64 = 5 * 60 * 1000;
const ROW_INSET: i8 = 20;

fn current_direct(app: &App) -> Option<(&DirectChannel, &User)> {
    let viewer = &app.chat_session()?.user;
    let id = app.selected_channel.as_deref()?;
    app.direct
        .channels
        .iter()
        .find(|dialog| dialog.id == id)
        .map(|dialog| (dialog, viewer))
}

fn current_title(app: &App) -> Option<String> {
    match app.chat_kind {
        ChatKind::Channel => {
            let id = app.selected_channel.as_deref()?;
            app.channels
                .iter()
                .find(|channel| channel.id == id)
                .map(|channel| channel.name.clone())
        }
        ChatKind::Direct => current_direct(app).map(|(dialog, viewer)| dialog.title(&viewer.id)),
    }
}

fn is_voice_chat(app: &App) -> bool {
    app.chat_kind == ChatKind::Channel
        && app.channels.iter().any(|channel| {
            Some(channel.id.as_str()) == app.selected_channel.as_deref() && channel.kind == "voice"
        })
}

pub(crate) fn header(ui: &mut Ui, app: &mut App) {
    let title = current_title(app).unwrap_or_else(|| match app.chat_kind {
        ChatKind::Channel => "Сообщения".into(),
        ChatKind::Direct => "Личные сообщения".into(),
    });
    let width = ui.available_width();
    let show_members = app.chat_kind == ChatKind::Channel
        && app.selected_space.is_some()
        && can_show_members(ui.ctx());
    let member_space = if show_members { 43.0 } else { 0.0 };
    let show_call = app.chat_kind == ChatKind::Direct && current_direct(app).is_some();
    let call_space = if show_call { 39.0 } else { 0.0 };
    let group = current_direct(app)
        .filter(|(dialog, _)| app.chat_kind == ChatKind::Direct && dialog.owner_id.is_some())
        .map(|(dialog, _)| dialog.id.clone());
    let group_space = if group.is_some() { 42.0 } else { 0.0 };
    let search_space = if app.selected_channel.is_some() {
        55.0
    } else {
        0.0
    };
    let connection_space = if app.chat_socket_ready() {
        20.0
    } else if width < 385.0 {
        149.0
    } else {
        260.0
    };
    ui.allocate_ui_with_layout(
        vec2(width, 48.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.allocate_ui_with_layout(
                vec2(
                    (width
                        - member_space
                        - call_space
                        - connection_space
                        - search_space
                        - group_space)
                        .max(0.0),
                    48.0,
                ),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if app.selected_channel.is_some() {
                        match app.chat_kind {
                            ChatKind::Channel if is_voice_chat(app) => {
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(18.0, 24.0), Sense::hover());
                                crate::ui_navigation::voice_glyph(ui, rect.center());
                            }
                            ChatKind::Channel => {
                                ui.label(RichText::new("#").size(20.0).color(TERTIARY));
                            }
                            ChatKind::Direct => {
                                if let Some(partner) =
                                    current_direct(app).and_then(|(dialog, viewer)| {
                                        dialog.members.iter().find(|user| user.id != viewer.id)
                                    })
                                {
                                    user_avatar(ui, app, partner, 26.0);
                                } else {
                                    let (rect, _) =
                                        ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                                    person_icon(ui, rect, TERTIARY);
                                }
                            }
                        }
                    }
                    ui.add(
                        Label::new(RichText::new(&title).font(semibold(15.0)).color(TITLE))
                            .truncate(),
                    )
                    .on_hover_text(&title);
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(group) = &group
                    && ui
                        .small_button("⋯")
                        .on_hover_text("Управление группой")
                        .clicked()
                {
                    app.manage_group_dm(group.clone());
                }
                if app.selected_channel.is_some()
                    && ui
                        .small_button("Поиск")
                        .on_hover_text("Поиск по сообщениям (Ctrl+F)")
                        .clicked()
                {
                    app.open_chat_search();
                }
                if show_call
                    && crate::ui_navigation::direct_call_button(ui, app.can_start_dm_call())
                        .clicked()
                {
                    app.start_dm_call();
                }
                if show_members {
                    if members_button(ui, app.preferences.members) {
                        app.preferences.members = !app.preferences.members;
                        app.save_preferences();
                    }
                    let (divider, _) = ui.allocate_exact_size(vec2(1.0, 20.0), Sense::hover());
                    ui.painter().rect_filled(divider, 0, BORDER);
                }
                if app.chat_socket_ready() {
                    let (rect, response) = ui.allocate_exact_size(vec2(14.0, 20.0), Sense::hover());
                    ui.painter().circle_filled(rect.center(), 3.0, ONLINE);
                    response.on_hover_text("На связи");
                    return;
                }
                if ui
                    .small_button("Переподключить")
                    .on_hover_text("Нет соединения")
                    .clicked()
                {
                    app.reconnect();
                }
                if width >= 385.0 {
                    ui.label(RichText::new("Нет соединения").size(12.0).color(SECONDARY));
                }
            });
        },
    );
    if let Some(status) = &app.status {
        ui.add(Label::new(RichText::new(status).size(13.0).color(DANGER)).wrap());
        ui.add_space(8.0);
    }
}

pub(crate) fn members_button(ui: &mut Ui, open: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Checkbox, true, open, "Список участников")
    });
    let hovered = response.hovered() || response.has_focus();
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, 4, Color32::from_white_alpha(15));
    }
    let color = if open {
        TITLE
    } else if hovered {
        SECONDARY
    } else {
        TERTIARY
    };
    let center = rect.center();
    for (x, y, radius, body_width, body_height) in [
        (-8.0, -1.0, 2.0, 4.5, 4.0),
        (8.0, -1.0, 2.0, 4.5, 4.0),
        (0.0, -3.0, 3.0, 12.0, 5.25),
    ] {
        painter.circle_filled(center + vec2(x, y), radius, color);
        let body = Rect::from_min_size(
            center + vec2(x - body_width * 0.5, 6.0 - body_height),
            vec2(body_width, body_height),
        );
        painter.rect_filled(
            body,
            eframe::egui::CornerRadius {
                nw: 4,
                ne: 4,
                sw: 0,
                se: 0,
            },
            color,
        );
    }
    response
        .on_hover_text(if open {
            "Скрыть список участников"
        } else {
            "Показать список участников"
        })
        .clicked()
}

pub(crate) fn composer(ui: &mut Ui, app: &mut App) {
    let focus_reply = crate::message_actions::reply_composer(ui, app);
    let Some(channel) = app.selected_channel.clone() else {
        return;
    };
    let edit_id = ui.make_persistent_id(("backspace-composer-edit", app.chat_kind, &channel));
    if focus_reply {
        ui.memory_mut(|memory| memory.request_focus(edit_id));
    }
    let completed_mention = crate::chat_mentions::complete(ui, app, edit_id);
    let hint = match (app.chat_kind, current_title(app)) {
        (ChatKind::Channel, Some(name)) if is_voice_chat(app) => format!("Написать в {name}"),
        (ChatKind::Channel, Some(name)) => format!("Написать в #{name}"),
        (ChatKind::Direct, Some(name)) => format!("Написать @{name}"),
        _ => "Сообщение".into(),
    };
    crate::attachments::stage(ui, app);
    app.show_typing(ui);
    let show_send = app.sending || !app.draft.trim().is_empty() || app.has_staged_attachments();
    let can_send = !app.sending && app.can_send_attachments();
    let submit_by_key =
        !completed_mention && ui.memory(|memory| memory.has_focus(edit_id)) && plain_enter(ui);
    let mut submit_by_click = false;
    let mut add_attachment = false;
    let mut paste_attachment = false;
    let mut open_gif = false;
    let mut open_media = false;
    let mut typed = false;
    Frame::NONE
        .outer_margin(Margin {
            left: 12,
            right: 12,
            top: 4,
            bottom: 10,
        })
        .inner_margin(Margin {
            left: 10,
            right: 4,
            top: 2,
            bottom: 2,
        })
        .fill(Color32::from_rgb(20, 20, 26))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(36, 36, 42)))
        .corner_radius(14)
        .shadow(Shadow {
            offset: [0, 2],
            blur: 8,
            spread: 0,
            color: Color32::from_black_alpha(51),
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let send_width = if show_send { 38.0 } else { 0.0 };
                let input_width = (ui.available_width() - send_width - 105.0).max(24.0);
                let attachments = ui
                    .add_enabled(
                        app.can_attach_files(),
                        Button::new(RichText::new("+").size(21.0).color(TERTIARY))
                            .frame(false)
                            .min_size(vec2(28.0, 30.0)),
                    )
                    .on_hover_text("Прикрепить файлы · ПКМ — вставить из буфера");
                add_attachment = attachments.clicked();
                attachments.context_menu(|ui| {
                    if ui.button("Вставить файл или изображение").clicked()
                    {
                        paste_attachment = true;
                        ui.close();
                    }
                });
                let input_limit = (ui.ctx().content_rect().height() * 0.5).max(34.0);
                ui.scope(|ui| {
                    ui.set_width(input_width);
                    ui.visuals_mut().weak_text_color = Some(TERTIARY);
                    ScrollArea::vertical()
                        .id_salt(("composer-scroll", edit_id))
                        .min_scrolled_height(0.0)
                        .auto_shrink([false, true])
                        .max_height(input_limit)
                        .show(ui, |ui| {
                            typed = crate::chat_mentions::edit(ui, app, edit_id, |edit| {
                                edit.font(TextStyle::Body)
                                    .text_color(MESSAGE)
                                    .hint_text(RichText::new(hint).color(TERTIARY))
                                    .desired_rows(1)
                                    .desired_width(input_width)
                                    .frame(false)
                                    .margin(Margin::symmetric(4, 6))
                                    .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                            });
                        });
                });
                open_media = ui
                    .add_enabled(
                        !app.sending,
                        Button::new(RichText::new("☺").size(17.0).color(TERTIARY))
                            .frame(false)
                            .min_size(vec2(28.0, 30.0)),
                    )
                    .on_hover_text("Эмодзи и стикеры")
                    .clicked();
                open_gif = ui
                    .add_enabled(
                        !app.sending,
                        Button::new(RichText::new("GIF").size(11.0).color(TERTIARY))
                            .frame(false)
                            .min_size(vec2(36.0, 30.0)),
                    )
                    .on_hover_text("Найти и отправить GIF")
                    .clicked();
                if show_send {
                    submit_by_click = send_button(ui, can_send);
                }
            });
        });
    if typed && !submit_by_click && !submit_by_key {
        app.announce_typing();
    }
    if paste_attachment {
        app.paste_attachment();
    } else if add_attachment {
        app.request_attachment_picker();
    } else if open_media {
        app.open_chat_media(edit_id);
    } else if open_gif {
        app.open_gif_picker(crate::gifs::Destination::Chat {
            kind: app.chat_kind,
            channel,
        });
    } else if show_send && can_send && (submit_by_click || submit_by_key) {
        app.send_message();
        ui.memory_mut(|memory| memory.request_focus(edit_id));
    }
    if show_send != (app.sending || !app.draft.trim().is_empty() || app.has_staged_attachments()) {
        ui.ctx().request_repaint();
    }
}

fn send_button(ui: &mut Ui, enabled: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        vec2(32.0, 30.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response
        .widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, "Отправить сообщение"));
    let fill = if !enabled {
        Color32::from_rgb(72, 64, 137)
    } else if response.hovered() {
        PRIMARY_HOVER
    } else {
        PRIMARY
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 6, fill);
    if response.has_focus() {
        painter.rect_stroke(
            rect,
            6,
            Stroke::new(1.0_f32, TITLE),
            eframe::egui::StrokeKind::Inside,
        );
    }
    let center = rect.center();
    let tip = center + vec2(6.0, 0.0);
    let notch = center + vec2(3.0, 0.0);
    for side in [-1.0, 1.0] {
        painter.add(Shape::convex_polygon(
            vec![
                center + vec2(-7.0, side * 5.7),
                tip,
                notch,
                center + vec2(-7.0, side * 1.3),
            ],
            Color32::WHITE,
            Stroke::NONE,
        ));
    }
    response
        .on_hover_text(if enabled {
            "Отправить"
        } else {
            "Отправка…"
        })
        .clicked()
}

pub(crate) fn history(ui: &mut Ui, app: &mut App) {
    let Some(channel) = &app.selected_channel else {
        match app.chat_kind {
            ChatKind::Channel => empty_state(ui, "Выберите канал", app.loading_channels),
            ChatKind::Direct => empty_state(ui, "Выберите диалог", app.direct.loading),
        }
        return;
    };
    if app.loading_messages && app.messages.is_empty() {
        empty_state(ui, "Загрузка сообщений", true);
        return;
    }

    let mut load_older = false;
    let mut row_action = None;
    let mut latest_visible = false;
    ScrollArea::vertical()
        .id_salt(("backspace-history", app.chat_kind, channel))
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if app.has_older {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    load_older = ui
                        .add_enabled(
                            !app.loading_messages,
                            Button::new(if app.loading_messages {
                                "Загрузка предыдущих сообщений…"
                            } else {
                                "Загрузить предыдущие"
                            }),
                        )
                        .clicked();
                });
            } else {
                welcome(ui, app);
            }
            if !app.messages.is_empty() {
                ui.add_space(16.0);
            }

            let today = Local::now().date_naive();
            let mut previous: Option<(&ChatMessage, Option<NaiveDate>)> = None;
            for message in &app.messages {
                let time = Local.timestamp_millis_opt(message.created_at).single();
                let date = time.as_ref().map(DateTime::date_naive);
                let new_day = previous.is_none_or(|(_, prior_day)| prior_day != date);
                if new_day && let Some(date) = date {
                    date_divider(ui, date);
                }
                let group_start = new_day
                    || previous.is_none_or(|(earlier, _)| {
                        earlier.user_id != message.user_id
                            || message.created_at.saturating_sub(earlier.created_at) >= GROUP_GAP_MS
                    });
                if group_start {
                    ui.add_space(if app.preferences.compact { 9.0 } else { 14.0 });
                }
                if let Some(action) =
                    message_row(ui, app, message, time.as_ref(), today, group_start)
                {
                    row_action = Some(action);
                }
                previous = Some((message, date));
            }
            let end = ui.cursor().top();
            latest_visible =
                !app.messages.is_empty() && ui.clip_rect().y_range().contains(end - 1.0);
            ui.add_space(8.0);
        });
    if let Some(action) = row_action {
        app.apply_row_action(action);
    }
    if load_older {
        app.load_older();
    }
    if latest_visible
        && ui.input(|input| input.focused)
        && ui.ctx().memory(|memory| memory.top_modal_layer().is_none())
    {
        app.acknowledge_visible_chat();
    }
}

fn message_row(
    ui: &mut Ui,
    app: &App,
    message: &ChatMessage,
    time: Option<&DateTime<Local>>,
    today: NaiveDate,
    group_start: bool,
) -> Option<crate::message_actions::RowAction> {
    let own_account = app
        .session
        .as_ref()
        .map(|session| &session.user)
        .filter(|user| user.id == message.user_id);
    let author = message.user.as_ref().or(own_account);
    let author_name = author.map_or("Участник", display_name);
    let message_body = crate::message_text(&message.content);
    let compact = app.preferences.compact || ui.ctx().content_rect().width() < 820.0;
    let inset = if compact { 12 } else { ROW_INSET };
    let avatar_size = if compact { 32.0 } else { 40.0 };
    let mut row = Frame::NONE
        .inner_margin(Margin::symmetric(inset, if compact { 2 } else { 3 }))
        .begin(ui);
    let mut react = None;
    let hovered_time = row
        .content_ui
        .horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = if compact { 10.0 } else { 16.0 };
            let time_slot = if group_start {
                if let Some(author) = author {
                    user_avatar(ui, app, author, avatar_size);
                } else {
                    fallback_avatar(ui, author_name, avatar_size);
                }
                None
            } else {
                Some(
                    ui.allocate_exact_size(vec2(avatar_size, 21.0), Sense::hover())
                        .0,
                )
            };
            ui.vertical(|ui| {
                ui.take_available_width();
                ui.spacing_mut().item_spacing.y = 1.0;
                if group_start {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(RichText::new(author_name).font(semibold(15.0)).color(TITLE));
                        if let Some(time) = time {
                            ui.label(
                                RichText::new(message_timestamp(time, today))
                                    .size(11.0)
                                    .color(TERTIARY),
                            );
                        }
                    });
                }
                crate::message_actions::reply_quote(ui, app, message);
                let image_embed = message
                    .embeds
                    .iter()
                    .any(|embed| embed.replaces_plain_url(&message.content));
                let gif_only =
                    !image_embed && crate::ui_gifs::chat_image(ui, app, &message.content);
                if !image_embed
                    && !gif_only
                    && !crate::chat_media::show_message_sticker(ui, app, &message.content)
                    && (!message.content.is_empty() || message.attachments.is_empty())
                {
                    crate::chat_text::show(ui, app, message_body.as_ref(), MESSAGE);
                }
                for attachment in &message.attachments {
                    crate::attachments::show(ui, app, attachment);
                }
                if !gif_only {
                    for embed in &message.embeds {
                        embed.show(ui, app);
                    }
                }
                crate::message_actions::edited_indicator(ui, message);
                react = crate::message_actions::reactions(ui, app, message);
            });
            time_slot
        })
        .inner;
    let hover_rect = row
        .content_ui
        .min_rect()
        .expand2(vec2(f32::from(inset), 3.0));
    if ui.rect_contains_pointer(hover_rect) {
        row.frame.fill = Color32::from_rgb(25, 25, 32);
        if let (Some(rect), Some(time)) = (hovered_time, time) {
            ui.painter().text(
                rect.right_center(),
                Align2::RIGHT_CENTER,
                time.format("%H:%M").to_string(),
                FontId::proportional(11.0),
                TERTIARY,
            );
        }
    }
    row.end(ui);
    crate::message_actions::row_menu(ui, app, message, hover_rect).or(react)
}

fn welcome(ui: &mut Ui, app: &App) {
    Frame::NONE
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: 32,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.take_available_width();
            match app.chat_kind {
                ChatKind::Channel => {
                    let (rect, _) = ui.allocate_exact_size(vec2(68.0, 68.0), Sense::hover());
                    ui.painter().circle_filled(rect.center(), 34.0, ELEVATED);
                    if is_voice_chat(app) {
                        crate::ui_navigation::voice_glyph(ui, rect.center());
                    } else {
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            "#",
                            FontId::proportional(42.0),
                            TITLE,
                        );
                    }
                    ui.add_space(16.0);
                    ui.label(
                        RichText::new("Добро пожаловать в канал!")
                            .size(32.0)
                            .strong()
                            .color(TITLE),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Это начало беседы.")
                            .size(16.0)
                            .color(SECONDARY),
                    );
                }
                ChatKind::Direct => {
                    let Some((dialog, viewer)) = current_direct(app) else {
                        return;
                    };
                    let title = dialog.title(&viewer.id);
                    let partner = dialog.members.iter().find(|member| member.id != viewer.id);
                    if let Some(partner) = partner {
                        user_avatar(ui, app, partner, 80.0);
                    } else {
                        fallback_avatar(ui, &title, 80.0);
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new(&title).size(32.0).strong().color(TITLE));
                    ui.add_space(4.0);
                    let intro = if dialog.members.len() > 2 {
                        "Это начало вашей групповой беседы.".into()
                    } else {
                        format!("Это начало вашей переписки с @{title}.")
                    };
                    ui.label(RichText::new(intro).size(14.0).color(SECONDARY));
                }
            }
            ui.add_space(24.0);
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().hline(
                line.x_range(),
                line.center().y,
                Stroke::new(1.0_f32, Color32::from_rgb(58, 58, 68)),
            );
        });
}

fn date_divider(ui: &mut Ui, date: NaiveDate) {
    let width = (ui.available_width() - 2.0 * f32::from(ROW_INSET)).max(0.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let painter = ui.painter();
    let label = painter.layout_no_wrap(full_date(date), semibold(11.0), TERTIARY);
    let center = row.center();
    let gap_half = (label.size().x * 0.5 + 14.0).min(width * 0.5);
    for (from, to) in [
        (center.x - width * 0.5, center.x - gap_half),
        (center.x + gap_half, center.x + width * 0.5),
    ] {
        if from < to {
            painter.hline(from..=to, center.y, Stroke::new(1.0_f32, BORDER));
        }
    }
    painter.galley(center - label.size() * 0.5, label, TERTIARY);
}

fn message_timestamp(time: &DateTime<Local>, today: NaiveDate) -> String {
    let clock = time.format("%H:%M");
    let date = time.date_naive();
    if date == today {
        format!("Сегодня, {clock}")
    } else if Some(date) == today.pred_opt() {
        format!("Вчера, {clock}")
    } else {
        time.format("%d.%m.%Y, %H:%M").to_string()
    }
}

fn full_date(date: NaiveDate) -> String {
    const WEEKDAYS: [&str; 7] = [
        "понедельник",
        "вторник",
        "среда",
        "четверг",
        "пятница",
        "суббота",
        "воскресенье",
    ];
    const MONTHS: [&str; 12] = [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ];
    format!(
        "{}, {} {} {} г.",
        WEEKDAYS[date.weekday().num_days_from_monday() as usize],
        date.day(),
        MONTHS[date.month0() as usize],
        date.year(),
    )
}

fn empty_state(ui: &mut Ui, title: &str, loading: bool) {
    ui.add_space((ui.available_height() * 0.35).max(16.0));
    ui.vertical_centered(|ui| {
        if loading {
            ui.spinner();
        }
        ui.label(RichText::new(title).size(14.0).color(SECONDARY));
    });
}

fn display_name(user: &User) -> &str {
    user.display_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&user.username)
}

fn fallback_avatar(ui: &mut Ui, name: &str, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    ui.painter()
        .circle_filled(rect.center(), size * 0.5, ELEVATED);
    let initial = name.chars().next().map_or_else(
        || "·".into(),
        |initial| initial.to_uppercase().collect::<String>(),
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        initial,
        FontId::proportional((size * 0.4).round()),
        Color32::WHITE,
    );
}

fn person_icon(ui: &Ui, rect: Rect, color: Color32) {
    let center = rect.center();
    let stroke = Stroke::new(1.7_f32, color);
    ui.painter()
        .circle_stroke(center + vec2(0.5, -4.0), 4.7, stroke);
    let point = |x, y| Pos2::new(center.x + x, center.y + y);
    ui.painter().add(CubicBezierShape::from_points_stroke(
        [
            point(-8.0, 9.0),
            point(-7.0, 0.0),
            point(7.0, 0.0),
            point(8.0, 9.0),
        ],
        false,
        Color32::TRANSPARENT,
        stroke,
    ));
}

fn plain_enter(ui: &Ui) -> bool {
    ui.input(|input| {
        !input
            .events
            .iter()
            .any(|event| matches!(event, Event::Ime(_)))
            && input.events.iter().any(|event| {
                matches!(
                    event,
                    Event::Key { key: Key::Enter, pressed: true, repeat: false, modifiers, .. }
                        if modifiers.is_none()
                )
            })
    })
}
