use crate::i18n::t;
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};
use eframe::egui::{
    Align, Align2, Button, Color32, Event, FontId, Frame, Key, KeyboardShortcut, Label, Layout,
    Margin, Modifiers, Rect, RichText, ScrollArea, Sense, Shadow, Stroke, TextStyle, Ui,
    WidgetInfo, WidgetType, epaint::Shape, vec2,
};

use crate::{
    App, ChatKind,
    api::{ChatMessage, User},
    direct::DirectChannel,
    ui::{BORDER, can_show_members, semibold, user_avatar},
    ui_style::{self, Icon},
};

const TITLE: Color32 = Color32::from_rgb(239, 239, 239);
const MESSAGE: Color32 = Color32::from_rgb(216, 216, 222);
const SECONDARY: Color32 = Color32::from_rgb(160, 160, 170);
const TERTIARY: Color32 = Color32::from_rgb(92, 92, 104);
const ELEVATED: Color32 = Color32::from_rgb(37, 37, 48);
const PRIMARY: Color32 = Color32::from_rgb(124, 108, 246);
const PRIMARY_HOVER: Color32 = Color32::from_rgb(107, 92, 224);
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
        ChatKind::Channel => t("dm.list.title").into(),
        ChatKind::Direct => t("chat.list.welcome.dm.fallbackName").into(),
    });
    let width = ui.available_width();
    let show_members = can_show_members(ui.ctx(), app)
        && (app.chat_kind == ChatKind::Direct || app.selected_space.is_some());
    let channel = app.selected_channel.clone();
    let direct = app.chat_kind == ChatKind::Direct;
    let group = direct && current_direct(app).is_some_and(|(dialog, _)| dialog.owner_id.is_some());
    let show_call = direct && current_direct(app).is_some();
    let topic = channel
        .as_ref()
        .filter(|_| !direct)
        .and_then(|id| {
            app.channels
                .iter()
                .find(|c| &c.id == id && c.kind == "text")
        })
        .and_then(|c| c.topic.as_deref())
        .filter(|t| !t.is_empty())
        .map(str::to_owned);
    let topic_id = eframe::egui::Id::new(("channel-topic", app.session_id, &channel));
    let (header, _) = ui.allocate_exact_size(vec2(width, 48.0), Sense::hover());
    let mut actions = ui.new_child(
        eframe::egui::UiBuilder::new()
            .max_rect(header)
            .layout(Layout::right_to_left(Align::Center)),
    );
    actions.spacing_mut().item_spacing.x = 4.0;
    if show_members {
        if members_button(&mut actions, app.preferences.members) {
            app.preferences.members = !app.preferences.members;
            app.save_preferences();
        }
        let (divider, _) = actions.allocate_exact_size(vec2(9.0, 20.0), Sense::hover());
        actions.painter().vline(
            divider.center().x,
            divider.y_range(),
            Stroke::new(1.0_f32, ui_style::BORDER),
        );
    }
    if let Some(id) = &channel {
        if width > 300.0 {
            crate::attachments::indicator(&mut actions, app);
        }
        let find = ui_style::icon_button(
            &mut actions,
            Icon::Search,
            t("native.search"),
            [32.0, 32.0],
            true,
        );
        crate::chat_search::anchor(ui.ctx(), find.rect);
        if find.clicked() {
            app.open_chat_search();
        }
        if !direct {
            let muted = app
                .notifications
                .muted(app.selected_space.as_deref(), id, ui.ctx());
            let response = ui_style::icon_button(
                &mut actions,
                if muted { Icon::MutedBell } else { Icon::Bell },
                t("spaces.main.notificationSettings"),
                [32.0, 32.0],
                true,
            );
            let mut change = None;
            eframe::egui::Popup::menu(&response)
                .width(240.0)
                .show(|ui| {
                    change = crate::notifications::menu(
                        ui,
                        app,
                        crate::notifications::Target::Channel(id.clone()),
                    );
                });
            if let Some(change) = change {
                app.change_notification(change);
            }
        } else {
            if group
                && ui_style::icon_button(
                    &mut actions,
                    Icon::More,
                    t("native.manageGroup"),
                    [32.0, 32.0],
                    true,
                )
                .clicked()
            {
                app.manage_group_dm(id.clone());
            }
            if show_call
                && width > 245.0
                && crate::ui_navigation::direct_video_button(&mut actions, app.can_start_dm_call())
                    .clicked()
            {
                app.start_video_call();
            }
            if show_call
                && crate::ui_navigation::direct_call_button(&mut actions, app.can_start_dm_call())
                    .clicked()
            {
                app.start_dm_call();
            }
        }
    }
    if !app.chat_socket_ready() {
        let response = actions.small_button(if actions.available_width() > 200.0 {
            t("common.actions.retry")
        } else {
            "↻"
        });
        if response.on_hover_text(t("native.disconnected")).clicked() {
            app.reconnect();
        }
    }
    let mut left = header;
    left.max.x = (actions.available_rect_before_wrap().right() - 6.0).max(left.min.x);
    let mut heading = ui.new_child(
        eframe::egui::UiBuilder::new()
            .max_rect(left)
            .layout(Layout::left_to_right(Align::Center)),
    );
    heading.set_clip_rect(ui.clip_rect().intersect(left));
    heading.spacing_mut().item_spacing.x = 10.0;
    if channel.is_some() {
        if direct {
            if let Some((dialog, viewer)) = current_direct(app) {
                if group {
                    let (rect, _) = heading.allocate_exact_size(vec2(32., 32.), Sense::hover());
                    crate::ui_navigation::group_avatar(
                        &mut heading,
                        app,
                        dialog,
                        rect,
                        crate::ui::CHAT,
                    );
                } else if let Some(user) = dialog.members.iter().find(|u| u.id != viewer.id) {
                    user_avatar(&mut heading, app, user, 26.);
                }
            }
        } else if is_voice_chat(app) {
            let (r, _) = heading.allocate_exact_size(vec2(18.0, 24.0), Sense::hover());
            crate::ui_navigation::voice_glyph(&heading, r.center());
        } else {
            let (r, _) = heading.allocate_exact_size(vec2(13., 24.), Sense::hover());
            ui_style::hash_glyph(&heading, r.center(), 14., TERTIARY);
        }
    }
    let label = heading
        .add(
            Label::new(RichText::new(&title).font(semibold(15.0)).color(TITLE))
                .truncate()
                .sense(if group {
                    Sense::click()
                } else {
                    Sense::hover()
                }),
        )
        .on_hover_text(&title);
    if group
        && label.clicked()
        && let Some(id) = channel
    {
        app.manage_group_dm(id);
    }
    if let Some(topic) = topic {
        if heading.available_width() > 62.0 {
            heading.add_space(7.0);
            let (r, _) = heading.allocate_exact_size(vec2(1.0, 20.0), Sense::hover());
            heading.painter().rect_filled(r, 0, ui_style::BORDER);
            heading.add_space(7.0);
            if heading
                .add(
                    Label::new(
                        RichText::new(topic.replace(['\r', '\n'], " "))
                            .size(13.0)
                            .color(TERTIARY),
                    )
                    .truncate()
                    .sense(Sense::click()),
                )
                .on_hover_text(&topic)
                .clicked()
            {
                ui.data_mut(|d| d.insert_temp(topic_id, true));
            }
        }
        if ui.data(|d| d.get_temp::<bool>(topic_id).unwrap_or_default()) {
            let dialog = eframe::egui::Modal::new(topic_id)
                .frame(ui_style::modal_frame(ui.ctx()))
                .show(ui.ctx(), |ui| {
                    ui.set_width((ui.ctx().content_rect().width() - 60.0).min(476.0));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{} #{title}", t("native.channelTopic")))
                                .font(semibold(17.0)),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui_style::icon_button(
                                ui,
                                Icon::Close,
                                t("common.actions.close"),
                                [28.0, 28.0],
                                true,
                            )
                            .clicked()
                            {
                                ui.close();
                            }
                        });
                    });
                    ScrollArea::vertical()
                        .max_height(ui.ctx().content_rect().height() * 0.55)
                        .show(ui, |ui| {
                            ui.add(Label::new(&topic).wrap().selectable(true));
                        });
                });
            if dialog.should_close() {
                ui.data_mut(|d| d.remove::<bool>(topic_id));
            }
        }
    }
    if let Some(status) = &app.status {
        ui.add(Label::new(RichText::new(status).size(13.0).color(DANGER)).wrap());
        ui.add_space(8.0);
    }
}

