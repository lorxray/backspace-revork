use eframe::egui::{
    self, Align, Align2, Button, Context, Frame, Id, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2,
};

use crate::{
    App,
    ui::{ACCENT, DANGER, SECONDARY, TEXT, display_name, semibold, user_avatar},
    ui_audio_devices::Scope,
    ui_style::{self, Icon},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Account,
    Appearance,
    Voice,
    Desktop,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Account => "Моя учётная запись",
            Self::Appearance => "Внешний вид",
            Self::Voice => "Голос",
            Self::Desktop => "Приложение",
        }
    }
}

pub(crate) fn render(ctx: &Context, app: &mut App) {
    let Some(current) = app.settings_page else {
        return;
    };
    let available = ctx.content_rect().size();
    let width = (available.x - 68.0).clamp(240.0, 800.0);
    let height = (available.y - 66.0).clamp(174.0, 560.0);
    let tabs = [Page::Account, Page::Appearance, Page::Voice, Page::Desktop];
    let mut chosen = current;
    let mut logout = false;
    let mut close = false;
    let previous = app.preferences.clone();
    let dialog = egui::Modal::new(Id::new("native-user-settings"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(10.0, 9.0);
            let top = ui.cursor().min.y;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Настройки пользователя").font(semibold(19.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui_style::icon_button(ui, Icon::Close, "Закрыть", [29.0, 29.0], true)
                        .clicked();
                });
            });
            ui_style::rule(ui);
            ui.add_space(5.0);
            if width >= 570.0 {
                let remaining = (height - (ui.cursor().min.y - top)).max(60.0);
                let navigation_width = 180.0;
                let page_width = width - navigation_width - ui.spacing().item_spacing.x;
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(navigation_width, remaining),
                        Layout::top_down(Align::Min),
                        |ui| {
                            Frame::NONE
                                .fill(ui_style::CARD)
                                .corner_radius(8)
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_width(164.0);
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    for page in tabs {
                                        if page_button(ui, page, current == page) {
                                            chosen = page;
                                        }
                                    }
                                });
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(page_width, remaining),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(page_width);
                            content(ui, app, chosen, remaining, &mut logout);
                        },
                    );
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    for page in tabs {
                        if ui_style::tab(ui, page.title(), current == page).clicked() {
                            chosen = page;
                        }
                    }
                });
                let remaining = (height - (ui.cursor().min.y - top)).max(60.0);
                content(ui, app, chosen, remaining, &mut logout);
            }
        });
    if app.preferences != previous {
        ctx.set_zoom_factor(f32::from(app.preferences.zoom) / 100.0);
        app.save_preferences();
        if previous.remember != app.preferences.remember {
            app.update_remember_session();
        }
    }
    if logout {
        app.logout();
    } else if close || dialog.should_close() {
        app.settings_page = None;
    } else {
        if current != chosen && chosen == Page::Voice {
            app.open_audio_devices();
        }
        app.settings_page = Some(chosen);
    }
}

fn page_button(ui: &mut Ui, page: Page, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, 6, ui_style::ELEVATED);
    }
    if selected {
        let marker = Rect::from_center_size(rect.left_center() + vec2(3.0, 0.0), vec2(2.0, 16.0));
        ui.painter().rect_filled(marker, 1, ACCENT);
    }
    ui.painter().text(
        rect.left_center() + vec2(11.0, 0.0),
        Align2::LEFT_CENTER,
        page.title(),
        semibold(13.0),
        if selected { TEXT } else { SECONDARY },
    );
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, selected, page.title()));
    response.clicked()
}

fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(ui_style::CARD)
        .stroke(Stroke::new(1.0_f32, ui_style::BORDER))
        .corner_radius(9)
        .inner_margin(Margin::symmetric(15, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 9.0;
            body(ui);
        });
}

fn card_title(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).font(semibold(15.0)));
}

fn content(ui: &mut Ui, app: &mut App, page: Page, height: f32, logout: &mut bool) {
    ScrollArea::vertical()
        .id_salt(("settings-page", page as u8))
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(page.title()).font(semibold(22.0)));
            ui.add_space(4.0);
            match page {
                Page::Account => {
                    if let Some(session) = &app.session {
                        let user = app.current_profile(&session.user);
                        card(ui, |ui| {
                            ui.horizontal(|ui| {
                                user_avatar(ui, app, user, 52.0);
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(display_name(user)).font(semibold(16.0)),
                                    );
                                    ui.label(
                                        RichText::new(format!("@{}", user.username))
                                            .color(SECONDARY),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(session.origin.as_str()).color(SECONDARY),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(session.origin.as_str());
                                });
                            });
                        });
                    }
                    card(ui, |ui| crate::account::profile_editor(ui, app));
                    card(ui, |ui| {
                        card_title(ui, "Вход");
                        ui.checkbox(&mut app.preferences.remember, "Запоминать вход на этом ПК");
                        ui_style::rule(ui);
                        *logout = ui
                            .add(
                                Button::new(RichText::new("Выйти из аккаунта").color(DANGER))
                                    .frame(false),
                            )
                            .clicked();
                    });
                }
                Page::Appearance => {
                    card(ui, |ui| {
                        card_title(ui, "Масштаб интерфейса");
                        ui.horizontal_wrapped(|ui| {
                            for zoom in [75, 90, 100, 110, 125, 150] {
                                if ui_style::tab(
                                    ui,
                                    &format!("{zoom}%"),
                                    app.preferences.zoom == zoom,
                                )
                                .clicked()
                                {
                                    app.preferences.zoom = zoom;
                                }
                            }
                        });
                    });
                    card(ui, |ui| {
                        card_title(ui, "Оформление");
                        ui.checkbox(
                            &mut app.preferences.compact,
                            "Компактный список каналов и сообщений",
                        );
                        ui.checkbox(&mut app.preferences.members, "Показывать список участников");
                        ui.checkbox(&mut app.preferences.animate, "Воспроизводить анимацию GIF");
                    });
                }
                Page::Desktop => card(ui, |ui| crate::desktop::render(ui, app)),
                Page::Voice => {
                    card(ui, |ui| app.audio_settings(ui, Scope::All));
                    card(ui, |ui| {
                        card_title(ui, "Звуки Backspace");
                        ui.horizontal(|ui| {
                            ui.label("Громкость");
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!("{}%", app.preferences.sound_effects))
                                        .color(SECONDARY),
                                );
                            });
                        });
                        ui_style::percent_slider(ui, &mut app.preferences.sound_effects, 200);
                        ui.checkbox(
                            &mut app.preferences.all_message_sounds,
                            "Звук для всех новых сообщений",
                        );
                        if ui_style::tab(ui, "Проверить звук", false).clicked() {
                            app.play_sound(crate::sounds::Cue::Message);
                        }
                    });
                }
            }
            if let Some(error) = &app.settings_error {
                ui.label(RichText::new(error).color(DANGER));
            }
        });
}
