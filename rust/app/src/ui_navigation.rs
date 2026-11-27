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
    ui::{
        ACCENT, BORDER, DANGER, ELEVATED, ONLINE, SECONDARY, SIDEBAR, TEXT, display_name, initials,
        plain_enter, semibold, user_avatar,
    },
    ui_assets,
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
                .inner_margin(Margin::symmetric(8, 6))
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
            ui.add_space(9.0);
            let direct = app.chat_kind == ChatKind::Direct;
            if rail_item(
                ui,
                "Личные сообщения",
                direct,
                |painter, rect, corner, hovered| {
                    let fill = if direct || hovered {
                        ACCENT
                    } else {
                        Color32::from_rgb(58, 58, 68)
                    };
                    painter.painter().rect_filled(rect, corner, fill);
                    let texture = ui_assets::home_mark(painter.ctx());
                    let mark = Rect::from_center_size(rect.center(), vec2(15.0, 20.0));
                    egui::Image::new(&texture).paint_at(painter, mark);
                },
            )
            .clicked()
                && !direct
            {
                app.show_direct();
            }

            if !app.spaces.is_empty() {
                let (separator, _) = ui.allocate_exact_size(vec2(width, 2.0), Sense::hover());
                ui.painter().rect_filled(
                    Rect::from_center_size(separator.center(), vec2(32.0, 2.0)),
                    1,
                    BORDER,
                );
            }
            let mut next = None;
            for space in &app.spaces {
                let active = !direct && app.selected_space.as_deref() == Some(&space.id);
                let clicked = ui
                    .push_id(&space.id, |ui| {
                        rail_item(ui, &space.name, active, |ui, rect, corner, _| {
                            space_icon(ui, app, space, rect, corner);
                        })
                    })
                    .inner
                    .clicked();
                if clicked && !active {
                    next = Some(space.id.clone());
                }
            }
            if let Some(space) = next {
                app.select_space(space);
            }
        });
}

fn rail_item(
    ui: &mut Ui,
    label: &str,
    active: bool,
    icon: impl FnOnce(&Ui, Rect, u8, bool),
) -> egui::Response {
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, active, label));
    if ui.is_rect_visible(row) {
        let hovered = response.hovered() || response.has_focus();
        if active || hovered {
            let pill = Rect::from_center_size(
                pos2(row.left() + 1.0, row.center().y),
                vec2(6.0, if active { 32.0 } else { 16.0 }),
            );
            ui.painter().rect_filled(pill, 3, TEXT);
        }
        let tile = Rect::from_center_size(row.center(), vec2(40.0, 40.0));
        icon(ui, tile, if active || hovered { 13 } else { 20 }, hovered);
    }
    response.on_hover_text(label)
}

fn space_icon(ui: &Ui, app: &App, space: &Space, rect: Rect, corner: u8) {
    if let Some(texture) = space.icon.as_deref().and_then(|url| app.profile_image(url)) {
        super::ui::paint_avatar_texture(ui, &texture, rect, corner);
    } else {
        let colors = super::ui::space_gradient(&space.id, space.avatar_color.as_deref());
        super::ui::gradient_avatar(ui, rect, corner, initials(&space.name), colors);
    }
}

fn channel_list(ui: &mut Ui, app: &mut App) {
    if app.chat_kind == ChatKind::Direct {
        direct_header(ui, app);
    } else {
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(width, 48.0), Sense::hover());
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
        let text = rect.shrink2(vec2(16.0, 0.0));
        ui.painter().with_clip_rect(text).text(
            text.left_center(),
            Align2::LEFT_CENTER,
            title,
            semibold(15.0),
            TEXT,
        );
    }
    ScrollArea::vertical()
        .id_salt("backspace-channels")
        .auto_shrink([false; 2])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(8, 10))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if app.chat_kind == ChatKind::Direct {
                        direct_sidebar(ui, app);
                    } else if app.loading_channels {
                        ui.spinner().on_hover_text("Загрузка каналов");
                    } else if app.selected_space.is_none() {
                        ui.label(RichText::new("Нет пространств").color(SECONDARY));
                    } else {
                        space_channels(ui, app);
                    }
                });
        });
}

