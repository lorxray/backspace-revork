use crate::i18n::t;
use eframe::egui::{
    Align, Align2, Color32, FontId, Frame, Layout, Margin, Rect, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2,
};
use livekit::prelude::{ConnectionState, TrackSource};

use crate::{
    App,
    api::User,
    ui::{
        BORDER, DANGER, ELEVATED, ONLINE, SECONDARY, TEXT, can_show_members, display_name,
        initials, semibold, user_avatar,
    },
    ui_navigation,
    voice::VideoTarget,
};

const TILE: Color32 = Color32::from_rgb(29, 29, 39);

pub(crate) fn header(ui: &mut Ui, app: &mut App) {
    if app.voice_channel.is_none() {
        return;
    }
    let title = app.voice_title();
    let space_call = app.voice_is_space();
    let connected = app
        .media_room
        .as_ref()
        .is_some_and(|room| room.connection_state() == ConnectionState::Connected);
    let count = app
        .media_room
        .as_ref()
        .map_or(0, |room| room.remote_participants().len() + 1);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 48.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            let (icon, _) = ui.allocate_exact_size(vec2(18.0, 24.0), Sense::hover());
            ui_navigation::voice_glyph(ui, icon.center());
            let status = if connected {
                t("federation.connections.status.connected")
            } else {
                t("voice.status.connecting")
            };
            let roster = space_call && can_show_members(ui.ctx(), app) && !app.voice_chat_visible();
            let actions_width = if roster { 100.0 } else { 60.0 };
            let wide = ui.available_width() >= 360.0;
            let remaining =
                (ui.available_width() - actions_width - if wide { 125.0 } else { 0.0 }).max(40.0);
            let title_width = ui
                .painter()
                .layout_no_wrap(title.clone(), semibold(15.0), TEXT)
                .size()
                .x;
            ui.add_sized(
                [remaining.min(title_width + 3.0), 24.0],
                eframe::egui::Label::new(RichText::new(title).font(semibold(15.0))).truncate(),
            );
            if wide {
                ui.label(RichText::new(status).size(12.0).color(if connected {
                    ONLINE
                } else {
                    SECONDARY
                }));
            }
            if connected && ui.available_width() - actions_width >= 28.0 {
                let info = crate::i18n::count("spaces.main.voice.inCall", count);
                let info_width = ui
                    .painter()
                    .layout_no_wrap(info.clone(), FontId::proportional(12.), SECONDARY)
                    .size()
                    .x;
                let status = if ui.available_width() - actions_width >= info_width + 12.0 {
                    info
                } else {
                    count.to_string()
                };
                ui.label(RichText::new(status).size(12.0).color(SECONDARY))
                    .on_hover_text(t("native.callUsers"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .selectable_label(app.voice_chat_visible(), t("voice.chatPanel.title"))
                    .clicked()
                {
                    app.toggle_voice_chat();
                }
                if roster && crate::ui_chat::members_button(ui, app.preferences.members) {
                    app.preferences.members = !app.preferences.members;
                    app.save_preferences();
                }
            });
        },
    );
}

pub(crate) fn controls(ui: &mut Ui, app: &mut App) {
    let width = ui.available_width();
    let count = if width >= 330.0 {
        8
    } else if width >= 248.0 {
        6
    } else {
        5
    };
    let gap = if width >= 402.0 { 6.0 } else { 3.0 };
    let size = ((width - 22.0 - gap * (count - 1) as f32) / count as f32).clamp(26.0, 40.0);
    let total = size * count as f32 + gap * (count - 1) as f32 + 22.0;
    ui.add_space(5.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space((width - total).max(0.0) * 0.5);
        Frame::NONE
            .fill(Color32::from_rgb(18, 18, 25))
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(30)
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui_navigation::call_controls(ui, app, size, count);
            });
    });
    ui.add_space(18.0);
}

struct Participant {
    id: String,
    name: String,
    account: Option<User>,
    speaking: bool,
    muted: bool,
    offers: Vec<VideoTarget>,
}

fn profile(app: &App, channel: &str, id: &str) -> Option<User> {
    let session = app.session_for_space(channel);
    let user = session
        .map(|session| &session.user)
        .filter(|user| user.id == id)
        .or_else(|| {
            app.space_details
                .as_ref()
                .filter(|space| app.voice_space.as_ref() == Some(&space.id))
                .and_then(|space| space.members.iter().find(|member| member.user_id == id))
                .map(|member| &member.user.account)
        })
        .or_else(|| {
            app.direct
                .channels
                .iter()
                .find(|item| item.id == channel)
                .and_then(|item| {
                    item.members
                        .iter()
                        .find(|user| user.id == id || user.home_user_id.as_deref() == Some(id))
                })
        });
    user.map(|user| {
        let mut user = user.clone();
        user.delivered_by = session.map(|session| session.origin.clone());
        let mut displayed = app.current_profile(&user).clone();
        displayed.delivered_by = user.delivered_by;
        displayed
    })
}

