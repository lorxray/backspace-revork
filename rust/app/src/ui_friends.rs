use eframe::egui::{
    self, Align, Align2, Button, Color32, Frame, Layout, Margin, Rect, RichText, ScrollArea, Sense,
    Ui, UiBuilder, vec2,
};

use crate::{
    App,
    api::User,
    i18n::t,
    social::{self, Change, Tab},
    ui::{DANGER, ONLINE, SECONDARY, TEXT, display_name, semibold, user_avatar},
    ui_roster::Presence,
    ui_style::{self, Icon},
};

fn tabs() -> [(Tab, &'static str); 4] {
    [
        (Tab::Online, t("common.states.online")),
        (Tab::All, t("social.tabs.all")),
        (Tab::Pending, t("social.tabs.pending")),
        (Tab::Add, t("social.tabs.add")),
    ]
}

pub(crate) fn header(ui: &mut Ui, app: &mut App) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(width, 48.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            if width > 365.0 {
                let (r, _) = ui.allocate_exact_size(vec2(22.0, 24.0), Sense::hover());
                ui.painter()
                    .circle_filled(r.center() - vec2(0.0, 4.0), 4.0, ui_style::MUTED);
                ui.painter().rect_filled(
                    Rect::from_center_size(r.center() + vec2(0.0, 5.0), vec2(16.0, 6.0)),
                    3,
                    ui_style::MUTED,
                );
            }
            ui.label(RichText::new(t("common.labels.friends")).font(semibold(16.0)));
            let incoming = app.social_session().map_or(0, |s| {
                app.direct
                    .social
                    .list
                    .requests
                    .iter()
                    .filter(|r| r.from_id != s.user.id)
                    .count()
            });
            let members = crate::ui::can_show_members(ui.ctx(), app);
            let tab = &mut app.direct.social.tab;
            let needed = tabs()
                .iter()
                .map(|(_, label)| {
                    ui.painter()
                        .layout_no_wrap((*label).to_owned(), semibold(14.0), TEXT)
                        .size()
                        .x
                        + 25.0
                })
                .sum::<f32>()
                + if incoming > 0 { 86.0 } else { 60.0 };
            if ui.available_width() >= needed {
                ui.separator();
                for (item, title) in tabs() {
                    let selected = item == *tab;
                    let green = item == Tab::Add;
                    let fill = if green && selected {
                        Color32::TRANSPARENT
                    } else if green {
                        ONLINE
                    } else {
                        ui_style::ELEVATED
                    };
                    let color = if green && selected {
                        ONLINE
                    } else if green {
                        Color32::from_rgb(21, 38, 31)
                    } else if selected {
                        TEXT
                    } else {
                        SECONDARY
                    };
                    if ui
                        .add(
                            Button::new(RichText::new(title).font(semibold(14.0)).color(color))
                                .fill(fill)
                                .stroke(egui::Stroke::NONE)
                                .frame_when_inactive(green || selected)
                                .corner_radius(5)
                                .min_size(vec2(0.0, 28.0)),
                        )
                        .clicked()
                    {
                        *tab = item;
                    }
                    if item == Tab::Pending && incoming > 0 {
                        let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 9.0, DANGER);
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            incoming.min(99),
                            semibold(10.0),
                            ui_style::PANEL,
                        );
                    }
                }
            } else {
                egui::ComboBox::from_id_salt("friends-tab")
                    .width((width - if members { 132.0 } else { 88.0 }).clamp(50.0, 168.0))
                    .selected_text(tab_title(*tab))
                    .show_ui(ui, |ui| {
                        for (item, title) in tabs() {
                            ui.selectable_value(tab, item, title);
                        }
                    });
            }
            if members {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui_chat::members_button(ui, app.preferences.members) {
                        app.preferences.members = !app.preferences.members;
                        app.save_preferences();
                    }
                });
            }
        },
    );
}

fn tab_title(tab: Tab) -> &'static str {
    tabs()
        .iter()
        .find(|(item, _)| *item == tab)
        .map_or("", |(_, title)| *title)
}

