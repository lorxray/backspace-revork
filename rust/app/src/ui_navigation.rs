use std::time::Duration;

use chrono::{Datelike, Local, TimeZone};
use eframe::egui::{
    self, Align, Align2, Atom, Button, Color32, FontId, Frame, Layout, Margin, Rect, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, WidgetInfo, WidgetType, pos2,
    vec2,
};
use livekit::prelude::TrackSource;

use crate::{
    App, ChatKind, SharePhase,
    api::{Channel, Space, User},
    dm_call,
    i18n::t,
    navigation::Home,
    ui::{
        ACCENT, BORDER, DANGER, ELEVATED, ONLINE, SECONDARY, SIDEBAR, TEXT, display_name,
        plain_enter, semibold, user_avatar,
    },
    ui_assets,
    ui_audio_devices::Scope,
    ui_gifs::ChannelVibeAction,
    ui_style::{self, Icon},
};

pub(crate) const DEFAULT_WIDTH: f32 = 312.0;

pub(crate) fn render(ui: &mut Ui, app: &mut App) {
    let area = ui.max_rect();
    let rail_width = if area.width() < 248.0 { 52.0 } else { 72.0 };
    let split = area.left() + rail_width;
    let rail_rect = Rect::from_min_max(area.left_top(), pos2(split, area.bottom()));
    ui.painter()
        .rect_filled(rail_rect, 0, Color32::from_rgb(23, 23, 31));
    ui.painter()
        .vline(split - 0.5, area.y_range(), Stroke::new(1.0_f32, BORDER));
    let channels = Rect::from_min_max(pos2(split, area.top()), area.right_bottom());
    ui.painter().rect_filled(channels, 0, SIDEBAR);
    ui.painter().vline(
        area.right() - 0.5,
        area.y_range(),
        Stroke::new(1.0_f32, BORDER),
    );

    egui::TopBottomPanel::bottom("backspace-account-controls")
        .show_separator_line(false)
        .frame(Frame::NONE.inner_margin(Margin {
            left: 10,
            right: 6,
            top: 8,
            bottom: 10,
        }))
        .show_inside(ui, |ui| {
            Frame::NONE
                .fill(Color32::from_rgb(24, 24, 31))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(48, 48, 57)))
                .corner_radius(14)
                .inner_margin(Margin {
                    left: 12,
                    right: 8,
                    top: 9,
                    bottom: 9,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if app.voice_channel.is_some()
                        || app.voice_connecting
                        || app.voice_status.is_some()
                        || matches!(
                            app.dm_call,
                            dm_call::State::Outgoing { .. } | dm_call::State::Connecting { .. }
                        )
                    {
                        voice_panel(ui, app);
                        ui.separator();
                    }
                    account(ui, app);
                });
        });

    let content = ui.available_size();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.allocate_ui_with_layout(
            vec2(rail_width, content.y),
            Layout::top_down(Align::Center),
            |ui| {
                rail(ui, app, rail_width);
            },
        );
        ui.allocate_ui_with_layout(
            vec2((content.x - rail_width - 1.0).max(0.0), content.y),
            Layout::top_down(Align::Min),
            |ui| channel_list(ui, app),
        );
    });
}

fn rail(ui: &mut Ui, app: &mut App, width: f32) {
    ScrollArea::vertical()
        .id_salt("backspace-spaces")
        .auto_shrink([false; 2])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            ui.set_min_width(width);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add_space(12.0);
            let direct = app.chat_kind == ChatKind::Direct && app.home != Home::Explore;
            let mut badges = std::collections::HashMap::<&str, u32>::new();
            for (id, count) in &app.unread_counts {
                let key = app.voice_roster.space_for_channel(id).unwrap_or_default();
                let badge = badges.entry(key).or_default();
                *badge = badge.saturating_add(*count);
            }
            let direct_count = badges.get("").copied().unwrap_or_default();
            let counts = app
                .spaces
                .iter()
                .map(|space| badges.get(space.id.as_str()).copied().unwrap_or_default())
                .collect::<Vec<_>>();
            if rail_item(
                ui,
                t("spaces.sidebar.directMessages"),
                direct,
                direct_count,
                false,
                |painter, rect, corner, hovered| {
                    let fill = if direct || hovered {
                        ACCENT
                    } else {
                        Color32::from_rgb(58, 58, 68)
                    };
                    painter.painter().rect_filled(rect, corner, fill);
                    let texture = ui_assets::home_mark(painter.ctx());
                    let mark = Rect::from_center_size(rect.center(), vec2(20.0, 27.0));
                    egui::Image::new(&texture).paint_at(painter, mark);
                },
            )
            .clicked()
            {
                app.show_friends();
            }

            if !app.spaces.is_empty() {
                let (separator, _) = ui.allocate_exact_size(vec2(width, 2.0), Sense::hover());
                ui.painter().rect_filled(
                    Rect::from_center_size(separator.center(), vec2(32.0, 2.0)),
                    1,
                    BORDER,
                );
            }
            crate::space_layout::render(ui, app, &counts);
            let (separator, _) = ui.allocate_exact_size(vec2(width, 2.0), Sense::hover());
            ui.painter().rect_filled(
                Rect::from_center_size(separator.center(), vec2(32.0, 2.0)),
                1,
                Color32::from_white_alpha(15),
            );
            for (label, icon) in [
                (t("spaces.create.title"), Icon::Add),
                (t("spaces.sidebar.joinSpace"), Icon::Join),
                (t("spaces.sidebar.exploreSpaces"), Icon::Compass),
            ] {
                let (r, response) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
                response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
                let lit = response.hovered()
                    || response.has_focus()
                    || (app.home == Home::Explore && matches!(icon, Icon::Compass));
                ui.painter().rect_filled(
                    r,
                    if lit { 13 } else { 20 },
                    if lit {
                        Color32::from_rgba_unmultiplied(134, 239, 172, 31)
                    } else {
                        Color32::from_white_alpha(10)
                    },
                );
                ui_style::paint_icon(ui, r.center(), icon, ONLINE);
                if response.on_hover_text(label).clicked() {
                    match icon {
                        Icon::Add => crate::space_actions::new_space(app),
                        Icon::Join => crate::space_actions::open_invite(app, String::new()),
                        _ => app.show_explore(),
                    }
                }
            }
        });
}

pub(super) fn rail_item(
    ui: &mut Ui,
    label: &str,
    active: bool,
    unread: u32,
    muted: bool,
    icon: impl FnOnce(&Ui, Rect, u8, bool),
) -> egui::Response {
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, active, label));
    if ui.is_rect_visible(row) {
        let hovered = response.hovered() || response.has_focus();
        if active || hovered || unread > 0 {
            let pill = Rect::from_center_size(
                pos2(row.left() + 1.0, row.center().y),
                vec2(
                    6.0,
                    if active {
                        32.0
                    } else if hovered {
                        16.0
                    } else {
                        8.0
                    },
                ),
            );
            ui.painter().rect_filled(pill, 3, TEXT);
        }
        let tile = Rect::from_center_size(row.center(), vec2(40.0, 40.0));
        icon(ui, tile, if active || hovered { 13 } else { 20 }, hovered);
        if unread > 0 {
            let label = if unread > 99 {
                "99+".into()
            } else {
                unread.to_string()
            };
            let badge = Rect::from_center_size(
                tile.right_top() + vec2(if unread > 99 { -6.5 } else { -3. }, 3.),
                vec2(
                    if unread > 99 {
                        25.0
                    } else if unread > 9 {
                        20.0
                    } else {
                        18.0
                    },
                    18.0,
                ),
            );
            ui.painter()
                .rect_filled(badge.expand(2.0), 10, crate::ui::BASE);
            ui.painter().rect_filled(
                badge,
                9,
                if muted {
                    ui_style::ELEVATED
                } else {
                    Color32::from_rgb(253, 164, 175)
                },
            );
            ui.painter().text(
                badge.center(),
                Align2::CENTER_CENTER,
                label,
                semibold(10.0),
                if muted { SECONDARY } else { crate::ui::BASE },
            );
        }
    }
    response.on_hover_text(label)
}