fn space_channels(ui: &mut Ui, app: &mut App) {
    let mut clicked = None;
    let mut edit_vibe = None;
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
            if channels.is_empty() {
                continue;
            }
            let id = ui.make_persistent_id(("category", category.id.as_str()));
            let mut open = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(true);
            if category_header(ui, &category.name, open).clicked() {
                open = !open;
                ui.data_mut(|data| data.insert_temp(id, open));
            }
            if open {
                for channel in channels {
                    if channel_row(ui, app, channel, &mut edit_vibe) {
                        clicked = Some(channel);
                    }
                }
            }
            ui.add_space(12.0);
        }
    }
    for channel in remaining {
        if channel_row(ui, app, channel, &mut edit_vibe) {
            clicked = Some(channel);
        }
    }
    if let Some(channel) = edit_vibe {
        if let Some(space) = app.selected_space.clone() {
            app.open_gif_picker(crate::gifs::Destination::Voice { space, channel });
        }
    } else if let Some(channel) = clicked {
        let id = channel.id.clone();
        if channel.kind == "voice" {
            app.join_voice(id);
        } else {
            app.select_channel(id);
        }
    } else if app.channels.is_empty() {
        ui.label(RichText::new("Нет доступных каналов").color(SECONDARY));
    }
}

fn category_header(ui: &mut Ui, label: &str, open: bool) -> egui::Response {
    let response = ui.add_sized([ui.available_width(), 22.0], Button::new("").frame(false));
    let rect = response.rect;
    let color = if response.hovered() {
        SECONDARY
    } else {
        Color32::from_rgb(139, 139, 151)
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

fn channel_row(ui: &mut Ui, app: &App, channel: &Channel, edit_vibe: &mut Option<String>) -> bool {
    let voice = channel.kind == "voice";
    if !voice && channel.kind != "text" {
        return false;
    }
    let active = if voice {
        app.voice_channel.as_deref() == Some(&channel.id)
    } else {
        !app.viewing_voice && app.selected_channel.as_deref() == Some(&channel.id)
    };
    let enabled = !voice || (app.socket_ready && !app.voice_connecting);
    let (row, response) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            if app.preferences.compact { 28.0 } else { 32.0 },
        ),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = response.hovered() && enabled || response.has_focus();
    if active || hovered {
        let fill = if active {
            Color32::from_rgb(54, 54, 62)
        } else {
            ELEVATED
        };
        ui.painter().rect_filled(row, 6, fill);
        if active {
            ui.painter().rect_filled(
                Rect::from_min_size(row.left_center() - vec2(0.0, 8.0), vec2(2.0, 16.0)),
                1,
                SECONDARY,
            );
        }
    }
    let color = if active || hovered { TEXT } else { SECONDARY };
    let icon_center = pos2(row.left() + 17.0, row.center().y);
    if voice {
        paint_speaker(ui, icon_center, color);
    } else {
        ui.painter().text(
            icon_center,
            Align2::CENTER_CENTER,
            "#",
            semibold(20.0),
            color,
        );
    }
    let text = Rect::from_min_max(
        pos2(row.left() + 34.0, row.top()),
        row.right_bottom() - vec2(8.0, 0.0),
    );
    ui.painter().with_clip_rect(text).text(
        text.left_center(),
        Align2::LEFT_CENTER,
        &channel.name,
        FontId::proportional(15.0),
        color,
    );
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, active, &channel.name));
    let response = response.on_hover_text(&channel.name);
    if voice {
        if app.show_channel_gif(&channel.id) {
            let gif = channel.topic.as_deref().and_then(crate::gifs::vibe_url);
            if crate::ui_gifs::channel_image(
                ui,
                app,
                gif.as_ref(),
                app.can_manage_vibe(&channel.id),
            ) {
                *edit_vibe = Some(channel.id.clone());
            }
        }
        voice_occupants(ui, app, &channel.id);
    }
    enabled && response.clicked() && (!active || (voice && !app.viewing_voice))
}