pub(crate) fn body(ui: &mut Ui, app: &mut App) {
    let mut open = None;
    let mut change = None;
    let mut retry = false;
    let mut remove = None;
    let Some(viewer) = app.social_session().map(|session| session.user.id.clone()) else {
        ui.label("Подключитесь к домашнему серверу, чтобы управлять друзьями.");
        return;
    };
    ScrollArea::vertical()
        .id_salt("friends-home")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(22, 15))
                .show(ui, |ui| {
                    let social = &mut app.direct.social;
                    if let Some(error) = &social.error {
                        ui.label(RichText::new(error).color(DANGER));
                        retry = ui.button(t("common.actions.refresh")).clicked();
                    }
                    if social.loading {
                        ui.spinner();
                    }
                    if social.tab == Tab::Add {
                        change = crate::people::render(ui, app);
                        return;
                    }
                    let social = &app.direct.social;
                    if social.tab == Tab::Pending {
                        section(
                            ui,
                            t("social.sections.pending"),
                            social.list.requests.len(),
                            t("social.empty.pending"),
                            social.loading,
                        );
                        for request in &social.list.requests {
                            let incoming = request.from_id != viewer;
                            let name = request.user.as_ref().map_or(t("native.user"), display_name);
                            let subtitle = if incoming {
                                t("social.request.incoming")
                            } else {
                                t("social.request.outgoing")
                            };
                            if let Some(button) = ui
                                .push_id(&request.id, |ui| {
                                    row(
                                        ui,
                                        app,
                                        request.user.as_ref(),
                                        name,
                                        subtitle,
                                        if incoming {
                                            Some((Icon::Right, t("common.actions.accept")))
                                        } else {
                                            None
                                        },
                                        if incoming {
                                            t("common.actions.decline")
                                        } else {
                                            t("social.request.cancel")
                                        },
                                    )
                                })
                                .inner
                            {
                                change = Some(if incoming {
                                    Change::Respond {
                                        id: request.id.clone(),
                                        accept: button == RowButton::First,
                                    }
                                } else {
                                    Change::Cancel(request.id.clone())
                                });
                            }
                        }
                    } else {
                        let online = social.tab == Tab::Online;
                        let friends: Vec<_> = social
                            .list
                            .friends
                            .iter()
                            .filter(|user| !online || social::presence(user) != Presence::Offline)
                            .collect();
                        section(
                            ui,
                            t(if online {
                                "social.sections.online"
                            } else {
                                "social.sections.all"
                            }),
                            friends.len(),
                            if online {
                                t("social.empty.online")
                            } else {
                                t("social.empty.all")
                            },
                            social.loading,
                        );
                        for user in friends {
                            let profile = app.current_profile(user);
                            let subtitle = if social::presence(user) != Presence::Offline {
                                profile
                                    .custom_status
                                    .as_deref()
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or_else(|| social::presence(user).label())
                            } else {
                                social::presence(user).label()
                            };
                            match ui
                                .push_id(&user.id, |ui| {
                                    row(
                                        ui,
                                        app,
                                        Some(user),
                                        display_name(profile),
                                        subtitle,
                                        Some((Icon::Chat, t("social.profile.sendMessage"))),
                                        t("social.friend.remove"),
                                    )
                                })
                                .inner
                            {
                                Some(RowButton::First) => open = Some(user.id.clone()),
                                Some(RowButton::Second) => remove = Some(user.id.clone()),
                                None => {}
                            }
                        }
                    }
                });
        });
    if let Some(id) = remove {
        app.direct.social.pending_removal = Some(id);
    }
    if retry {
        app.load_social();
    }
    if let Some(user) = open {
        app.open_direct_chat(user);
    }
    if let Some(change) = change {
        app.change_social(change);
    }
}