pub(super) fn space_icon(ui: &Ui, app: &App, space: &Space, rect: Rect, corner: u8) {
    if let Some(texture) = space
        .icon
        .as_deref()
        .and_then(|url| app.profile_image_at(&app.session_for_space(&space.id)?.origin, url))
    {
        super::ui::paint_avatar_texture(ui, &texture, rect, corner);
    } else {
        let colors = super::ui::space_gradient(
            crate::federation::wire_id(&space.id),
            space.avatar_color.as_deref(),
        );
        super::ui::gradient_avatar(
            ui,
            rect,
            corner,
            space
                .name
                .chars()
                .take(1)
                .flat_map(char::to_uppercase)
                .collect(),
            colors,
        );
    }
}

fn channel_list(ui: &mut Ui, app: &mut App) {
    if app.chat_kind == ChatKind::Direct {
        direct_header(ui, app);
    } else {
        let width = ui.available_width();
        let (rect, response) = ui.allocate_exact_size(vec2(width, 48.0), Sense::click());
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0_f32, BORDER),
        );
        let title = app
            .spaces
            .iter()
            .find(|space| app.selected_space.as_deref() == Some(&space.id))
            .map_or("Backspace", |space| space.name.as_str());
        let mut text = rect.shrink2(vec2(16.0, 0.0));
        text.max.x -= 28.0;
        ui.painter().with_clip_rect(text).text(
            text.left_center(),
            Align2::LEFT_CENTER,
            title,
            semibold(15.0),
            TEXT,
        );
        crate::space_actions::space_menu(ui, &response, app);
        if let Some(space) = app.selected_space.clone() {
            let mut change = None;
            response
                .on_hover_text(t("native.notifySpace"))
                .context_menu(|ui| {
                    change = crate::notifications::menu(
                        ui,
                        app,
                        crate::notifications::Target::Space(space),
                    );
                });
            if let Some(change) = change {
                app.change_notification(change);
            }
        }
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    ScrollArea::vertical()
        .id_salt("backspace-channels")
        .auto_shrink([false; 2])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(
                    8,
                    if app.chat_kind == ChatKind::Channel {
                        6
                    } else {
                        12
                    },
                ))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if app.chat_kind == ChatKind::Direct {
                        direct_sidebar(ui, app);
                    } else if app.loading_channels {
                        ui.spinner().on_hover_text(t("spaces.channels.loading"));
                    } else if app.selected_space.is_none() {
                        ui.label(RichText::new(t("native.noSpaces")).color(SECONDARY));
                    } else {
                        space_channels(ui, app);
                    }
                });
        });
}

fn space_channels(ui: &mut Ui, app: &mut App) {
    let mut action = None;
    let mut save_categories = false;
    let mut remaining: Vec<_> = app.channels.iter().collect();
    if let Some(details) = &app.space_details {
        let mut categories: Vec<_> = details.categories.iter().collect();
        categories.sort_by_key(|category| category.position);
        for category in categories {
            let channels: Vec<_> = remaining
                .extract_if(.., |channel| {
                    channel.category_id.as_deref() == Some(&category.id)
                })
                .collect();
            let manage_permissions = crate::space_permissions::available(app);
            let manage = crate::space_actions::can_manage_channels(app, None);
            if channels.is_empty() && !manage_permissions && !manage {
                continue;
            }
            let key = format!(
                "{}\n{}\n{}",
                app.session.as_ref().map_or("", |s| s.origin.as_str()),
                details.id,
                category.id
            );
            let mut open = !app.preferences.collapsed_categories.contains(&key);
            let response = category_header(ui, &category.name, open);
            if !open && channels.iter().any(|c| app.unread_count(&c.id) > 0) {
                ui.painter().circle_filled(
                    response.rect.right_center() - vec2(8.0, 0.0),
                    3.0,
                    DANGER,
                );
            }
            if response.clicked() {
                open = !open;
                if open {
                    app.preferences.collapsed_categories.remove(&key);
                } else {
                    app.preferences.collapsed_categories.insert(key);
                }
                save_categories = true;
            }
            if manage_permissions || manage {
                response.context_menu(|ui| {
                    if manage && ui.button(t("spaces.channels.categorySettings")).clicked() {
                        action = Some(ChannelAction::EditCategory(category.id.clone()));
                        ui.close();
                    }
                    if manage_permissions && ui.button(t("native.categoryAccess")).clicked() {
                        action = Some(ChannelAction::Permissions(
                            crate::space_permissions::Entity::category(category),
                        ));
                        ui.close();
                    }
                });
            }
            if open {
                for channel in channels {
                    action = channel_row(ui, app, channel).or(action);
                }
            }
            ui.add_space(18.0);
        }
    }
    for channel in remaining {
        action = channel_row(ui, app, channel).or(action);
    }
    if save_categories {
        app.save_preferences();
    }
    match action {
        Some(ChannelAction::Vibe(channel, action)) => {
            if let Some(space) = app.selected_space.clone() {
                app.open_gif_picker(crate::gifs::Destination::Voice { space, channel });
                if matches!(action, ChannelVibeAction::Remove) {
                    app.use_gif(None);
                }
            }
        }
        Some(ChannelAction::Join(channel)) => app.join_voice(channel),
        Some(ChannelAction::Chat(channel)) => {
            if app.voice_is_space() && app.voice_channel.as_deref() == Some(&channel) {
                app.toggle_voice_chat();
            } else {
                app.select_channel(channel);
            }
        }
        Some(ChannelAction::Notification(change)) => app.change_notification(change),
        Some(ChannelAction::EditCategory(id)) => crate::space_actions::edit_category(app, id),
        Some(ChannelAction::EditChannel(id)) => crate::space_actions::edit_channel(app, id),
        Some(ChannelAction::Permissions(entity)) => app.open_overrides(entity),
        None if app.channels.is_empty() => {
            ui.label(RichText::new(t("native.noChannels")).color(SECONDARY));
        }
        None => {}
    }
}

fn category_header(ui: &mut Ui, label: &str, open: bool) -> egui::Response {
    let (_, response) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::click());
    let rect = response.rect;
    let color = if response.hovered() {
        SECONDARY
    } else {
        Color32::from_rgb(72, 72, 84)
    };
    let center = pos2(rect.left() + 7.0, rect.center().y);
    let (a, b, c) = if open {
        (vec2(-3.0, -1.5), vec2(0.0, 1.5), vec2(3.0, -1.5))
    } else {
        (vec2(-1.5, -3.0), vec2(1.5, 0.0), vec2(-1.5, 3.0))
    };
    ui.painter()
        .line_segment([center + a, center + b], Stroke::new(1.2_f32, color));
    ui.painter()
        .line_segment([center + b, center + c], Stroke::new(1.2_f32, color));
    ui.painter().with_clip_rect(rect).text(
        pos2(rect.left() + 17.0, rect.center().y),
        Align2::LEFT_CENTER,
        label.to_uppercase(),
        semibold(11.0),
        color,
    );
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, open, label));
    response
}

enum ChannelAction {
    EditCategory(String),
    EditChannel(String),
    Join(String),
    Chat(String),
    Vibe(String, ChannelVibeAction),
    Notification(crate::notifications::Change),
    Permissions(crate::space_permissions::Entity),
}

