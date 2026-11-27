use eframe::egui::{
    self, Button, Context, Frame, Id, Layout, Margin, RichText, ScrollArea, Stroke, Ui, vec2,
};

use crate::{
    App,
    ui::{BORDER, DANGER, ELEVATED, SECONDARY, SIDEBAR, display_name, user_avatar},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Account,
    Appearance,
    Voice,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Account => "Моя учётная запись",
            Self::Appearance => "Внешний вид",
            Self::Voice => "Голос",
        }
    }
}

pub(crate) fn render(ctx: &Context, app: &mut App) {
    let Some(current) = app.settings_page else {
        return;
    };
    let available = ctx.content_rect().size();
    let width = (available.x - 40.0).clamp(300.0, 780.0);
    let height = (available.y - 48.0).clamp(220.0, 540.0);
    let tabs = [Page::Account, Page::Appearance, Page::Voice];
    let mut chosen = current;
    let mut logout = false;
    let mut close = false;
    let previous = app.preferences.clone();
    let dialog = egui::Modal::new(Id::new("native-user-settings")).show(ctx, |ui| {
        ui.set_width(width);
        ui.horizontal(|ui| {
            ui.heading("Настройки пользователя");
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.button("Закрыть").clicked();
            });
        });
        ui.add_space(8.0);
        if width >= 600.0 {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(174.0, height - 60.0),
                    Layout::top_down(egui::Align::Min),
                    |ui| {
                        Frame::NONE
                            .fill(SIDEBAR)
                            .corner_radius(8)
                            .inner_margin(Margin::same(8))
                            .show(ui, |ui| {
                                ui.set_width(158.0);
                                for page in tabs {
                                    if ui
                                        .add(
                                            Button::selectable(current == page, page.title())
                                                .min_size(vec2(ui.available_width(), 32.0)),
                                        )
                                        .clicked()
                                    {
                                        chosen = page;
                                    }
                                }
                            });
                    },
                );
                content(ui, app, chosen, height - 60.0, &mut logout);
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                for page in tabs {
                    if ui.selectable_label(current == page, page.title()).clicked() {
                        chosen = page;
                    }
                }
            });
            ui.add_space(8.0);
            content(ui, app, chosen, height - 105.0, &mut logout);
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

fn content(ui: &mut Ui, app: &mut App, page: Page, height: f32, logout: &mut bool) {
    ScrollArea::vertical()
        .id_salt(("settings-page", page as u8))
        .max_height(height)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.heading(page.title());
            ui.add_space(12.0);
            match page {
                Page::Account => {
                    if let Some(session) = &app.session {
                        let user = app.current_profile(&session.user);
                        Frame::NONE
                            .fill(ELEVATED)
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .corner_radius(10)
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    user_avatar(ui, app, user, 52.0);
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new(display_name(user)).strong());
                                        ui.label(
                                            RichText::new(format!("@{}", user.username))
                                                .color(SECONDARY),
                                        );
                                        ui.label(
                                            RichText::new(session.origin.as_str()).color(SECONDARY),
                                        );
                                    });
                                });
                            });
                    }
                    ui.add_space(10.0);
                    ui.checkbox(&mut app.preferences.remember, "Запоминать вход на этом ПК");
                    ui.add_space(10.0);
                    *logout = ui
                        .button(RichText::new("Выйти из аккаунта").color(DANGER))
                        .clicked();
                }
                Page::Appearance => {
                    ui.label(
                        RichText::new(format!("Масштаб интерфейса · {}%", app.preferences.zoom))
                            .strong(),
                    );
                    ui.horizontal_wrapped(|ui| {
                        for zoom in [75, 90, 100, 110, 125, 150] {
                            if ui
                                .selectable_label(app.preferences.zoom == zoom, format!("{zoom}%"))
                                .clicked()
                            {
                                app.preferences.zoom = zoom;
                            }
                        }
                    });
                    ui.add_space(8.0);
                    ui.checkbox(
                        &mut app.preferences.compact,
                        "Компактный список каналов и сообщений",
                    );
                    ui.checkbox(&mut app.preferences.members, "Показывать список участников");
                    ui.checkbox(&mut app.preferences.animate, "Воспроизводить анимацию GIF");
                }
                Page::Voice => {
                    app.audio_settings(ui);
                    ui.add_space(13.0);
                    ui.label(RichText::new("Звуки Backspace").strong());
                    ui.add(
                        egui::Slider::new(&mut app.preferences.sound_effects, 0..=200)
                            .suffix("%")
                            .text("Громкость"),
                    );
                    ui.checkbox(
                        &mut app.preferences.all_message_sounds,
                        "Звук для всех новых сообщений",
                    );
                    if ui.button("Проверить звук").clicked() {
                        app.play_sound(crate::sounds::Cue::Message);
                    }
                }
            }
            if let Some(error) = &app.settings_error {
                ui.label(RichText::new(error).color(DANGER));
            }
        });
}