fn section(ui: &mut Ui, title: &str, count: usize, empty: &str, loading: bool) {
    ui.label(
        RichText::new(title.replace("{{n}}", &count.to_string()))
            .font(semibold(12.0))
            .color(ui_style::MUTED),
    );
    ui.add_space(8.0);
    if count == 0 && !loading {
        let sleep = title == t("social.sections.pending");
        let height = ui.clip_rect().height();
        ui.vertical_centered(|ui| {
            ui.add_space(((height - 210.0) * 0.46).max(0.0));
            mascot(ui, if sleep { 100.0 } else { 128.0 }, sleep);
            ui.add_space(12.0);
            ui.label(RichText::new(empty).size(14.0).color(ui_style::MUTED));
        });
    }
}

#[derive(PartialEq, Eq)]
enum RowButton {
    First,
    Second,
}

fn row(
    ui: &mut Ui,
    app: &App,
    profile: Option<&User>,
    title: &str,
    subtitle: &str,
    first: Option<(Icon, &str)>,
    second: &str,
) -> Option<RowButton> {
    let enabled = !app.direct.social.busy;
    ui_style::rule(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::hover());
    let mut avatar = ui.new_child(UiBuilder::new().max_rect(Rect::from_center_size(
        rect.left_center() + vec2(23.0, 0.0),
        vec2(36.0, 36.0),
    )));
    if let Some(profile) = profile {
        let avatar = user_avatar(&mut avatar, app, profile, 36.0).rect;
        let dot = avatar.right_bottom() - vec2(3.0, 4.0);
        ui.painter().circle_filled(dot, 6.0, ui_style::PANEL);
        ui.painter()
            .circle_filled(dot, 3.5, social::presence(profile).color());
    }
    let actions_width = if first.is_some() { 78.0 } else { 42.0 };
    let labels = Rect::from_min_max(
        rect.left_top() + vec2(53.0, 0.0),
        rect.right_bottom() - vec2(actions_width + 10.0, 0.0),
    );
    let can_open = enabled && matches!(first, Some((Icon::Chat, _)));
    let body = ui.interact(
        Rect::from_min_max(rect.min, labels.max),
        ui.id().with("friend"),
        if can_open {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if can_open && body.hovered() {
        ui.painter()
            .rect_filled(rect, 6, Color32::from_white_alpha(12));
    }
    let painter = ui.painter().with_clip_rect(labels);
    let title = painter.layout_no_wrap(title.to_owned(), semibold(15.0), TEXT);
    painter.galley(labels.left_center() - vec2(0.0, 18.0), title.clone(), TEXT);
    if let Some(profile) = profile {
        painter.text(
            labels.left_center() + vec2(title.size().x + 7.0, -10.0),
            Align2::LEFT_CENTER,
            format!("@{}", profile.username),
            egui::FontId::proportional(12.0),
            ui_style::MUTED,
        );
    }
    painter.text(
        labels.left_center() + vec2(0.0, 10.0),
        Align2::LEFT_CENTER,
        subtitle,
        egui::FontId::proportional(12.0),
        SECONDARY,
    );
    let area = Rect::from_min_size(
        rect.right_center() - vec2(actions_width, 16.0),
        vec2(actions_width, 32.0),
    );
    let mut buttons = ui.new_child(
        UiBuilder::new()
            .max_rect(area)
            .layout(Layout::left_to_right(Align::Center)),
    );
    buttons.spacing_mut().item_spacing.x = 5.0;
    let first = first.is_some_and(|(icon, label)| round_button(&mut buttons, icon, label, enabled));
    let second = round_button(&mut buttons, Icon::Close, second, enabled);
    if first || (can_open && body.clicked()) {
        Some(RowButton::First)
    } else if second {
        Some(RowButton::Second)
    } else {
        None
    }
}

fn round_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> bool {
    let response = ui.add_enabled(
        enabled,
        Button::new("").min_size(vec2(34.0, 32.0)).frame(false),
    );
    let hovered = response.hovered() || response.has_focus();
    ui.painter().circle_filled(
        response.rect.center(),
        16.0,
        if hovered {
            ui_style::ELEVATED
        } else {
            ui_style::PANEL
        },
    );
    ui_style::paint_icon(
        ui,
        response.rect.center(),
        icon,
        if hovered { TEXT } else { SECONDARY },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    response.on_hover_text(label).clicked()
}

pub(crate) fn confirm_removal(ctx: &egui::Context, app: &mut App) {
    let Some(id) = app.direct.social.pending_removal.clone() else {
        return;
    };
    let Some(user) = app.direct.social.list.friends.iter().find(|f| f.id == id) else {
        app.direct.social.pending_removal = None;
        return;
    };
    let mut remove = false;
    let mut cancel = false;
    let modal = egui::Modal::new(egui::Id::new("confirm-unfriend"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.0).clamp(170.0, 400.0));
            ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 60.0).max(72.0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 14.0;
                    ui.label(RichText::new(t("social.removeFriend.title")).font(semibold(18.0)));
                    ui.label(
                        t("social.removeFriend.description")
                            .replace("{{name}}", display_name(user)),
                    );
                    ui.horizontal_wrapped(|ui| {
                        cancel = ui.button(t("common.actions.cancel")).clicked();
                        remove = ui
                            .add_enabled(
                                !app.direct.social.busy,
                                Button::new(
                                    RichText::new(t("social.removeFriend.title")).color(DANGER),
                                ),
                            )
                            .clicked();
                    });
                });
        });
    if cancel || remove || modal.should_close() {
        app.direct.social.pending_removal = None;
        if remove {
            app.change_social(Change::Remove(id));
        }
    }
}