fn channel_row(ui: &mut Ui, app: &App, channel: &Channel) -> Option<ChannelAction> {
    let voice = channel.kind == "voice";
    if !voice && channel.kind != "text" {
        return None;
    }
    let active = if voice {
        app.voice_channel.as_deref() == Some(&channel.id)
    } else {
        !app.viewing_voice && app.selected_channel.as_deref() == Some(&channel.id)
    };
    let enabled = !voice || (app.socket_ready_for(&channel.id) && !app.voice_connecting);
    let (row, _) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            if app.preferences.compact { 28.0 } else { 32.0 },
        ),
        Sense::hover(),
    );
    let pointer_inside = ui.rect_contains_pointer(row);
    let chat_button =
        voice && (active || pointer_inside || app.selected_channel.as_deref() == Some(&channel.id));
    let chat_rect = Rect::from_center_size(
        row.right_center() - vec2(19.0, 0.0),
        vec2(32.0, row.height()),
    );
    let join_rect = if chat_button {
        Rect::from_min_max(row.min, pos2(chat_rect.left(), row.bottom()))
    } else {
        row
    };
    let id = ui.make_persistent_id(("channel-row", &channel.id));
    let response = ui.interact(
        join_rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = pointer_inside && (enabled || chat_button) || response.has_focus();
    if active || hovered {
        let fill = if active { ui_style::ELEVATED } else { ELEVATED };
        ui.painter().rect_filled(row, 6, fill);
        if active {
            ui.painter().rect_filled(
                Rect::from_min_size(row.left_center() - vec2(2.0, 9.0), vec2(3.0, 18.0)),
                1,
                SECONDARY,
            );
        }
    }
    let color = if active || hovered {
        TEXT
    } else {
        Color32::from_rgb(92, 92, 104)
    };
    let icon_center = pos2(row.left() + 18.0, row.center().y);
    if voice {
        paint_speaker(
            ui,
            icon_center,
            if active { ui_style::MUTED } else { color },
        );
    } else {
        ui_style::hash_glyph(ui, icon_center, 14., Color32::from_rgb(110, 110, 122));
    }
    let mut right = if chat_button || voice && row.width() > 160.0 {
        // The WebView keeps room for the channel controls even when hidden.
        chat_rect.left() - if row.width() > 160.0 { 24.0 } else { 0.0 }
    } else {
        row.right() - 8.0
    };
    let elapsed = app.voice_roster.elapsed_seconds(&channel.id);
    if voice
        && row.width() > 150.0
        && !app.voice_roster.occupants(&channel.id).is_empty()
        && let Some(seconds) = elapsed
    {
        let timer = if seconds < 3600 {
            format!("{:02}:{:02}", seconds / 60, seconds % 60)
        } else {
            format!(
                "{}:{:02}:{:02}",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60
            )
        };
        let galley =
            ui.painter()
                .layout_no_wrap(timer, FontId::proportional(12.0), ui_style::MUTED);
        right -= galley.size().x + 7.0;
        ui.painter().galley(
            pos2(right, row.center().y - galley.size().y * 0.5),
            galley,
            ui_style::MUTED,
        );
        right -= 10.0;
        ui_style::paint_icon(
            ui,
            pos2(right, row.center().y),
            Icon::Clock,
            ui_style::MUTED,
        );
        right -= 9.0;
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
    if app
        .notifications
        .muted(app.selected_space.as_deref(), &channel.id, ui.ctx())
        && right - row.left() > 85.0
    {
        right -= 10.0;
        ui_style::paint_icon(
            ui,
            pos2(right, row.center().y),
            Icon::MutedBell,
            ui_style::MUTED,
        );
        right -= 13.0;
    }
    let unread = if active && !voice {
        0
    } else {
        app.unread_count(&channel.id)
    };
    if unread > 0 {
        ui.painter().circle_filled(
            pos2(right - 4., row.center().y),
            4.,
            Color32::from_rgb(253, 164, 175),
        );
        right -= 14.;
    }
    let text = Rect::from_min_max(
        pos2(row.left() + 34.0, row.top()),
        pos2(right.max(row.left() + 34.0), row.bottom()),
    );
    let color = if unread > 0 { TEXT } else { color };
    let mut label = egui::text::LayoutJob::simple_singleline(
        channel.name.clone(),
        if active || hovered || unread > 0 {
            semibold(15.0)
        } else {
            FontId::proportional(15.0)
        },
        color,
    );
    label.wrap = egui::text::TextWrapping::truncate_at_width(text.width().max(1.0));
    let galley = ui.painter().layout_job(label);
    ui.painter()
        .with_clip_rect(text.intersect(ui.clip_rect()))
        .galley(
            text.left_center() - vec2(0.0, galley.size().y * 0.5),
            galley,
            color,
        );
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, active, &channel.name));
    let response = if unread > 0 {
        response.on_hover_text(format!(
            "{} · {}: {unread}",
            channel.name,
            t("native.unreadLabel")
        ))
    } else {
        response.on_hover_text(&channel.name)
    };
    let mut action = None;
    response.context_menu(|ui| {
        action = crate::notifications::menu(
            ui,
            app,
            crate::notifications::Target::Channel(channel.id.clone()),
        )
        .map(ChannelAction::Notification);
        if crate::space_actions::can_manage_channels(app, Some(channel))
            && ui.button(t("spaces.channels.settings")).clicked()
        {
            action = Some(ChannelAction::EditChannel(channel.id.clone()));
            ui.close();
        }
        if crate::space_permissions::available(app)
            && ui.button(t("native.channelAccess")).clicked()
        {
            action = Some(ChannelAction::Permissions(
                crate::space_permissions::Entity::channel(channel),
            ));
            ui.close();
        }
    });
    if chat_button {
        let chat = ui.interact(chat_rect, id.with("chat"), Sense::click());
        let chat_color = if chat.hovered() || chat.has_focus() {
            TEXT
        } else {
            ui_style::MUTED
        };
        ui_style::paint_icon(ui, chat_rect.center(), Icon::Chat, chat_color);
        let label = t("voice.chatPanel.openChannel").replace("{{channel}}", &channel.name);
        chat.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &label));
        if chat.on_hover_text(label).clicked() {
            action = Some(ChannelAction::Chat(channel.id.clone()));
        }
    }
    if voice {
        if app.show_channel_gif(&channel.id) {
            let gif = channel.topic.as_deref().and_then(crate::gifs::vibe_url);
            if let Some(vibe) = ui
                .push_id(id.with("vibe"), |ui| {
                    crate::ui_gifs::channel_image(
                        ui,
                        app,
                        gif.as_ref(),
                        app.can_manage_vibe(&channel.id),
                    )
                })
                .inner
            {
                action = Some(ChannelAction::Vibe(channel.id.clone(), vibe));
            }
        }
        voice_occupants(ui, app, &channel.id);
    }
    action.or_else(|| {
        (enabled && response.clicked() && (!active || (voice && !app.viewing_voice))).then(|| {
            if voice {
                ChannelAction::Join(channel.id.clone())
            } else {
                ChannelAction::Chat(channel.id.clone())
            }
        })
    })
}

fn voice_occupants(ui: &mut Ui, app: &App, channel: &str) {
    for id in app.voice_roster.occupants(channel) {
        let member = app
            .space_details
            .as_ref()
            .and_then(|space| space.members.iter().find(|member| &member.user_id == id));
        let own = app
            .session_for_space(channel)
            .map(|session| &session.user)
            .filter(|user| &user.id == id);
        let peer = app
            .direct
            .channels
            .iter()
            .find(|dialog| dialog.id == channel)
            .and_then(|dialog| dialog.members.iter().find(|user| &user.id == id));
        let user = peer
            .or_else(|| member.map(|member| &member.user.account))
            .or(own);
        let name = member.map_or_else(
            || user.map_or(t("native.member"), display_name),
            |member| member.name(),
        );
        let status = app.voice_roster.status_for(channel, id);
        let avatar_size = if app.preferences.compact { 20.0 } else { 24.0 };
        let (row, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), avatar_size + 6.0),
            Sense::hover(),
        );
        let row = Rect::from_min_max(
            row.left_top() + vec2(46.0, 0.0),
            row.right_bottom() - vec2(10.0, 0.0),
        );
        let mut content = ui.new_child(
            UiBuilder::new()
                .id_salt(("voice-occupant", channel, id))
                .max_rect(row)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let avatar = if let Some(user) = user {
            user_avatar(&mut content, app, user, avatar_size).rect
        } else {
            let (avatar, _) =
                content.allocate_exact_size(vec2(avatar_size, avatar_size), Sense::hover());
            content
                .painter()
                .circle_filled(avatar.center(), avatar_size / 2.0, ELEVATED);
            avatar
        };
        if app.user_speaking(channel, id, user) {
            content.painter().circle_stroke(
                avatar.center(),
                avatar_size / 2.0 + 1.0,
                Stroke::new(2.0_f32, ONLINE),
            );
        }
        let indicators = [
            (
                status.is_deafened,
                Control::Headphones(true),
                t("native.deaf"),
            ),
            (
                status.is_muted && !status.is_deafened,
                Control::Microphone(true),
                t("native.micMuted"),
            ),
            (
                status.is_camera_on,
                Control::Camera(false),
                t("native.videoOn"),
            ),
            (
                status.is_screen_sharing,
                Control::Screen,
                t("voice.controls.shareScreen"),
            ),
        ];
        let status_width =
            indicators.iter().filter(|(visible, _, _)| *visible).count() as f32 * 18.0;
        let left = avatar.right() + 8.0;
        let name_rect = Rect::from_min_max(
            pos2(left, row.top()),
            pos2((row.right() - status_width).max(left), row.bottom()),
        );
        let mut job = egui::text::LayoutJob::simple_singleline(
            name.to_owned(),
            FontId::proportional(13.0),
            SECONDARY,
        );
        job.wrap.max_width = name_rect.width();
        job.wrap.max_rows = 1;
        let galley = content.painter().layout_job(job);
        content.painter().with_clip_rect(name_rect).galley(
            name_rect.left_center() - vec2(0.0, galley.size().y * 0.5),
            galley,
            SECONDARY,
        );
        content
            .interact(name_rect, content.id().with("name"), Sense::hover())
            .on_hover_text(name);
        let start = row.right() - status_width;
        for (i, (_, icon, label)) in indicators
            .into_iter()
            .filter(|(visible, _, _)| *visible)
            .enumerate()
        {
            let rect = Rect::from_center_size(
                pos2(start + 9.0 + i as f32 * 18.0, row.center().y),
                vec2(16.0, 18.0),
            );
            paint_control(&content, rect.center(), icon, SECONDARY);
            content
                .interact(rect, content.id().with(label), Sense::hover())
                .on_hover_text(label);
        }
    }
}