fn voice_occupants(ui: &mut Ui, app: &App, channel: &str) {
    for id in app.voice_roster.occupants(channel) {
        let member = app
            .space_details
            .as_ref()
            .and_then(|space| space.members.iter().find(|member| &member.user_id == id));
        let own = app
            .session
            .as_ref()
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
            || user.map_or("Участник", display_name),
            |member| member.name(),
        );
        let status = app.voice_roster.status(id);
        let avatar_size = if app.preferences.compact { 20.0 } else { 24.0 };
        let (row, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), avatar_size + 8.0),
            Sense::hover(),
        );
        let row = Rect::from_min_max(
            row.left_top() + vec2(34.0, 0.0),
            row.right_bottom() - vec2(6.0, 0.0),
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
                "Звук выключен",
            ),
            (
                status.is_muted && !status.is_deafened,
                Control::Microphone(true),
                "Микрофон выключен",
            ),
            (
                status.is_camera_on,
                Control::Camera(false),
                "Камера включена",
            ),
            (
                status.is_screen_sharing,
                Control::Screen,
                "Демонстрация экрана",
            ),
        ];
        content.spacing_mut().item_spacing.x = 4.0;
        let status_width =
            indicators.iter().filter(|(visible, _, _)| *visible).count() as f32 * 18.0;
        let width = (content.available_width() - status_width).max(0.0);
        content
            .add_sized(
                [width, 20.0],
                egui::Label::new(RichText::new(name).color(SECONDARY).size(13.0)).truncate(),
            )
            .on_hover_text(name);
        for (visible, icon, label) in indicators {
            if visible {
                let (rect, response) =
                    content.allocate_exact_size(vec2(14.0, 16.0), Sense::hover());
                paint_control(&content, rect.center(), icon, SECONDARY);
                response.on_hover_text(label);
            }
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
        "Включить микрофон"
    } else {
        "Выключить микрофон"
    });
    let audio_label = if app.voice_deafened {
        "Включить звук"
    } else {
        "Выключить звук"
    };
    let mut toggle_microphone = false;
    let mut toggle_audio = false;
    let mut settings_open = false;
    ui.horizontal(|ui| {
        let narrow = ui.available_width() < 204.0;
        ui.spacing_mut().item_spacing.x = if narrow { 3.0 } else { 6.0 };
        let response = user_avatar(ui, app, &session.user, if narrow { 26.0 } else { 32.0 });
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
            if app.socket_ready { ONLINE } else { SECONDARY },
        );
        let width = (ui.available_width() - 3.0 * (30.0 + ui.spacing().item_spacing.x)).max(0.0);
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
                SECONDARY,
            );
        }
        toggle_microphone = icon_control(
            ui,
            microphone_label,
            Control::Microphone(microphone_off),
            microphone_blocker.is_none(),
        )
        .clicked();
        toggle_audio = icon_control(
            ui,
            if connected {
                audio_label
            } else {
                "Управление звуком доступно в звонке"
            },
            Control::Headphones(app.voice_deafened),
            connected,
        )
        .clicked();
        settings_open =
            icon_control(ui, "Настройки пользователя", Control::Settings, true).clicked();
    });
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

#[derive(Clone, Copy)]
enum Control {
    Search,
    Reload,
    Settings,
    Call,
    Microphone(bool),
    Headphones(bool),
    Camera(bool),
    Screen,
    HangUp,
    Signal,
}

fn icon_control(ui: &mut Ui, label: &str, glyph: Control, enabled: bool) -> egui::Response {
    control_button(ui, label, glyph, enabled, None)
}

pub(crate) fn direct_call_button(ui: &mut Ui, enabled: bool) -> egui::Response {
    icon_control(ui, "Позвонить", Control::Call, enabled)
}

pub(crate) fn camera_control(
    ui: &mut Ui,
    label: &str,
    enabled: bool,
    active: bool,
) -> egui::Response {
    control_button(ui, label, Control::Camera(active), enabled, Some(active))
}