pub(crate) fn members_button(ui: &mut Ui, open: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Checkbox,
            true,
            open,
            t("common.chrome.toggleMemberList"),
        )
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
        .on_hover_text(t("common.chrome.toggleMemberList"))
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
        (ChatKind::Channel, Some(name)) if is_voice_chat(app) => {
            crate::i18n::t("native.compose").replace("{{name}}", &name)
        }
        (ChatKind::Channel, Some(name)) => {
            crate::i18n::t("chat.composer.placeholder.channel").replace("{{name}}", &name)
        }
        (ChatKind::Direct, Some(name))
            if current_direct(app).is_some_and(|(dm, _)| dm.owner_id.is_some()) =>
        {
            crate::i18n::t("native.compose").replace("{{name}}", &name)
        }
        (ChatKind::Direct, Some(name)) => {
            crate::i18n::t("chat.composer.placeholder.dm").replace("{{name}}", &name)
        }
        _ => t("native.message").into(),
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
            top: 2,
            bottom: 12,
        })
        .inner_margin(Margin {
            left: 10,
            right: 4,
            top: 5,
            bottom: 5,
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
                let gif = app.gif_picker.enabled;
                let input_width =
                    (ui.available_width() - send_width - if gif { 108.0 } else { 72.0 }).max(20.0);
                let attachments = ui_style::icon_button(
                    ui,
                    Icon::Add,
                    t("native.attachment"),
                    [32.0, 32.0],
                    app.can_attach_files(),
                );
                add_attachment = attachments.clicked();
                attachments.context_menu(|ui| {
                    if ui.button(t("native.paste")).clicked() {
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
                if gif {
                    open_gif = ui
                        .add_enabled(
                            !app.sending,
                            Button::new(RichText::new("GIF").font(semibold(10.0)).color(TERTIARY))
                                .frame(false)
                                .min_size(vec2(32.0, 32.0)),
                        )
                        .on_hover_text(t("chat.composer.gifPicker"))
                        .clicked();
                }
                let media = ui_style::icon_button(
                    ui,
                    Icon::Smile,
                    t("native.emotes"),
                    [32.0, 32.0],
                    !app.sending,
                );
                open_media = media.clicked();
                if !gif {
                    media.context_menu(|ui| {
                        if ui.button(t("native.gifLink")).clicked() {
                            open_gif = true;
                            ui.close();
                        }
                    });
                }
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
    response.widget_info(|| {
        WidgetInfo::labeled(WidgetType::Button, enabled, t("chat.composer.sendMessage"))
    });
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
            t("chat.composer.send")
        } else {
            t("chat.invite.sendingRequest")
        })
        .clicked()
}

pub(crate) fn history(ui: &mut Ui, app: &mut App) {
    let Some(channel) = &app.selected_channel else {
        match app.chat_kind {
            ChatKind::Channel => {
                empty_state(ui, t("spaces.main.selectChannel"), app.loading_channels)
            }
            ChatKind::Direct => empty_state(ui, t("native.dm"), app.direct.loading),
        }
        return;
    };
    if app.loading_messages && app.messages.is_empty() {
        empty_state(ui, t("chat.list.loading"), true);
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
                                t("chat.list.loadingOlder")
                            } else {
                                t("native.older")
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
                    || message.reply_to_id.is_some()
                    || previous.is_none_or(|(earlier, _)| {
                        earlier.user_id != message.user_id
                            || message.created_at.saturating_sub(earlier.created_at) >= GROUP_GAP_MS
                    });
                if group_start {
                    ui.add_space(if app.preferences.compact { 9.0 } else { 19.0 });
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
        .chat_session()
        .map(|session| &session.user)
        .filter(|user| user.id == message.user_id);
    let author = message
        .user
        .as_ref()
        .or(own_account)
        .map(|user| app.current_profile(user));
    let member = app
        .space_details
        .as_ref()
        .filter(|_| app.chat_kind == ChatKind::Channel)
        .and_then(|space| {
            space
                .members
                .iter()
                .find(|m| m.user_id == message.user_id)
                .map(|m| (m, m.user_id == space.owner_id))
        });
    let author_name = member.map_or_else(
        || author.map_or(t("native.member"), display_name),
        |(m, _)| m.name(),
    );
    let author_color = member.map_or(TITLE, |(m, owner)| m.chat_color(owner));
    let message_body = crate::message_text(&message.content);
    let compact = app.preferences.compact || ui.ctx().content_rect().width() < 820.0;
    let inset = if compact { 12 } else { ROW_INSET };
    let avatar_size = if compact { 32.0 } else { 40.0 };
    let mut margin = Margin::symmetric(inset, if compact { 2 } else { 3 });
    if ui.available_width() <= 479.0 {
        margin.right = 48;
    }
    let mut row = Frame::NONE.inner_margin(margin).begin(ui);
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
                        ui.label(
                            RichText::new(author_name)
                                .font(semibold(15.0))
                                .color(author_color),
                        );
                        if let Some(time) = time {
                            ui.label(
                                RichText::new(message_timestamp(time, today))
                                    .size(11.0)
                                    .color(TERTIARY),
                            );
                        }
                    });
                }
                let jump = crate::message_actions::reply_quote(ui, app, message);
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
                react = crate::message_actions::reactions(ui, app, message).or(jump);
            });
            time_slot
        })
        .inner;
    let hover_rect = row.content_ui.min_rect() + margin;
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
                        ui_style::hash_glyph(ui, rect.center(), 32., Color32::WHITE);
                    }
                    ui.add_space(16.0);
                    ui.label(
                        RichText::new(t("chat.list.welcome.channel.title"))
                            .font(semibold(32.0))
                            .color(TITLE),
                    );
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(t("chat.list.welcome.channel.description"))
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
                    if dialog.owner_id.is_some() && partner.is_some() {
                        let (r, _) = ui.allocate_exact_size(vec2(80., 80.), Sense::hover());
                        crate::ui_navigation::group_avatar(ui, app, dialog, r, crate::ui::CHAT);
                    } else if let Some(partner) = partner {
                        user_avatar(ui, app, partner, 80.0);
                    } else {
                        fallback_avatar(ui, &title, 80.0);
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new(&title).font(semibold(32.0)).color(TITLE));
                    ui.add_space(4.0);
                    let intro = if dialog.members.len() > 2 {
                        t("chat.list.welcome.group.intro").into()
                    } else {
                        crate::i18n::t("chat.list.welcome.dm.intro")
                            .replace("<strong>", "")
                            .replace("</strong>", "")
                            .replace("{{name}}", &title)
                    };
                    ui.label(RichText::new(intro).size(14.0).color(SECONDARY));
                }
            }
            ui.add_space(25.0);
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
        format!("{}, {clock}", crate::i18n::t("native.today"))
    } else if Some(date) == today.pred_opt() {
        format!("{}, {clock}", crate::i18n::t("native.yesterday"))
    } else {
        if !crate::i18n::is_russian() {
            return time.format("%Y-%m-%d, %H:%M").to_string();
        }
        let month = [
            "янв.",
            "февр.",
            "мар.",
            "апр.",
            "мая",
            "июн.",
            "июл.",
            "авг.",
            "сент.",
            "окт.",
            "нояб.",
            "дек.",
        ][date.month0() as usize];
        format!("{} {month} {} г., {clock}", date.day(), date.year())
    }
}

fn full_date(date: NaiveDate) -> String {
    if !crate::i18n::is_russian() {
        return date.format("%Y-%m-%d").to_string();
    }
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