fn paint_speaker(ui: &Ui, center: egui::Pos2, color: Color32) {
    let pivot = center - vec2(2.5, 0.0);
    let points = [
        pivot + vec2(-5.0, -2.5),
        pivot + vec2(-2.0, -2.5),
        pivot + vec2(1.5, -6.0),
        pivot + vec2(1.5, 6.0),
        pivot + vec2(-2.0, 2.5),
        pivot + vec2(-5.0, 2.5),
    ];
    ui.painter().add(egui::Shape::convex_polygon(
        points.to_vec(),
        color,
        Stroke::NONE,
    ));
    for radius in [4.0, 7.0] {
        let wave: Vec<_> = (-3..=3)
            .map(|point| {
                let angle = point as f32 * 0.25;
                pivot + vec2(2.0 + radius * angle.cos(), radius * angle.sin())
            })
            .collect();
        ui.painter()
            .add(egui::Shape::line(wave, Stroke::new(1.35_f32, color)));
    }
}

fn account(ui: &mut Ui, app: &mut App) {
    let Some(session) = &app.session else { return };
    let name = display_name(&session.user);
    let handle = format!("@{}", session.user.username);
    let connected = app.voice_channel.is_some() && !app.voice_connecting;
    let microphone_off = app.voice_muted || app.voice_deafened;
    let microphone_blocker = app.microphone_blocker();
    let microphone_label = microphone_blocker.unwrap_or(if microphone_off {
        t("spaces.sidebar.userArea.unmute")
    } else {
        t("spaces.sidebar.userArea.mute")
    });
    let audio_label = if app.voice_deafened {
        t("spaces.sidebar.userArea.undeafen")
    } else {
        t("voice.controls.deafen")
    };
    let mut toggle_microphone = false;
    let mut toggle_audio = false;
    let mut settings_open = false;
    let width = ui.available_width();
    let anchor = Rect::from_min_size(ui.cursor().min, vec2(width, 0.0));
    let (input_popup, output_popup) = ui
        .horizontal(|ui| {
            let narrow = width < 204.0;
            let show_arrows = width >= 168.0;
            ui.spacing_mut().item_spacing.x = if narrow { 2.0 } else { 4.0 };
            let response = crate::ui::avatar_at(
                ui,
                app,
                &session.user,
                if narrow { 26.0 } else { 34.0 },
                Some(&session.origin),
            );
            if app.microphone_speaking() {
                ui.painter().circle_stroke(
                    response.rect.center(),
                    response.rect.width() / 2.0 + 1.0,
                    Stroke::new(2.0_f32, ONLINE),
                );
            }
            let center = response.rect.right_bottom() - vec2(3.0, 3.0);
            ui.painter()
                .circle_filled(center, 6.0, Color32::from_rgb(24, 24, 31));
            ui.painter().circle_filled(
                center,
                4.0,
                if app.socket_ready {
                    app.account_presence
                        .unwrap_or(crate::ui_roster::Presence::Online)
                        .color()
                } else {
                    SECONDARY
                },
            );
            let arrows_width = if show_arrows {
                2.0 * (15.0 + ui.spacing().item_spacing.x)
            } else {
                0.0
            };
            let width =
                (ui.available_width() - 3.0 * (30.0 + ui.spacing().item_spacing.x) - arrows_width)
                    .max(0.0);
            if width >= 26.0 {
                let (text, _) = ui.allocate_exact_size(vec2(width, 31.0), Sense::hover());
                let painter = ui.painter().with_clip_rect(text);
                painter.text(
                    text.left_top() + vec2(0.0, 1.0),
                    Align2::LEFT_TOP,
                    name,
                    semibold(13.0),
                    TEXT,
                );
                painter.text(
                    text.left_bottom() - vec2(0.0, 1.0),
                    Align2::LEFT_BOTTOM,
                    &handle,
                    FontId::proportional(11.0),
                    ui_style::MUTED,
                );
            }
            toggle_microphone = icon_control(
                ui,
                microphone_label,
                Control::Microphone(connected && microphone_off),
                microphone_blocker.is_none(),
            )
            .clicked();
            let input = show_arrows.then(|| {
                ui_style::icon_button(ui, Icon::Down, t("native.mic"), [15.0, 30.0], true)
            });
            toggle_audio = icon_control(
                ui,
                if connected {
                    audio_label
                } else {
                    t("native.callOnly")
                },
                Control::Headphones(app.voice_deafened),
                connected,
            )
            .clicked();
            let output = show_arrows.then(|| {
                ui_style::icon_button(ui, Icon::Down, t("native.output"), [15.0, 30.0], true)
            });
            settings_open =
                icon_control(ui, t("settings.nav.userSettings"), Control::Settings, true).clicked();
            (input, output)
        })
        .inner;
    for (button, scope) in [(input_popup, Scope::Input), (output_popup, Scope::Output)] {
        if let Some(button) = button {
            audio_popup(ui, app, &button, scope, anchor);
        }
    }
    if toggle_microphone {
        app.toggle_voice_mute();
    }
    if toggle_audio {
        app.toggle_voice_deafen();
    }
    if settings_open {
        app.settings_page = Some(crate::ui_settings::Page::Account);
    }
}

fn audio_popup(ui: &Ui, app: &mut App, button: &egui::Response, scope: Scope, anchor: Rect) {
    let popup = egui::Popup::from_toggle_button_response(button)
        .anchor(anchor)
        .align(egui::RectAlign::TOP_START)
        .gap(1.0)
        .width(anchor.width().max(226.0))
        .frame(
            Frame::popup(ui.style())
                .fill(ui_style::CARD)
                .corner_radius(9)
                .stroke(Stroke::new(1.0_f32, ui_style::BORDER))
                .inner_margin(Margin::symmetric(16, 10)),
        )
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    if button.clicked() && !popup.is_open() {
        app.open_audio_devices();
    }
    popup.show(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        app.audio_settings(ui, scope);
        ui_style::rule(ui);
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::click());
        if response.hovered() || response.has_focus() {
            ui.painter()
                .rect_filled(rect.expand2(vec2(5.0, 0.0)), 5, ui_style::ELEVATED);
        }
        ui.painter().text(
            rect.left_center(),
            Align2::LEFT_CENTER,
            t("spaces.sidebar.userArea.voiceSettings"),
            semibold(15.0),
            TEXT,
        );
        paint_control(
            ui,
            rect.right_center() - vec2(9.0, 0.0),
            Control::Settings,
            ui_style::MUTED,
        );
        response.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Button,
                true,
                t("spaces.sidebar.userArea.voiceSettings"),
            )
        });
        if response.clicked() {
            app.settings_page = Some(crate::ui_settings::Page::Voice);
            app.open_audio_devices();
            ui.close();
        }
    });
}

#[derive(Clone, Copy)]
enum Control {
    Settings,
    Call,
    Microphone(bool),
    Headphones(bool),
    Camera(bool),
    Screen,
    QuickShare,
    Noise,
    Chat,
    Fullscreen,
    HangUp,
    Signal,
}