fn control_button(
    ui: &mut Ui,
    label: &str,
    glyph: Control,
    enabled: bool,
    tile_active: Option<bool>,
) -> egui::Response {
    let size = if tile_active.is_some() {
        vec2(ui.available_width(), 34.0)
    } else {
        vec2(30.0, 30.0)
    };
    let response = ui.add_enabled(enabled, Button::new("").min_size(size).frame(false));
    let hovered = response.hovered() || response.has_focus();
    if let Some(active) = tile_active {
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
    let base_color = if matches!(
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
        Control::Search => {
            ui.painter()
                .circle_stroke(center - vec2(2.0, 2.0), 4.5, stroke);
            line(vec2(1.5, 1.5), vec2(6.0, 6.0));
        }
        Control::Reload => {
            let points: Vec<_> = (0..=20)
                .map(|step| {
                    let angle = step as f32 / 20.0 * 5.0;
                    center + vec2(5.0 * angle.cos(), -5.0 * angle.sin())
                })
                .collect();
            ui.painter().add(egui::Shape::line(points, stroke));
            line(vec2(1.0, -5.0), vec2(6.0, -5.0));
            line(vec2(6.0, -5.0), vec2(6.0, -0.5));
        }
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
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 48.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0_f32, BORDER),
    );
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 8.0))),
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let id = ui.make_persistent_id("backspace-direct-search");
                let submit = ui.memory(|m| m.has_focus(id)) && plain_enter(ui);
                let edit = ui.add_sized(
                    [(ui.available_width() - 34.0).max(0.0), 29.0],
                    TextEdit::singleline(&mut app.direct.query)
                        .id(id)
                        .hint_text("Найти пользователя")
                        .margin(Margin::symmetric(8, 4)),
                );
                if edit.changed() {
                    app.direct.query_changed();
                }
                let enabled = !app.direct.searching && !app.direct.query.trim().is_empty();
                if (icon_control(ui, "Найти пользователя", Control::Search, enabled).clicked()
                    || submit)
                    && enabled
                {
                    app.search_direct();
                }
            });
        },
    );
}
fn direct_sidebar(ui: &mut Ui, app: &mut App) {
    if app.direct.searching {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Поиск пользователей…").color(SECONDARY));
        });
    } else if app.direct.searched && app.direct.results.is_empty() {
        ui.label(RichText::new("Пользователи не найдены").color(SECONDARY));
    }
    let mut open = None;
    for user in &app.direct.results {
        let name = format!("{} · @{}", display_name(user), user.username);
        let response = ui
            .push_id((&user.id, "direct-user"), |ui| {
                profile_row(ui, app, Some(user), &name, false, !app.direct.opening)
            })
            .inner;
        if response.clicked() {
            open = Some(user.id.clone());
        }
    }
    if let Some(user) = open {
        app.open_direct_chat(user);
    }
    if app.direct.opening {
        ui.label(RichText::new("Открываем диалог…").color(SECONDARY));
    }
    if let Some(error) = &app.direct.error {
        ui.label(RichText::new(error).color(DANGER));
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        section_label(ui, "ЛИЧНЫЕ СООБЩЕНИЯ");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if app.direct.loading {
                ui.spinner();
            } else if icon_control(ui, "Обновить список диалогов", Control::Reload, true).clicked()
            {
                app.load_direct_channels();
            }
        });
    });
    if !app.direct.loading && app.direct.channels.is_empty() {
        ui.label(RichText::new("Нет диалогов").color(SECONDARY));
    }
    let Some(session) = &app.session else {
        return;
    };
    let mut selected = None;
    for dialog in &app.direct.channels {
        let name = dialog.title(&session.user.id);
        let partner = dialog
            .members
            .iter()
            .find(|user| user.id != session.user.id);
        let active = app.selected_channel.as_deref() == Some(&dialog.id);
        let response = ui
            .push_id((&dialog.id, "direct-dialog"), |ui| {
                profile_row(ui, app, partner, &name, active, true)
            })
            .inner;
        if response.clicked() && !active {
            selected = Some(dialog.id.clone());
        }
    }
    if let Some(dialog) = selected {
        app.select_direct(dialog);
    }
}

