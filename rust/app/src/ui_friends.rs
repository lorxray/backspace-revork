use eframe::egui::{
    self, Align, Align2, Button, Color32, Frame, Layout, Margin, Rect, RichText, ScrollArea, Sense,
    TextEdit, Ui, UiBuilder, vec2,
};

use crate::{
    App,
    api::User,
    social::{self, Change, Tab},
    ui::{DANGER, ONLINE, SECONDARY, TEXT, display_name, plain_enter, semibold, user_avatar},
    ui_roster::Presence,
    ui_style::{self, Icon},
};

const TABS: [(Tab, &str); 4] = [
    (Tab::Online, "В сети"),
    (Tab::All, "Все"),
    (Tab::Pending, "Ожидают"),
    (Tab::Add, "Добавить в друзья"),
];

pub(crate) fn header(ui: &mut Ui, app: &mut App) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(width, 48.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.label(RichText::new("Друзья").font(semibold(17.0)));
            let members = crate::ui::can_show_members(ui.ctx());
            let tab = &mut app.direct.social.tab;
            if width >= 550.0 {
                ui.separator();
                for (item, title) in TABS {
                    let selected = item == *tab;
                    let green = item == Tab::Add;
                    let fill = if green { ONLINE } else { ui_style::ELEVATED };
                    let color = if green {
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
                }
            } else {
                egui::ComboBox::from_id_salt("friends-tab")
                    .width((width - if members { 132.0 } else { 88.0 }).clamp(50.0, 168.0))
                    .selected_text(tab_title(*tab))
                    .show_ui(ui, |ui| {
                        for (item, title) in TABS {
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
    TABS.iter()
        .find(|(item, _)| *item == tab)
        .map_or("", |(_, title)| *title)
}

pub(crate) fn body(ui: &mut Ui, app: &mut App) {
    let mut open = None;
    let mut change = None;
    let mut retry = false;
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
                        retry = ui.button("Обновить").clicked();
                    }
                    if social.loading {
                        ui.spinner();
                    }
                    if social.tab == Tab::Add {
                        ui.label(RichText::new("Добавить в друзья").font(semibold(19.0)));
                        ui.label(
                            RichText::new("Введите имя пользователя или адрес имя@сервер")
                                .color(SECONDARY),
                        );
                        let id = ui.make_persistent_id("friend-handle");
                        let enter = ui.memory(|memory| memory.has_focus(id)) && plain_enter(ui);
                        ui.add(
                            TextEdit::singleline(&mut social.username)
                                .id(id)
                                .hint_text("Имя пользователя")
                                .desired_width(ui.available_width().min(440.0)),
                        );
                        let handle = social.username.trim();
                        let enabled = !social.busy && !handle.is_empty();
                        if (ui_style::primary(ui, "Отправить запрос", enabled).clicked() || enter)
                            && enabled
                        {
                            change = Some(Change::Send(handle.to_owned()));
                        }
                        if let Some(notice) = social.notice {
                            ui.label(RichText::new(notice).color(ONLINE));
                        }
                        return;
                    }
                    let social = &app.direct.social;
                    if social.tab == Tab::Pending {
                        section(
                            ui,
                            "Ожидают",
                            social.list.requests.len(),
                            "Нет ожидающих запросов",
                            social.loading,
                        );
                        for request in &social.list.requests {
                            let incoming = request.from_id != viewer;
                            let name = request.user.as_ref().map_or("Пользователь", display_name);
                            let subtitle = if incoming {
                                "Входящий запрос"
                            } else {
                                "Исходящий запрос"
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
                                            Some((Icon::Right, "Принять запрос"))
                                        } else {
                                            None
                                        },
                                        if incoming {
                                            "Отклонить запрос"
                                        } else {
                                            "Отозвать запрос"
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
                            tab_title(social.tab),
                            friends.len(),
                            if online {
                                "Сейчас никого нет в сети"
                            } else {
                                "Список друзей пока пуст"
                            },
                            social.loading,
                        );
                        for user in friends {
                            let profile = app.current_profile(user);
                            let subtitle = social::presence(user).label();
                            match ui
                                .push_id(&user.id, |ui| {
                                    row(
                                        ui,
                                        app,
                                        Some(user),
                                        display_name(profile),
                                        subtitle,
                                        Some((Icon::Chat, "Написать сообщение")),
                                        "Удалить из друзей",
                                    )
                                })
                                .inner
                            {
                                Some(RowButton::First) => open = Some(user.id.clone()),
                                Some(RowButton::Second) => {
                                    change = Some(Change::Remove(user.id.clone()))
                                }
                                None => {}
                            }
                        }
                    }
                });
        });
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
        RichText::new(format!("{title} — {count}"))
            .font(semibold(13.0))
            .color(SECONDARY),
    );
    ui.add_space(8.0);
    if count == 0 && !loading {
        ui.label(RichText::new(empty).color(SECONDARY));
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
    if first {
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