fn icon_control(ui: &mut Ui, label: &str, glyph: Control, enabled: bool) -> egui::Response {
    control_button(ui, label, glyph, enabled, None, None)
}

pub(crate) fn direct_video_button(ui: &mut Ui, enabled: bool) -> egui::Response {
    icon_control(
        ui,
        t("spaces.main.dm.startVideoCall"),
        Control::Camera(true),
        enabled,
    )
}

pub(crate) fn direct_call_button(ui: &mut Ui, enabled: bool) -> egui::Response {
    icon_control(
        ui,
        t("spaces.main.dm.startVoiceCall"),
        Control::Call,
        enabled,
    )
}

pub(crate) fn camera_control(
    ui: &mut Ui,
    label: &str,
    enabled: bool,
    active: bool,
    circle: Option<f32>,
) -> egui::Response {
    control_button(
        ui,
        label,
        Control::Camera(active),
        enabled,
        Some(active),
        circle,
    )
}

fn control_button(
    ui: &mut Ui,
    label: &str,
    glyph: Control,
    enabled: bool,
    tile_active: Option<bool>,
    circle: Option<f32>,
) -> egui::Response {
    let size = if let Some(diameter) = circle {
        vec2(diameter, diameter)
    } else if tile_active.is_some() {
        vec2(ui.available_width(), 34.0)
    } else {
        vec2(30.0, 30.0)
    };
    let response = ui.add_enabled(enabled, Button::new("").min_size(size).frame(false));
    let hovered = response.hovered() || response.has_focus();
    let end_call = matches!(glyph, Control::HangUp) && circle.is_some();
    if let Some(diameter) = circle {
        let fill = if end_call {
            if hovered {
                Color32::from_rgb(244, 99, 124)
            } else {
                Color32::from_rgb(253, 164, 175)
            }
        } else if tile_active == Some(true) {
            Color32::from_rgb(45, 68, 61)
        } else if hovered {
            ELEVATED
        } else {
            SIDEBAR
        };
        ui.painter()
            .circle_filled(response.rect.center(), diameter * 0.5, fill);
    } else if let Some(active) = tile_active {
        let fill = if active {
            Color32::from_rgb(45, 68, 61)
        } else if hovered {
            ELEVATED
        } else {
            Color32::from_rgb(15, 15, 21)
        };
        ui.painter().rect_filled(response.rect, 4, fill);
    } else if hovered {
        ui.painter().rect_filled(response.rect, 6, ELEVATED);
    }
    let base_color = if end_call {
        Color32::WHITE
    } else if matches!(
        glyph,
        Control::HangUp | Control::Microphone(true) | Control::Headphones(true)
    ) {
        DANGER
    } else if tile_active == Some(true) {
        ONLINE
    } else if hovered {
        TEXT
    } else {
        SECONDARY
    };
    let color = if enabled {
        base_color
    } else {
        base_color.gamma_multiply(0.5)
    };
    let center = response.rect.center();
    paint_control(ui, center, glyph, color);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    response.on_hover_text(label).on_disabled_hover_text(label)
}

fn paint_control(ui: &Ui, center: egui::Pos2, glyph: Control, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    let line = |a, b| ui.painter().line_segment([center + a, center + b], stroke);
    let box_outline = |offset, size, radius| {
        ui.painter().rect_stroke(
            Rect::from_center_size(center + offset, size),
            radius,
            stroke,
            StrokeKind::Middle,
        );
    };
    let arc = |radius: f32, offset: egui::Vec2, start: f32, sweep: f32| {
        let points = (0..=12)
            .map(|step| {
                let angle = start + step as f32 / 12.0 * sweep;
                center + offset + vec2(radius * angle.cos(), radius * angle.sin())
            })
            .collect();
        ui.painter().add(egui::Shape::line(points, stroke));
    };
    match glyph {
        Control::Settings => {
            ui.painter().circle_stroke(center, 5.5, stroke);
            ui.painter().circle_stroke(center, 2.1, stroke);
            for index in 0..8 {
                let angle = index as f32 * std::f32::consts::FRAC_PI_4;
                let direction = vec2(angle.cos(), angle.sin());
                line(direction * 5.5, direction * 8.0);
            }
        }
        Control::Call => {
            arc(7.5, vec2(2.5, -2.5), 1.14, 1.86);
            box_outline(vec2(-5.5, -2.5), vec2(4.5, 6.0), 1);
            box_outline(vec2(3.0, 5.5), vec2(6.0, 4.5), 1);
        }
        Control::Microphone(muted) => {
            box_outline(vec2(0.0, -2.0), vec2(5.0, 9.0), 2);
            arc(5.0, vec2(0.0, 0.0), 0.0, std::f32::consts::PI);
            line(vec2(0.0, 5.0), vec2(0.0, 8.0));
            if muted {
                line(vec2(-7.0, -6.0), vec2(7.0, 7.0));
            }
        }
        Control::Headphones(muted) => {
            arc(
                6.0,
                vec2(0.0, 2.0),
                std::f32::consts::PI,
                std::f32::consts::PI,
            );
            for x in [-6.0, 6.0] {
                box_outline(vec2(x, 3.5), vec2(3.0, 5.0), 1);
            }
            if muted {
                line(vec2(-7.0, -6.0), vec2(7.0, 7.0));
            }
        }
        Control::Camera(active) => {
            box_outline(vec2(-2.0, 0.0), vec2(10.0, 9.0), 1);
            for (a, b) in [
                (vec2(3.0, -1.5), vec2(7.0, -4.0)),
                (vec2(7.0, -4.0), vec2(7.0, 4.0)),
                (vec2(7.0, 4.0), vec2(3.0, 1.5)),
            ] {
                line(a, b);
            }
            if !active {
                line(vec2(-8.0, -7.0), vec2(8.0, 7.0));
            }
        }
        Control::Fullscreen => {
            for x in [-1.0, 1.0] {
                for y in [-1.0, 1.0] {
                    line(vec2(7.0 * x, 3.0 * y), vec2(7.0 * x, 7.0 * y));
                    line(vec2(3.0 * x, 7.0 * y), vec2(7.0 * x, 7.0 * y));
                }
            }
        }
        Control::Chat => ui_style::paint_icon(ui, center, Icon::Chat, color),
        Control::Noise => {
            paint_control(ui, center, Control::Microphone(false), color);
            for x in [-1.0, 1.0] {
                line(vec2(x * 8.0, -5.0), vec2(x * 8.0, 1.0));
            }
        }
        Control::QuickShare => {
            box_outline(vec2(0.0, -1.5), vec2(15.0, 11.0), 1);
            line(vec2(-3.0, 7.0), vec2(3.0, 7.0));
            line(vec2(0.0, 4.0), vec2(0.0, 7.0));
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    center + vec2(-1.5, -4.5),
                    center + vec2(3.0, -1.5),
                    center + vec2(-1.5, 1.5),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Control::Screen => {
            box_outline(vec2(0.0, -1.5), vec2(15.0, 10.0), 1);
            line(vec2(-5.0, 6.0), vec2(5.0, 6.0));
            line(vec2(0.0, 3.5), vec2(0.0, 6.0));
            line(vec2(-2.0, -1.0), vec2(0.0, -3.0));
            line(vec2(0.0, -3.0), vec2(2.0, -1.0));
        }
        Control::HangUp => {
            arc(8.0, vec2(0.0, 5.0), 3.9, 1.63);
            for x in [-6.0, 6.0] {
                ui.painter().rect_filled(
                    Rect::from_center_size(center + vec2(x, 0.5), vec2(4.0, 5.0)),
                    1,
                    color,
                );
            }
        }
        Control::Signal => {
            for radius in [5.0, 9.0] {
                arc(radius, vec2(0.0, 5.5), 3.85, 1.73);
            }
            ui.painter()
                .circle_filled(center + vec2(0.0, 4.0), 1.25, color);
        }
    }
}

fn direct_header(ui: &mut Ui, app: &mut App) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0_f32, BORDER),
    );
    let input = rect.shrink2(vec2(10.0, 8.0));
    let response = ui.interact(input, ui.id().with("direct-search"), Sense::click());
    let label = t("dm.search.trigger");
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    ui.painter().rect(
        input,
        4,
        Color32::from_rgb(17, 17, 24),
        Stroke::new(1.0_f32, if response.has_focus() { ACCENT } else { BORDER }),
        StrokeKind::Inside,
    );
    ui.painter().with_clip_rect(input.shrink(5.0)).text(
        input.left_center() + vec2(9.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        if response.hovered() {
            SECONDARY
        } else {
            ui_style::MUTED
        },
    );
    if response.clicked() {
        app.direct.start_search();
    }
}

