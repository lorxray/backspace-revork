use eframe::egui::{
    self, Align, Align2, Button, Context, Frame, Id, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Stroke, Ui, WidgetInfo, WidgetType, vec2,
};

use crate::{
    App,
    i18n::{Language, t},
    ui::{DANGER, SECONDARY, TEXT, display_name, semibold},
    ui_audio_devices::Scope,
    ui_style::{self, Icon},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Account,
    Appearance,
    Voice,
    Privacy,
    Connections,
    Keybinds,
    Desktop,
    Instance,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Account => t("settings.nav.tabs.account"),
            Self::Appearance => t("settings.nav.tabs.appearance"),
            Self::Voice => t("settings.nav.tabs.voice"),
            Self::Privacy => t("settings.nav.tabs.privacy"),
            Self::Connections => t("settings.nav.tabs.connections"),
            Self::Keybinds => t("settings.nav.tabs.keybinds"),
            Self::Instance => t("settings.nav.tabs.instance"),
            Self::Desktop => t("settings.nav.tabs.desktop"),
        }
    }
}

pub(crate) fn render(ctx: &Context, app: &mut App) {
    let Some(current) = app.settings_page else {
        return;
    };
    let available = ctx.content_rect().size();
    let width = (available.x * 0.9).min(1152.0) - 2.0;
    let height = available.y * 0.85 - 2.0;
    let admin = app.session.as_ref().is_some_and(|s| s.user.is_admin);
    let tabs = [
        Page::Account,
        Page::Appearance,
        Page::Voice,
        Page::Privacy,
        Page::Connections,
        Page::Keybinds,
        Page::Desktop,
        Page::Instance,
    ];
    let tabs = &tabs[..if admin { 8 } else { 7 }];
    let mut chosen = if tabs.contains(&current) {
        current
    } else {
        Page::Account
    };
    let mut logout = false;
    let mut close = false;
    let previous = app.preferences.clone();
    let dialog = egui::Modal::new(Id::new("native-user-settings"))
        .frame(
            ui_style::modal_frame(ctx)
                .fill(egui::Color32::from_rgb(18, 18, 24))
                .inner_margin(Margin::ZERO)
                .corner_radius(12)
                .stroke(Stroke::new(1.0_f32, egui::Color32::from_white_alpha(14))),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let area = ui.allocate_space(vec2(width, height)).1;
            let wide = width >= 600.0;
            let mut inner = area.shrink(16.0);
            if wide {
                let mut nav = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(Rect::from_min_size(inner.min, vec2(176.0, inner.height()))),
                );
                nav.spacing_mut().item_spacing = vec2(12.0, 12.0);
                ScrollArea::vertical()
                    .id_salt("settings-nav")
                    .auto_shrink([false, false])
                    .show(&mut nav, |ui| {
                        if let Some(session) = &app.session {
                            let user = &session.user;
                            Frame::NONE
                                .fill(egui::Color32::from_rgb(20, 20, 26))
                                .stroke(Stroke::new(1.0_f32, egui::Color32::from_white_alpha(18)))
                                .corner_radius(8)
                                .inner_margin(12)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        crate::ui::avatar_at(
                                            ui,
                                            app,
                                            user,
                                            36.0,
                                            Some(&session.origin),
                                        );
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 1.0;
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(display_name(user))
                                                        .font(semibold(14.0)),
                                                )
                                                .truncate(),
                                            );
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(format!("@{}", user.username))
                                                        .size(12.0)
                                                        .color(SECONDARY),
                                                )
                                                .truncate(),
                                            );
                                        });
                                    });
                                });
                        }
                        Frame::NONE
                            .fill(egui::Color32::from_rgb(20, 20, 26))
                            .stroke(Stroke::new(1.0_f32, egui::Color32::from_white_alpha(18)))
                            .corner_radius(8)
                            .inner_margin(8)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 0.0;
                                for &page in tabs {
                                    let section = match page {
                                        Page::Account => Some(t("settings.nav.userSettings")),
                                        Page::Connections => Some(t("settings.nav.appSettings")),
                                        Page::Instance => Some(t("settings.nav.administration")),
                                        _ => None,
                                    };
                                    if let Some(label) = section {
                                        if page != Page::Account {
                                            ui.add_space(8.0);
                                            ui_style::rule(ui);
                                            ui.add_space(8.0);
                                        }
                                        group_header(ui, label);
                                    }
                                    if page_button(ui, page, chosen == page) {
                                        chosen = page;
                                    }
                                }
                                ui.add_space(
                                    (area.bottom() - ui.cursor().min.y - 111.0)
                                        .clamp(8.0, (height - 64.0).max(8.0)),
                                );
                                ui_style::rule(ui);
                                ui.add_space(8.0);
                                Frame::NONE
                                    .inner_margin(Margin {
                                        left: 12,
                                        right: 0,
                                        top: 0,
                                        bottom: 0,
                                    })
                                    .show(ui, |ui| {
                                        logout = ui
                                            .add(
                                                Button::new(
                                                    RichText::new(t("settings.nav.logOut"))
                                                        .color(DANGER),
                                                )
                                                .min_size(vec2(60.0, 36.0))
                                                .frame(false),
                                            )
                                            .clicked();
                                        ui.add_space(10.0);
                                        source_link(ui, app);
                                    });
                            });
                    });
                inner.min.x += if chosen == Page::Account {
                    204.0
                } else {
                    208.0
                };
                inner.min.y += 10.0;
                if inner.width() < 668.0 {
                    inner.max.x -= 38.0;
                }
                if inner.width() > 592.0 {
                    inner = Rect::from_center_size(inner.center(), vec2(592.0, inner.height()));
                }
            } else {
                let mut nav = ui.new_child(egui::UiBuilder::new().max_rect(inner));
                egui::ComboBox::from_id_salt("settings-compact-nav")
                    .width((inner.width() - 42.0).min(260.0))
                    .selected_text(chosen.title())
                    .show_ui(&mut nav, |ui| {
                        for &page in tabs {
                            ui.selectable_value(&mut chosen, page, page.title());
                        }
                    });
                inner.min.y += 40.0;
            }
            inner.max.y = area.bottom();
            let mut page = ui.new_child(egui::UiBuilder::new().max_rect(inner));
            page.set_clip_rect(inner.intersect(ui.clip_rect()));
            page.spacing_mut().item_spacing = vec2(8.0, 13.0);
            content(
                &mut page,
                app,
                chosen,
                inner.height().max(20.0),
                &mut logout,
            );
            let close_rect =
                Rect::from_min_size(area.right_top() + vec2(-48.0, 16.0), vec2(32.0, 32.0));
            let mut corner = ui.new_child(egui::UiBuilder::new().max_rect(close_rect));
            corner.painter().circle_filled(
                close_rect.center(),
                16.0,
                egui::Color32::from_rgb(28, 28, 37),
            );
            close = ui_style::icon_button(
                &mut corner,
                Icon::Close,
                t("common.actions.close"),
                [32.0, 32.0],
                true,
            )
            .clicked();
        });
    close |= dialog.should_close();
    if current == Page::Account && (chosen != current || close) {
        app.password_change.clear();
    }
    if current == Page::Connections && (chosen != current || close) {
        crate::federation::clear_password(app);
    }
    if app.preferences != previous {
        app.preferences.language.activate();
        ctx.set_zoom_factor(f32::from(app.preferences.zoom) / 100.0);
        app.save_preferences();
        if previous.remember != app.preferences.remember {
            app.update_remember_session();
        }
    }
    if logout {
        app.logout();
    } else if close {
        app.settings_page = None;
    } else {
        if current != chosen && chosen == Page::Voice {
            app.open_audio_devices();
        }
        app.settings_page = Some(chosen);
    }
}