/// Native rendering of the idle and sleeping Backspace empty states.
pub(crate) fn mascot(ui: &mut Ui, side: f32, sleep: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    if !ui.is_rect_visible(r) {
        return;
    }
    let s = side / 200.0;
    let (light, dark, rx, ry) = if sleep {
        (
            Color32::from_rgb(221, 212, 240),
            Color32::from_rgb(168, 152, 204),
            75.0,
            42.0,
        )
    } else {
        (
            Color32::from_rgb(200, 240, 222),
            Color32::from_rgb(109, 191, 150),
            66.0,
            68.0,
        )
    };
    let c = r.center() + vec2(0.0, if sleep { 12.0 } else { -4.0 }) * s;
    let ink = Color32::from_rgb(26, 26, 35);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(c - vec2(rx * 0.25, ry * 0.35) * s, light);
    for step in 0..=48 {
        let angle = std::f32::consts::TAU * step as f32 / 48.0;
        mesh.colored_vertex(c + vec2(rx * angle.cos(), ry * angle.sin()) * s, dark);
        if step != 0 {
            mesh.add_triangle(0, step, step + 1);
        }
    }
    ui.painter().add(mesh);
    let line = egui::Stroke::new(4.0 * s, ink);
    for x in [-1.0, 1.0] {
        let eye = c + vec2(x * 19.0, -6.0) * s;
        if sleep {
            ui.painter().add(egui::Shape::line(
                vec![
                    eye + vec2(-7.0, 2.0) * s,
                    eye - vec2(0.0, 3.0) * s,
                    eye + vec2(7.0, 2.0) * s,
                ],
                line,
            ));
        } else {
            ui.painter().circle_filled(eye, 11.0 * s, ink);
            ui.painter()
                .circle_filled(eye - vec2(3.0, 4.0) * s, 3.5 * s, Color32::WHITE);
        }
        ui.painter().add(egui::Shape::ellipse_filled(
            c + vec2(x * 35.0, 9.0) * s,
            vec2(8.0, 4.0) * s,
            Color32::from_rgba_unmultiplied(245, 165, 184, 100),
        ));
    }
    ui.painter().add(egui::Shape::line(
        vec![
            c + vec2(-5.0, 7.0) * s,
            c + vec2(0.0, 10.0) * s,
            c + vec2(5.0, 7.0) * s,
        ],
        line,
    ));
    ui.painter().add(egui::Shape::ellipse_filled(
        r.center() + vec2(0.0, if sleep { 61.0 } else { 88.0 }) * s,
        vec2(32.0, 6.0) * s,
        dark.gamma_multiply(0.12),
    ));
}