pub(crate) fn direct_search(ctx: &egui::Context, app: &mut App) {
    if !app.direct.search_open {
        return;
    }
    if app.chat_kind != ChatKind::Direct {
        app.direct.finish_search();
        return;
    }
    let mut group = false;
    let mut close = false;
    let now = std::time::Instant::now();
    let dialog = egui::Modal::new(egui::Id::new("new-direct-message"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).clamp(170.0, 450.0));
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(t("dm.newDm.title")).font(semibold(18.0)))
                        .truncate(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui_style::icon_button(
                        ui,
                        Icon::Close,
                        t("common.actions.close"),
                        [28.0, 28.0],
                        true,
                    )
                    .clicked();
                });
            });
            ScrollArea::vertical()
                .id_salt("dm-dialog-body")
                .max_height((ctx.content_rect().height() - 112.0).clamp(34.0, 460.0))
                .show(ui, |ui| {
                    let id = ui.make_persistent_id("new-direct-input");
                    let enter = ui.memory(|m| m.has_focus(id)) && plain_enter(ui);
                    let input = ui.add_enabled(
                        !app.direct.opening,
                        TextEdit::singleline(&mut app.direct.query)
                            .id(id)
                            .desired_width(f32::INFINITY)
                            .margin(Margin::symmetric(10, 9))
                            .hint_text(t("dm.newDm.searchPlaceholder")),
                    );
                    if std::mem::take(&mut app.direct.focus_search) {
                        input.request_focus();
                    }
                    if input.changed() {
                        app.direct.query_changed();
                        if app.direct.query.trim().chars().count() >= 2 {
                            app.direct.search_at = Some(now + Duration::from_millis(300));
                        }
                    }
                    if let Some(at) = app.direct.search_at {
                        if at <= now || enter {
                            app.search_direct();
                        } else {
                            ctx.request_repaint_after(at - now);
                        }
                    } else if enter && !app.direct.searched {
                        app.search_direct();
                    }
                    if let Some(error) = &app.direct.error {
                        ui.colored_label(DANGER, error);
                    }
                    if app.direct.opening || app.direct.searching {
                        ui.spinner();
                    }
                    let recent = app.direct.query.trim().is_empty();
                    let results = if recent {
                        &app.direct.social.list.friends
                    } else {
                        &app.direct.results
                    };
                    let mut open = None;
                    ScrollArea::vertical()
                        .id_salt("dm-users")
                        .max_height((ctx.content_rect().height() - 224.0).clamp(38.0, 315.0))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            if app.direct.searched && results.is_empty() {
                                ui.label(RichText::new(t("dm.newDm.noUsers")).color(SECONDARY));
                            }
                            for user in results {
                                let host = user
                                    .delivered_by
                                    .as_ref()
                                    .and_then(|origin| origin.host_str());
                                let mut name =
                                    format!("{} · @{}", display_name(user), user.username);
                                if let Some(host) = host {
                                    name.push_str(&format!(" · {host}"));
                                }
                                let response = ui
                                    .push_id((&user.id, &user.delivered_by, "direct-user"), |ui| {
                                        profile_row(
                                            ui,
                                            app,
                                            Some(user),
                                            &name,
                                            (None, 0),
                                            false,
                                            !app.direct.opening,
                                        )
                                    })
                                    .inner;
                                if response.clicked()
                                    || (enter
                                        && !input.changed()
                                        && results.len() == 1
                                        && !recent
                                        && !app.direct.opening)
                                {
                                    open = Some(user.clone());
                                }
                            }
                        });
                    if let Some(user) = open {
                        if let Some(origin) = user.delivered_by.clone() {
                            app.open_direct_person(user, origin);
                        } else {
                            app.open_direct_chat(user.id);
                        }
                    }
                    ui_style::rule(ui);
                    group = ui
                        .add_enabled(
                            !app.direct.opening,
                            Button::new(t("native.newGroup")).frame(false),
                        )
                        .clicked();
                });
        });
    if group || close || dialog.should_close() {
        app.direct.finish_search();
        if group {
            app.new_group_dm();
        }
    }
}

fn direct_sidebar(ui: &mut Ui, app: &mut App) {
    for (page, label) in [
        (Home::Friends, t("common.labels.friends")),
        (Home::Explore, t("spaces.sidebar.dmList.explore")),
        (Home::Project, "Backspace"),
    ] {
        let selected = app.selected_channel.is_none() && app.home == page;
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
        if selected || response.hovered() || response.has_focus() {
            ui.painter().rect_filled(
                rect,
                6,
                Color32::from_white_alpha(if selected { 41 } else { 18 }),
            );
        }
        let color = if selected {
            TEXT
        } else if response.hovered() {
            SECONDARY
        } else {
            ui_style::MUTED
        };
        let center = rect.left_center() + vec2(20.0, 0.0);
        match page {
            Home::Friends => {
                ui.painter().circle_stroke(
                    center + vec2(3.0, -6.0),
                    3.0,
                    Stroke::new(2.0_f32, color),
                );
                ui.painter().circle_filled(
                    center - vec2(8.0, 2.0),
                    3.5,
                    color.gamma_multiply(0.55),
                );
                ui.painter().rect_filled(
                    Rect::from_center_size(center + vec2(3.0, 4.0), vec2(16.0, 6.0)),
                    3,
                    color,
                );
            }
            Home::Explore => ui_style::paint_icon(ui, center, Icon::Compass, color),
            Home::Project => {
                crate::project::mark(ui, center, color);
                if app.project.unseen {
                    ui.painter()
                        .circle_filled(rect.right_center() - vec2(12.0, 0.0), 3.5, ONLINE);
                }
            }
        }
        ui.painter()
            .with_clip_rect(rect.intersect(ui.clip_rect()))
            .text(
                rect.left_center() + vec2(44.0, 0.0),
                Align2::LEFT_CENTER,
                label,
                if selected {
                    semibold(16.0)
                } else {
                    FontId::proportional(16.0)
                },
                color,
            );
        response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, selected, label));
        if response.clicked() {
            match page {
                Home::Friends => app.show_friends(),
                Home::Explore => app.show_explore(),
                Home::Project => app.show_project(),
            }
        }
    }
    ui.add_space(8.0);
    if !app.direct.search_open {
        if app.direct.opening {
            ui.spinner();
        }
        if let Some(error) = &app.direct.error {
            ui.label(RichText::new(error).color(DANGER));
        }
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                RichText::new(t("spaces.sidebar.directMessages"))
                    .font(semibold(12.0))
                    .color(ui_style::MUTED),
            )
            .truncate(),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if app.direct.loading {
                ui.spinner();
            }
            let add = ui.add(
                Button::new(RichText::new("+").size(19.0).color(ui_style::MUTED))
                    .frame(false)
                    .min_size(vec2(24.0, 26.0)),
            );
            add.context_menu(|ui| {
                if ui.button(t("native.newGroup")).clicked() {
                    ui.close();
                    app.new_group_dm();
                }
                if ui.button(t("native.refreshDms")).clicked() {
                    ui.close();
                    app.load_direct_channels();
                }
            });
            if add.on_hover_text(t("dm.newDm.title")).clicked() {
                app.direct.start_search();
            }
        });
    });
    if !app.direct.loading && app.direct.channels.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(14.0);
            crate::ui_friends::mascot(ui, 80.0, true);
            ui.add_space(7.0);
            ui.label(
                RichText::new(t("dm.list.empty"))
                    .size(13.0)
                    .color(ui_style::MUTED),
            );
        });
    }
    let mut selected = None;
    let mut manage = None;
    let mut close = None;
    for dialog in &app.direct.channels {
        if !app.direct.visible(dialog, app.selected_channel.as_deref()) {
            continue;
        }
        let Some(session) = app.session_for_space(&dialog.id) else {
            continue;
        };
        let name = dialog.title(&session.user.id);
        let partner = dialog
            .members
            .iter()
            .find(|user| user.id != session.user.id)
            .cloned()
            .map(|mut user| {
                user.delivered_by = Some(session.origin.clone());
                user
            });
        let active = app.selected_channel.as_deref() == Some(&dialog.id);
        let response = ui
            .push_id((&dialog.id, "direct-dialog"), |ui| {
                profile_row(
                    ui,
                    app,
                    partner.as_ref(),
                    &name,
                    (Some(dialog), app.unread_count(&dialog.id)),
                    active,
                    true,
                )
            })
            .inner;
        if response.clicked() && !active {
            selected = Some(dialog.id.clone());
        }
        response.context_menu(|ui| {
            if dialog.owner_id.is_some() {
                if ui.button(t("native.manageGroup")).clicked() {
                    manage = Some(dialog.id.clone());
                    ui.close();
                }
            } else if ui.button(t("native.closeDm")).clicked() {
                close = Some(dialog.id.clone());
                ui.close();
            }
        });
    }
    if let Some(dialog) = selected {
        app.select_direct(dialog);
    }
    if let Some(dialog) = manage {
        app.manage_group_dm(dialog);
    } else if let Some(dialog) = close {
        app.close_direct(dialog);
    }
}