fn profile_row(
    ui: &mut Ui,
    app: &App,
    profile: Option<&User>,
    title: &str,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let Some(profile) = profile else {
        return nav_item(ui, title, selected, enabled);
    };
    let (row, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), 36.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if selected || (enabled && response.hovered()) || response.has_focus() {
        ui.painter().rect_filled(row, 6, ELEVATED);
    }
    let mut content = ui.new_child(
        UiBuilder::new()
            .max_rect(row.shrink2(vec2(8.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    user_avatar(&mut content, app, profile, 28.0);
    content.add(
        egui::Label::new(RichText::new(title).color(if selected { TEXT } else { SECONDARY }))
            .truncate(),
    );
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, enabled, selected, title));
    response.on_hover_text(title)
}

fn voice_panel(ui: &mut Ui, app: &mut App) {
    let connected = app.voice_channel.is_some() && !app.voice_connecting;
    let calling = matches!(
        app.dm_call,
        dm_call::State::Outgoing { .. } | dm_call::State::Connecting { .. }
    );
    if connected || app.voice_connecting || calling {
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
                    "Голос подключён"
                } else if matches!(app.dm_call, dm_call::State::Outgoing { .. }) {
                    "Вызов…"
                } else {
                    "Подключение к звонку…"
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
            if open.on_hover_text("Открыть звонок").clicked() && app.voice_channel.is_some()
            {
                app.viewing_voice = true;
            }
            let label = if connected {
                "Отключиться от звонка"
            } else {
                "Отменить подключение"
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

    if connected {
        if app.microphone_starting() {
            ui.label(
                RichText::new("Микрофон запускается…")
                    .color(SECONDARY)
                    .size(12.0),
            );
        }
        if let Some(error) = &app.audio_error {
            ui.label(RichText::new(error).color(DANGER).size(12.0));
        }
        ui.columns(2, |columns| {
            app.camera_button(&mut columns[0]);
            screen_button(&mut columns[1], app);
        });
        if let Some(status) = &app.share_status {
            ui.label(RichText::new(status).color(DANGER).size(13.0));
        }

        if !app.viewing_voice && !app.video_offers.is_empty() {
            ui.separator();
            ui.label(RichText::new("Видео участников").size(12.0));
            let mut watch = None;
            ScrollArea::vertical()
                .id_salt("video-offers")
                .max_height(105.0)
                .show(ui, |ui| {
                    for offer in &app.video_offers {
                        let selected = app.watched_video.as_ref() == Some(&offer.target);
                        let kind = if offer.target.source == TrackSource::Camera {
                            "Камера"
                        } else {
                            "Экран"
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

fn screen_button(ui: &mut Ui, app: &mut App) {
    let (text, enabled) = match app.share_phase {
        SharePhase::Idle => ("Демонстрация экрана", app.can_share_screen(false)),
        SharePhase::Selecting => ("Отменить выбор", true),
        SharePhase::Starting => ("Отменить демонстрацию", true),
        SharePhase::Active => ("Остановить демонстрацию", true),
        SharePhase::Stopping => ("Демонстрация завершается…", false),
    };
    if control_button(
        ui,
        text,
        Control::Screen,
        enabled,
        Some(app.share_phase == SharePhase::Active),
    )
    .clicked()
    {
        if app.share_phase == SharePhase::Idle {
            app.open_share_menu()
        } else {
            app.stop_screen_share()
        }
    }
}

pub(crate) fn call_controls(ui: &mut Ui, app: &mut App) {
    let blocker = app.microphone_blocker();
    let label = blocker.unwrap_or(if app.voice_muted {
        "Включить микрофон"
    } else {
        "Выключить микрофон"
    });
    if icon_control(
        ui,
        label,
        Control::Microphone(app.voice_muted),
        blocker.is_none(),
    )
    .clicked()
    {
        app.toggle_voice_mute();
    }
    let label = if app.voice_deafened {
        "Включить звук"
    } else {
        "Выключить звук"
    };
    if icon_control(
        ui,
        label,
        Control::Headphones(app.voice_deafened),
        app.media_room.is_some(),
    )
    .clicked()
    {
        app.toggle_voice_deafen();
    }
    ui.allocate_ui(vec2(37.0, 34.0), |ui| app.camera_button(ui));
    ui.allocate_ui(vec2(37.0, 34.0), |ui| screen_button(ui, app));
    if icon_control(ui, "Отключиться", Control::HangUp, true).clicked() {
        app.leave_voice();
    }
}

pub(crate) fn voice_glyph(ui: &Ui, at: egui::Pos2) {
    paint_speaker(ui, at, SECONDARY);
}

pub(crate) fn voice_mute_glyph(ui: &Ui, at: egui::Pos2, color: Color32) {
    paint_control(ui, at, Control::Microphone(true), color);
}

fn section_label(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).size(12.0).color(SECONDARY).strong());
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