fn group_header(ui: &mut Ui, label: &str) {
    Frame::NONE
        .inner_margin(Margin::symmetric(12, 5))
        .show(ui, |ui| {
            let title = RichText::new(label.to_uppercase())
                .font(semibold(10.0))
                .color(ui_style::MUTED);
            ui.add(egui::Label::new(title).wrap());
        });
}

fn source_link(ui: &mut Ui, app: &App) {
    if let Some(info) = &app.project.info {
        crate::project::source(ui, info);
    } else {
        let title = format!(
            "{} · v{}",
            t("common.sourceCode.label"),
            env!("CARGO_PKG_VERSION")
        );
        ui.hyperlink_to(
            RichText::new(title).size(12.0).color(ui_style::MUTED),
            "https://github.com/lorxray/backspace-revork/tree/rust",
        );
    }
}

fn page_button(ui: &mut Ui, page: Page, selected: bool) -> bool {
    nav_button(ui, page.title(), selected)
}

pub(crate) fn nav_button(ui: &mut Ui, title: &str, selected: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(
            rect,
            6,
            egui::Color32::from_white_alpha(if selected { 41 } else { 15 }),
        );
    }
    ui.painter().text(
        rect.left_center() + vec2(11.0, 0.0),
        Align2::LEFT_CENTER,
        title,
        if selected {
            semibold(14.0)
        } else {
            egui::FontId::proportional(14.0)
        },
        if selected { TEXT } else { ui_style::MUTED },
    );
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), selected, title));
    response.clicked()
}