pub(crate) fn group_avatar(
    ui: &mut Ui,
    app: &App,
    dialog: &crate::direct::DirectChannel,
    rect: Rect,
    background: Color32,
) {
    let Some(session) = app.session_for_space(&dialog.id) else {
        return;
    };
    if let Some(texture) = dialog
        .icon
        .as_deref()
        .and_then(|icon| app.profile_image_at(&session.origin, icon))
    {
        crate::ui::paint_avatar_texture(ui, &texture, rect, (rect.width() * 0.5) as u8);
        return;
    }
    let users = dialog
        .members
        .iter()
        .filter(|u| u.id != session.user.id)
        .take(2)
        .collect::<Vec<_>>();
    let size = if users.len() > 1 {
        rect.width() * 0.69
    } else {
        rect.width()
    };
    for (index, user) in users.iter().enumerate() {
        let offset = (rect.width() - size) * index as f32;
        let avatar = Rect::from_min_size(rect.min + vec2(offset, offset), vec2(size, size));
        ui.painter()
            .circle_filled(avatar.center(), size * 0.5 + 1.5, background);
        let mut layer = ui.new_child(UiBuilder::new().max_rect(avatar));
        crate::ui::avatar_at(&mut layer, app, user, size, Some(&session.origin));
    }
}

fn profile_row(
    ui: &mut Ui,
    app: &App,
    profile: Option<&User>,
    title: &str,
    details: (Option<&crate::direct::DirectChannel>, u32),
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let (dialog, unread) = details;
    let preview = dialog.and_then(|d| d.last_message.as_ref());
    let Some(profile) = profile else {
        return nav_item(ui, title, selected, enabled);
    };
    let (row, response) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            if app.preferences.compact { 43.0 } else { 50.0 },
        ),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if selected || (enabled && response.hovered()) || response.has_focus() {
        ui.painter().rect_filled(row, 6, ELEVATED);
    }
    let avatar = Rect::from_center_size(row.left_center() + vec2(24., 0.), vec2(32., 32.));
    if let Some(group) = dialog.filter(|d| d.owner_id.is_some()) {
        group_avatar(ui, app, group, avatar, SIDEBAR);
    } else {
        user_avatar(
            &mut ui.new_child(UiBuilder::new().max_rect(avatar)),
            app,
            profile,
            32.0,
        );
        let status = app
            .direct
            .social
            .list
            .friends
            .iter()
            .find(|user| user.id == profile.id)
            .unwrap_or(profile);
        let dot = avatar.right_bottom() - vec2(4.0, 4.0);
        ui.painter().circle_filled(dot, 6.0, SIDEBAR);
        ui.painter()
            .circle_filled(dot, 3.5, crate::social::presence(status).color());
    }
    let left = avatar.right() + 10.0;
    let badge = unread_badge(ui, row, row.right() - 3.0, unread);
    let label = Rect::from_min_max(
        pos2(left, row.top()),
        row.right_bottom() - vec2(9.0 + badge, 0.0),
    );
    let text_color = if selected || response.hovered() || unread > 0 {
        TEXT
    } else {
        SECONDARY
    };
    let painter = ui.painter().with_clip_rect(label);
    let mut time_space = 0.0;
    if let Some(message) = preview
        && row.width() >= 216.0
        && let Some(time) = Local.timestamp_millis_opt(message.created_at).single()
    {
        let date = if time.date_naive() == Local::now().date_naive() {
            time.format("%H:%M").to_string()
        } else {
            format!("{}.{:02}", time.day(), time.month())
        };
        let date = painter.layout_no_wrap(date, FontId::proportional(11.0), ui_style::MUTED);
        time_space = date.size().x + 9.0;
        painter.galley(
            label.right_center() - vec2(date.size().x, 17.0),
            date,
            ui_style::MUTED,
        );
    }
    let title_rect = Rect::from_min_max(label.min, label.max - vec2(time_space, 0.0));
    let title_font = if selected || unread > 0 {
        semibold(15.0)
    } else {
        FontId::proportional(15.0)
    };
    painter.with_clip_rect(title_rect).text(
        label.left_center() - vec2(0.0, if preview.is_some() { 9.0 } else { 0.0 }),
        Align2::LEFT_CENTER,
        title,
        title_font,
        text_color,
    );
    if let Some(preview) = preview {
        let line = preview.display_content().lines().next().unwrap_or_default();
        painter.text(
            label.left_center() + vec2(0.0, 10.0),
            Align2::LEFT_CENTER,
            line,
            FontId::proportional(12.0),
            ui_style::MUTED,
        );
    }
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, selected, title));
    response.on_hover_text(title)
}

fn unread_badge(ui: &Ui, row: Rect, right: f32, count: u32) -> f32 {
    if count == 0 || right - row.left() < 60.0 {
        return 0.0;
    }
    let label = if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    };
    let font = semibold(10.0);
    let width = if count > 99 { 24.0 } else { 18.0 };
    let rectangle =
        Rect::from_center_size(pos2(right - width * 0.5, row.center().y), vec2(width, 16.0));
    ui.painter().rect_filled(rectangle, 8, DANGER);
    ui.painter().text(
        rectangle.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        SIDEBAR,
    );
    width + 6.0
}