pub(crate) fn participants(ui: &mut Ui, app: &mut App) {
    let Some(room) = app.media_room.as_ref() else {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.34).max(12.0));
            ui.spinner();
            ui.label(RichText::new(t("native.joining")).color(SECONDARY));
        });
        return;
    };
    let channel = app.voice_channel.as_deref().unwrap_or_default();
    let mut people = Vec::new();
    if let Some(session) = app.session_for_space(channel) {
        let mut user = session.user.clone();
        user.delivered_by = Some(session.origin.clone());
        people.push(Participant {
            id: user.id.clone(),
            name: format!("{} {}", display_name(&user), t("voice.badges.you")),
            account: Some(user),
            speaking: app.microphone_speaking(),
            muted: app.voice_muted,
            offers: Vec::new(),
        });
    }
    let mut remotes = room.remote_participants().into_values().collect::<Vec<_>>();
    remotes.sort_by_key(|participant| participant.identity().to_string());
    for participant in remotes {
        let identity = participant.identity();
        let (id, fallback) = identity
            .as_str()
            .split_once(':')
            .unwrap_or((identity.as_str(), ""));
        let account = profile(app, channel, id);
        let name = account.as_ref().map_or_else(
            || {
                let name = participant.name();
                if name.is_empty() {
                    if fallback.is_empty() {
                        t("native.member").into()
                    } else {
                        fallback.to_owned()
                    }
                } else {
                    name
                }
            },
            |user| display_name(user).to_owned(),
        );
        let roster_id = account.as_ref().map_or(id, |user| user.id.as_str());
        people.push(Participant {
            id: identity.to_string(),
            name,
            speaking: participant.is_speaking() && !app.voice_deafened,
            muted: app.voice_roster.status_for(channel, roster_id).is_muted,
            account,
            offers: app
                .video_offers
                .iter()
                .filter(|offer| offer.target.identity == identity.as_str())
                .map(|offer| offer.target.clone())
                .collect(),
        });
    }
    let mut watch = None;
    let viewport_height = ui.available_height();
    ScrollArea::vertical()
        .id_salt("voice-participants")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let available = ui.available_width();
            let gap = 8.0;
            let mut layout = (1, 0.0);
            for columns in 1..=people.len().clamp(1, 4) {
                let rows = people.len().div_ceil(columns).max(1);
                let by_width = (available - 24.0 - gap * (columns - 1) as f32) / columns as f32;
                let by_height = (viewport_height - 24.0 - gap * (rows - 1) as f32) / rows as f32;
                let width = by_width.min(by_height * 16.0 / 9.0);
                if width > layout.1 {
                    layout = (columns, width);
                }
            }
            let (columns, width) = (layout.0, layout.1.clamp(90.0, 560.0));
            let rows = people.len().div_ceil(columns);
            let occupied = rows as f32 * (width * 0.56 + gap);
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            ui.add_space(((viewport_height - occupied) * 0.5).max(8.0));
            for row in people.chunks(columns) {
                ui.horizontal(|ui| {
                    let inset =
                        ((available - (width + gap) * row.len() as f32 + gap) * 0.5 - gap).max(0.0);
                    ui.add_space(inset);
                    for person in row {
                        let selected = ui
                            .push_id(&person.id, |ui| tile(ui, app, person, width))
                            .inner;
                        if selected.is_some() {
                            watch = selected;
                        }
                    }
                });
            }
        });
    if let Some(target) = watch {
        app.watch_video(Some(target));
    }
}