pub(crate) fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(egui::Color32::from_rgb(26, 26, 33))
        .stroke(Stroke::new(1.0_f32, egui::Color32::from_white_alpha(13)))
        .corner_radius(9)
        .inner_margin(Margin::symmetric(14, 14))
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
            ui.label(
                RichText::new(if page == Page::Account {
                    t("settings.account.title")
                } else {
                    page.title()
                })
                .font(semibold(18.0)),
            );
            ui.add_space(11.0);
            match page {
                Page::Account => {
                    crate::account::profile_editor(ui, app);
                    crate::password::render(ui, app);
                    card(ui, |ui| {
                        card_title(ui, t("common.actions.logIn"));
                        ui.checkbox(&mut app.preferences.remember, t("native.remember"));
                        ui_style::rule(ui);
                        *logout = ui
                            .add(
                                Button::new(RichText::new(t("settings.nav.logOut")).color(DANGER))
                                    .frame(false),
                            )
                            .clicked();
                    });
                }
                Page::Appearance => {
                    ui.label(
                        RichText::new(t("common.language.label").to_uppercase())
                            .font(semibold(11.0))
                            .color(ui_style::MUTED),
                    );
                    card(ui, |ui| {
                        ui.label(
                            RichText::new(t("common.language.description"))
                                .size(12.0)
                                .color(SECONDARY),
                        );
                        egui::ComboBox::from_id_salt("language")
                            .width(ui.available_width())
                            .selected_text(app.preferences.language.label())
                            .show_ui(ui, |ui| {
                                for language in Language::ALL {
                                    ui.selectable_value(
                                        &mut app.preferences.language,
                                        language,
                                        language.label(),
                                    );
                                }
                            });
                    });
                    ui.label(
                        RichText::new(t("settings.interfaceScale.label").to_uppercase())
                            .font(semibold(11.0))
                            .color(ui_style::MUTED),
                    );
                    card(ui, |ui| {
                        ui.label(
                            RichText::new(t("settings.interfaceScale.description"))
                                .size(12.0)
                                .color(SECONDARY),
                        );
                        ui.horizontal_wrapped(|ui| {
                            egui::ComboBox::from_id_salt("scale")
                                .width((ui.available_width() - 175.0).max(85.0))
                                .selected_text(format!("{}%", app.preferences.zoom))
                                .show_ui(ui, |ui| {
                                    for zoom in [50, 75, 100, 125, 150, 175, 200, 225, 250] {
                                        ui.selectable_value(
                                            &mut app.preferences.zoom,
                                            zoom,
                                            format!("{zoom}%"),
                                        );
                                    }
                                });
                            if ui
                                .add_enabled(
                                    app.preferences.zoom != 100,
                                    Button::new(t("settings.interfaceScale.reset")),
                                )
                                .clicked()
                            {
                                app.preferences.zoom = 100;
                            }
                        });
                    });
                    card(ui, |ui| {
                        card_title(ui, t("settings.appearance.title"));
                        ui_style::toggle(ui, t("native.compact"), &mut app.preferences.compact);
                        ui_style::toggle(ui, t("native.members"), &mut app.preferences.members);
                        ui_style::toggle(ui, t("native.animation"), &mut app.preferences.animate);
                    });
                }
                Page::Connections => card(ui, |ui| crate::federation::connections(ui, app)),
                Page::Privacy => crate::account::privacy(ui, app),
                Page::Keybinds => card(ui, |ui| crate::desktop::keybinds(ui, app)),
                Page::Instance => crate::instance::render(ui, app),
                Page::Desktop => card(ui, |ui| crate::desktop::render(ui, app)),
                Page::Voice => {
                    card(ui, |ui| app.audio_settings(ui, Scope::All));
                    card(ui, |ui| {
                        card_title(ui, t("native.sound"));
                        ui.horizontal(|ui| {
                            ui.label(t("settings.voice.volume.sectionTitle"));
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
                            t("native.allSounds"),
                        );
                        if ui_style::tab(ui, t("native.testSound"), false).clicked() {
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