fn voice_panel(ui: &mut Ui, app: &mut App) {
    let connected = app.voice_active
        && app.media_room.as_ref().is_some_and(|room| {
            room.connection_state() == livekit::prelude::ConnectionState::Connected
        });
    let calling = matches!(
        app.dm_call,
        dm_call::State::Outgoing { .. } | dm_call::State::Connecting { .. }
    );
    if app.voice_channel.is_some() || app.voice_connecting || calling {
        let name: Option<String> = if let Some(id) = app
            .dm_call
            .dm_channel_id()
            .filter(|_| calling || matches!(app.dm_call, dm_call::State::Active { .. }))
        {
            Some(app.dm_title(id))
        } else {
            app.voice_channel
                .as_deref()
                .and_then(|id| app.channels.iter().find(|channel| channel.id == id))
                .map(|channel| channel.name.clone())
        };
        let mut leave = false;
        ui.horizontal(|ui| {
            let (tile, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
            let fill = if connected {
                Color32::from_rgb(44, 65, 61)
            } else {
                ELEVATED
            };
            ui.painter().rect_filled(tile, 8, fill);
            paint_control(
                ui,
                tile.center(),
                Control::Signal,
                if connected { ONLINE } else { SECONDARY },
            );
            let width = (ui.available_width() - 30.0 - ui.spacing().item_spacing.x).max(0.0);
            let (rect, open) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
            {
                let title = if connected {
                    t("voice.status.connected")
                } else if matches!(app.dm_call, dm_call::State::Outgoing { .. }) {
                    t("native.call")
                } else {
                    t("native.joining")
                };
                let painter = ui.painter().with_clip_rect(rect);
                painter.text(
                    rect.left_top() + vec2(0.0, 1.0),
                    Align2::LEFT_TOP,
                    title,
                    semibold(13.0),
                    if connected { ONLINE } else { SECONDARY },
                );
                if let Some(name) = &name {
                    painter.text(
                        rect.left_bottom() - vec2(0.0, 1.0),
                        Align2::LEFT_BOTTOM,
                        name,
                        FontId::proportional(11.0),
                        SECONDARY,
                    );
                }
            }
            if open.on_hover_text(t("mobile.chat.openCall")).clicked()
                && app.voice_channel.is_some()
            {
                app.home = Home::Friends;
                app.viewing_voice = true;
            }
            let label = if connected {
                t("voice.mobileCall.disconnect")
            } else {
                t("native.cancelCall")
            };
            leave = icon_control(ui, label, Control::HangUp, true).clicked();
        });
        if leave {
            app.leave_voice();
            return;
        }
    }
    if let Some(status) = &app.voice_status {
        ui.add(egui::Label::new(RichText::new(status).color(DANGER).size(13.0)).wrap());
    }

    if app.voice_channel.is_some() && !app.voice_connecting {
        if app.microphone_starting() {
            ui.label(
                RichText::new(t("native.startingMic"))
                    .color(SECONDARY)
                    .size(12.0),
            );
        }
        if let Some(error) = &app.audio_error {
            ui.label(RichText::new(error).color(DANGER).size(12.0));
        }
        ui.spacing_mut().item_spacing.x = 4.0;
        let wide = ui.available_width() >= 195.0;
        ui.columns(if wide { 4 } else { 2 }, |columns| {
            app.camera_button(&mut columns[0], None);
            screen_button(&mut columns[1], app, None);
            if wide {
                quick_share(&mut columns[2], app, None);
                let noise = app.preferences.audio.processing.rnnoise;
                let label = t(if noise {
                    "voice.controls.noiseSuppressionOff"
                } else {
                    "voice.controls.noiseSuppressionOn"
                });
                if control_button(
                    &mut columns[3],
                    label,
                    Control::Noise,
                    true,
                    Some(noise),
                    None,
                )
                .clicked()
                {
                    app.audio_selection
                        .send_modify(|selection| selection.processing.rnnoise = !noise);
                    app.preferences.audio = app.audio_selection.borrow().clone();
                    app.save_preferences();
                }
            }
        });
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some(status) = &app.share_status {
            ui.label(RichText::new(status).color(DANGER).size(13.0));
        }

        if !app.viewing_voice && !app.video_offers.is_empty() {
            ui.separator();
            ui.label(RichText::new(t("native.video")).size(12.0));
            let mut watch = None;
            ScrollArea::vertical()
                .id_salt("video-offers")
                .max_height(105.0)
                .show(ui, |ui| {
                    for offer in &app.video_offers {
                        let selected = app.watched_video.as_ref() == Some(&offer.target);
                        let kind = if offer.target.source == TrackSource::Camera {
                            t("settings.voice.video.camera.label")
                        } else {
                            t("native.watch")
                        };
                        let label = format!("{kind} · {}", offer.name);
                        if nav_item(ui, &label, selected, true).clicked() {
                            watch = Some((!selected).then(|| offer.target.clone()));
                        }
                    }
                });
            if let Some(watch) = watch {
                app.watch_video(watch);
            }
        }
    }
}

fn quick_share(ui: &mut Ui, app: &mut App, circle: Option<f32>) {
    let active = app.share_phase == SharePhase::Active;
    let enabled = app.can_share_screen(false)
        && !app.share_pending
        && app.picker_task.is_none()
        && (active || app.share_phase == SharePhase::Idle);
    if control_button(
        ui,
        t("native.quickShare"),
        Control::QuickShare,
        enabled,
        Some(false),
        circle,
    )
    .clicked()
    {
        app.choose_window();
    }
}

fn screen_button(ui: &mut Ui, app: &mut App, circle: Option<f32>) {
    let (text, enabled) = match app.share_phase {
        SharePhase::Idle => (t("voice.controls.shareScreen"), app.can_share_screen(false)),
        SharePhase::Selecting => (t("native.cancelPick"), true),
        SharePhase::Starting => (t("native.cancelStream"), true),
        SharePhase::Active => (t("voice.controls.shareOptions"), true),
        SharePhase::Stopping => (t("native.stoppingStream"), false),
    };
    let response = control_button(
        ui,
        text,
        Control::Screen,
        enabled,
        Some(app.share_phase == SharePhase::Active),
        circle,
    );
    if let Some(active) = app.share_active {
        egui::Popup::menu(&response).show(|ui| {
            if ui
                .add_enabled(
                    !app.share_pending,
                    Button::new(t("voice.screenPicker.replaceTitle")),
                )
                .clicked()
            {
                app.open_share_menu();
                ui.close();
            }
            let mut audio = active.audio;
            if ui
                .add_enabled(
                    !app.share_pending && active.monitor && (audio || app.can_share_screen(true)),
                    egui::Checkbox::new(&mut audio, t("voice.streamSettings.systemAudio")),
                )
                .changed()
            {
                app.set_screen_audio(audio);
            }
            if app.share_pending {
                ui.label(t("native.applying"));
            }
            if let Some(error) = &app.share_status {
                ui.label(RichText::new(error).color(DANGER));
            }
            if ui.button(t("voice.controls.stopSharing")).clicked() {
                app.stop_screen_share();
                ui.close();
            }
        });
    } else if response.clicked() {
        if app.share_phase == SharePhase::Idle {
            app.open_share_menu()
        } else {
            app.stop_screen_share()
        }
    }
}

pub(crate) fn call_controls(ui: &mut Ui, app: &mut App, diameter: f32, count: usize) {
    let circle = Some(diameter);
    let blocker = app.microphone_blocker();
    let label = blocker.unwrap_or(t(if app.voice_muted {
        "voice.controls.unmute"
    } else {
        "voice.controls.mute"
    }));
    if control_button(
        ui,
        label,
        Control::Microphone(app.voice_muted),
        blocker.is_none(),
        None,
        circle,
    )
    .clicked()
    {
        app.toggle_voice_mute();
    }
    let label = t(if app.voice_deafened {
        "voice.controls.undeafen"
    } else {
        "voice.controls.deafen"
    });
    if control_button(
        ui,
        label,
        Control::Headphones(app.voice_deafened),
        app.media_room.is_some(),
        None,
        circle,
    )
    .clicked()
    {
        app.toggle_voice_deafen();
    }
    app.camera_button(ui, circle);
    screen_button(ui, app, circle);
    if count == 8 {
        quick_share(ui, app, circle);
    }
    if count >= 6
        && control_button(
            ui,
            t("voice.controls.toggleChat"),
            Control::Chat,
            true,
            Some(app.voice_chat_visible()),
            circle,
        )
        .clicked()
    {
        app.set_stream_fullscreen(false);
        app.toggle_voice_chat();
    }
    if count == 8 {
        let fullscreen = app.stream_viewer.fullscreen;
        let label = t(if fullscreen {
            "voice.controls.exitFullscreen"
        } else {
            "voice.controls.fullscreen"
        });
        if control_button(
            ui,
            label,
            Control::Fullscreen,
            true,
            Some(fullscreen),
            circle,
        )
        .clicked()
        {
            app.set_stream_fullscreen(!fullscreen);
        }
    }
    if control_button(
        ui,
        t("voice.mobileCall.disconnect"),
        Control::HangUp,
        true,
        None,
        circle,
    )
    .clicked()
    {
        app.leave_voice();
    }
}

pub(crate) fn voice_glyph(ui: &Ui, at: egui::Pos2) {
    paint_speaker(ui, at, SECONDARY);
}

pub(crate) fn voice_mute_glyph(ui: &Ui, at: egui::Pos2, color: Color32) {
    paint_control(ui, at, Control::Microphone(true), color);
}

fn nav_item(ui: &mut Ui, title: &str, selected: bool, enabled: bool) -> egui::Response {
    let label = RichText::new(title).color(if selected { TEXT } else { SECONDARY });
    ui.add_enabled(
        enabled,
        Button::new((label, Atom::grow()))
            .truncate()
            .selected(selected)
            .frame_when_inactive(selected)
            .min_size(vec2(ui.available_width(), 32.0)),
    )
    .on_hover_text(title)
}