fn tile(ui: &mut Ui, app: &App, person: &Participant, width: f32) -> Option<VideoTarget> {
    let stream = person
        .offers
        .iter()
        .find(|offer| offer.source == TrackSource::Screenshare);
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, (width * 0.56).max(88.0)),
        if stream.is_some() {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let fill = if person.offers.is_empty() {
        TILE
    } else {
        ELEVATED
    };
    ui.painter().rect_filled(rect, 12, fill);
    if person.speaking {
        ui.painter()
            .rect_stroke(rect, 12, Stroke::new(1.5_f32, ONLINE), StrokeKind::Inside);
    }
    if let Some(stream) = stream {
        response.widget_info(|| {
            eframe::egui::WidgetInfo::labeled(
                eframe::egui::WidgetType::Button,
                true,
                format!("{} · {}", t("voice.stream.watch"), person.name),
            )
        });
        let callout =
            Rect::from_center_size(rect.center(), vec2(rect.width().min(172.0) - 10.0, 36.0));
        ui.painter().rect_filled(
            callout,
            9,
            if response.hovered() || response.has_focus() {
                crate::ui::ACCENT
            } else {
                crate::ui_style::CARD
            },
        );
        ui.painter().with_clip_rect(callout).text(
            callout.center(),
            Align2::CENTER_CENTER,
            if callout.width() < 110.0 {
                t("voice.stream.watchShort")
            } else {
                t("native.watch")
            },
            semibold(13.0),
            TEXT,
        );
        let live = Rect::from_min_size(rect.min + vec2(10.0, 8.0), vec2(43.0, 20.0));
        ui.painter().rect_filled(live, 6, DANGER);
        ui.painter().text(
            live.center(),
            Align2::CENTER_CENTER,
            "LIVE",
            semibold(11.0),
            crate::ui_style::PANEL,
        );
        let label = Rect::from_min_max(
            pos2(rect.left() + 10.0, rect.bottom() - 27.0),
            rect.max - vec2(10.0, 3.0),
        );
        ui.painter().with_clip_rect(label).text(
            label.left_center(),
            Align2::LEFT_CENTER,
            &person.name,
            semibold(13.0),
            TEXT,
        );
        if let Some(camera) = person
            .offers
            .iter()
            .find(|offer| offer.source == TrackSource::Camera)
        {
            let bounds =
                Rect::from_center_size(rect.right_top() + vec2(-37.0, 16.0), vec2(56.0, 22.0));
            let camera_button = ui.interact(bounds, response.id.with("camera"), Sense::click());
            ui.painter().rect_filled(
                bounds,
                5,
                if camera_button.hovered() {
                    crate::ui_style::CARD
                } else {
                    TILE
                },
            );
            ui.painter().text(
                bounds.center(),
                Align2::CENTER_CENTER,
                t("voice.connectionInfo.source.camera"),
                semibold(11.0),
                TEXT,
            );
            camera_button.widget_info(|| {
                eframe::egui::WidgetInfo::labeled(
                    eframe::egui::WidgetType::Button,
                    true,
                    t("voice.connectionInfo.source.camera"),
                )
            });
            if camera_button.clicked() {
                return Some(camera.clone());
            }
        }
        return response.clicked().then(|| stream.clone());
    }
    let size = (rect.height() * 0.37).clamp(30.0, 58.0);
    let icon = Rect::from_center_size(rect.center() - vec2(0.0, 3.0), vec2(size, size));
    let mut avatar = ui.new_child(UiBuilder::new().max_rect(icon));
    if let Some(user) = &person.account {
        user_avatar(&mut avatar, app, user, size);
    } else {
        crate::ui::gradient_avatar(
            ui,
            icon,
            (size * 0.5) as u8,
            initials(&person.name),
            [ELEVATED, SECONDARY],
        );
    }
    if person.speaking {
        ui.painter().circle_stroke(
            icon.center(),
            size * 0.5 + 1.0,
            Stroke::new(2.0_f32, ONLINE),
        );
    }
    let label = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.bottom() - 28.0),
        rect.right_bottom() - vec2(if person.muted { 30.0 } else { 10.0 }, 5.0),
    );
    ui.painter().with_clip_rect(label).text(
        label.left_center(),
        Align2::LEFT_CENTER,
        &person.name,
        semibold(13.0),
        TEXT,
    );
    if person.muted {
        ui_navigation::voice_mute_glyph(ui, pos2(rect.right() - 16.0, label.center().y), DANGER);
    }
    let mut selection = None;
    if !person.offers.is_empty() {
        let controls = Rect::from_min_max(
            rect.left_top() + vec2(8.0, 5.0),
            rect.right_top() + vec2(-8.0, 31.0),
        );
        let mut tools = ui.new_child(
            UiBuilder::new()
                .max_rect(controls)
                .layout(Layout::left_to_right(Align::Center)),
        );
        for offer in &person.offers {
            let name = if offer.source == TrackSource::Camera {
                t("voice.connectionInfo.source.camera")
            } else {
                t("voice.connectionInfo.source.screen")
            };
            if tools
                .small_button(RichText::new(name).font(FontId::proportional(11.0)))
                .clicked()
            {
                selection = Some(offer.clone());
            }
        }
    }
    selection
}
