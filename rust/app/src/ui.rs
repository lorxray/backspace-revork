use chrono::{Local, TimeZone};
use eframe::egui::{
    self, Align, Align2, Atom, Button, Color32, Context, Event, FontData, FontDefinitions,
    FontFamily, FontId, Frame, Key, KeyboardShortcut, Layout, Margin, Modifiers, RichText,
    ScrollArea, Stroke, TextEdit, TextStyle, Ui, vec2,
};
use livekit::prelude::TrackSource;

use crate::{App, ChatKind, SharePhase, api::User};

const BASE: Color32 = Color32::from_rgb(11, 11, 16);
const CHAT: Color32 = Color32::from_rgb(19, 19, 26);
const SIDEBAR: Color32 = Color32::from_rgb(26, 26, 35);
const CALL_PANEL: Color32 = Color32::from_rgb(23, 25, 35);
const ELEVATED: Color32 = Color32::from_rgb(37, 37, 48);
const INPUT: Color32 = Color32::from_rgb(17, 17, 24);
const BORDER: Color32 = Color32::from_rgb(42, 42, 54);
const ACCENT: Color32 = Color32::from_rgb(124, 108, 246);
const ACTION: Color32 = Color32::from_rgb(105, 86, 217);
const ACCENT_BG: Color32 = Color32::from_rgb(52, 44, 88);
const ACCENT_TEXT: Color32 = Color32::from_rgb(218, 208, 255);
const TEXT: Color32 = Color32::from_rgb(239, 239, 244);
const SECONDARY: Color32 = Color32::from_rgb(167, 167, 181);
const DANGER: Color32 = Color32::from_rgb(252, 165, 165);
const ONLINE: Color32 = Color32::from_rgb(134, 239, 172);

pub(crate) fn configure(ctx: &Context) {
    if let Some(font) = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .and_then(|directory| std::fs::read(directory.join("Fonts").join("segoeui.ttf")).ok())
    {
        let mut fonts = FontDefinitions::default();
        const WINDOWS_UI: &str = "Segoe UI";
        fonts
            .font_data
            .insert(WINDOWS_UI.to_owned(), FontData::from_owned(font).into());
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, WINDOWS_UI.to_owned());
        ctx.set_fonts(fonts);
    }

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = CHAT;
    visuals.window_fill = SIDEBAR;
    visuals.extreme_bg_color = INPUT;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT_BG;
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.weak_bg_fill = ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(49, 49, 63);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.weak_bg_fill = ACCENT_BG;
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.interact_size.y = 30.0;
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(15.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(14.0));
    });
}

pub(crate) fn render(ctx: &Context, app: &mut App) {
    if app.session.is_none() {
        login_screen(ctx, app);
    } else {
        chat_screen(ctx, app);
    }
}

fn login_screen(ctx: &Context, app: &mut App) {
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(BASE))
        .show(ctx, |ui| {
            let available = ui.available_height();
            ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(((available - 500.0) * 0.5).max(22.0));
                ui.vertical_centered(|ui| {
                    Frame::NONE
                        .inner_margin(Margin::same(26))
                        .fill(SIDEBAR)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(18)
                        .show(ui, |ui| {
                            let width = ui.available_width().min(350.0);
                            ui.set_width(width);
                            mark(ui, "B", ACCENT_BG, ACCENT_TEXT, 48.0, 16);
                            ui.add_space(7.0);
                            ui.label(RichText::new("Backspace").size(29.0).strong());
                            ui.label(RichText::new("Войдите на свой сервер").color(SECONDARY));
                            ui.add_space(14.0);
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                let enabled = !app.logging_in;
                                let server = field(
                                    ui,
                                    "Адрес сервера",
                                    "https://backspace.example.org",
                                    &mut app.server,
                                    enabled,
                                    false,
                                );
                                ui.add_space(3.0);
                                let username = field(
                                    ui,
                                    "Имя пользователя",
                                    "",
                                    &mut app.username,
                                    enabled,
                                    false,
                                );
                                ui.add_space(3.0);
                                let password =
                                    field(ui, "Пароль", "", &mut app.password, enabled, true);
                                ui.add_space(10.0);
                                let valid = enabled
                                    && !app.server.trim().is_empty()
                                    && !app.username.trim().is_empty()
                                    && !app.password.is_empty();
                                let clicked = ui
                                    .add_enabled(
                                        valid,
                                        primary_button(if app.logging_in {
                                            "Выполняется вход…"
                                        } else {
                                            "Войти"
                                        })
                                        .min_size(vec2(width, 40.0)),
                                    )
                                    .clicked();
                                let submitted = plain_enter(ui)
                                    && [server, username, password]
                                        .iter()
                                        .any(|field| field.has_focus() || field.lost_focus());
                                if valid && (clicked || submitted) {
                                    app.login();
                                }
                                if let Some(status) = &app.status {
                                    ui.label(RichText::new(status).color(DANGER));
                                }
                            });
                        });
                });
                ui.add_space(22.0);
            });
        });
}

fn field(
    ui: &mut Ui,
    name: &str,
    placeholder: &str,
    value: &mut String,
    enabled: bool,
    password: bool,
) -> egui::Response {
    let label = ui.label(RichText::new(name).size(13.0).color(SECONDARY).strong());
    ui.add_enabled(
        enabled,
        TextEdit::singleline(value)
            .password(password)
            .hint_text(placeholder)
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(10, 8)),
    )
    .labelled_by(label.id)
}

fn chat_screen(ctx: &Context, app: &mut App) {
    egui::SidePanel::left("backspace-sidebar")
        .resizable(true)
        .default_width(246.0)
        .width_range(200.0..=320.0)
        .frame(
            Frame::NONE
                .fill(SIDEBAR)
                .stroke(Stroke::new(1.0_f32, BORDER)),
        )
        .show(ctx, |ui| sidebar(ui, app));

    egui::TopBottomPanel::top("backspace-channel-header")
        .frame(
            Frame::NONE
                .fill(CHAT)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(Margin::symmetric(20, 12)),
        )
        .show(ctx, |ui| channel_header(ui, app));

    if app.selected_channel.is_some() {
        egui::TopBottomPanel::bottom("backspace-composer")
            .frame(
                Frame::NONE
                    .fill(CHAT)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(Margin::symmetric(20, 14)),
            )
            .show(ctx, |ui| composer(ui, app));
    }

    egui::CentralPanel::default()
        .frame(
            Frame::NONE
                .fill(CHAT)
                .inner_margin(Margin::symmetric(20, 12)),
        )
        .show(ctx, |ui| {
            if app.watched_video.is_some() {
                video_view(ui, app);
            } else {
                history(ui, app);
            }
        });

    if app.share_monitors.is_some() {
        share_picker(ctx, app);
    }
}

fn sidebar(ui: &mut Ui, app: &mut App) {
    egui::TopBottomPanel::bottom("backspace-profile")
        .frame(
            Frame::NONE
                .fill(BASE)
                .inner_margin(Margin::symmetric(13, 11)),
        )
        .show_inside(ui, |ui| {
            let Some(session) = &app.session else {
                return;
            };
            let name = display_name(&session.user);
            let mut logout = false;
            ui.horizontal(|ui| {
                mark(ui, &initial(name), ACCENT_BG, ACCENT_TEXT, 35.0, 16);
                let name_width = (ui.available_width() - 62.0).max(30.0);
                ui.allocate_ui_with_layout(
                    vec2(name_width, 30.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.add(egui::Label::new(RichText::new(name).strong()).truncate())
                            .on_hover_text(name);
                    },
                );
                logout = ui.small_button("Выйти").clicked();
            });
            if logout {
                app.logout();
            }
        });

    if app.voice_channel.is_some() || app.voice_connecting || app.voice_status.is_some() {
        egui::TopBottomPanel::bottom("backspace-voice")
            .frame(
                Frame::NONE
                    .fill(CALL_PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(Margin::symmetric(13, 10)),
            )
            .show_inside(ui, |ui| voice_panel(ui, app));
    }

    Frame::NONE
        .inner_margin(Margin::symmetric(15, 13))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                mark(ui, "B", ACCENT_BG, ACCENT_TEXT, 32.0, 8);
                ui.label(RichText::new("Backspace").size(18.0).strong());
            });
        });
    ui.separator();

    let mut to_space = None;
    let mut to_channel = None;
    let mut to_voice = None;
    ScrollArea::vertical()
        .id_salt("backspace-sidebar-list")
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    let direct_selected = app.chat_kind == ChatKind::Direct;
                    if nav_item(ui, "Личные сообщения", direct_selected, true).clicked()
                    {
                        app.show_direct();
                    }
                    if app.chat_kind == ChatKind::Direct {
                        direct_sidebar(ui, app);
                    }
                    ui.add_space(12.0);
                    section_label(ui, "Пространства");
                    if app.spaces.is_empty() {
                        ui.label(RichText::new("Нет пространств").color(SECONDARY));
                    }
                    for space in &app.spaces {
                        let selected = app.chat_kind == ChatKind::Channel
                            && app.selected_space.as_deref() == Some(space.id.as_str());
                        let item = ui
                            .push_id((&space.id, "space"), |ui| {
                                nav_item(ui, &space.name, selected, true)
                            })
                            .inner;
                        if item.clicked() && !selected {
                            to_space = Some(space.id.clone());
                        }
                    }

                    ui.add_space(12.0);
                    section_label(ui, "Каналы");
                    if app.loading_channels {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Загрузка каналов…").color(SECONDARY));
                        });
                    } else if app.selected_space.is_some() && app.channels.is_empty() {
                        ui.label(RichText::new("Нет каналов").color(SECONDARY));
                    }
                    for channel in &app.channels {
                        let (prefix, is_voice) = match channel.kind.as_str() {
                            "text" => ("#", false),
                            "voice" => ("♫", true),
                            _ => continue,
                        };
                        let title = format!("{prefix}  {}", channel.name);
                        let selected_channel = if is_voice {
                            &app.voice_channel
                        } else {
                            &app.selected_channel
                        };
                        let selected = (is_voice || app.chat_kind == ChatKind::Channel)
                            && selected_channel.as_deref() == Some(channel.id.as_str());
                        let enabled = !app.loading_channels
                            && (!is_voice || (app.socket_ready && !app.voice_connecting));
                        let item = ui
                            .push_id((&channel.id, "channel"), |ui| {
                                nav_item(ui, &title, selected, enabled)
                            })
                            .inner;
                        if item.clicked() && !selected {
                            if is_voice {
                                to_voice = Some(channel.id.clone());
                            } else {
                                to_channel = Some(channel.id.clone());
                            }
                        } else if is_voice && !enabled {
                            item.on_disabled_hover_text(if app.voice_connecting {
                                "Подключение к голосовому каналу…"
                            } else if !app.socket_ready {
                                "Дождитесь соединения с сервером"
                            } else {
                                "Загрузка каналов…"
                            });
                        }
                    }
                });
        });
    if let Some(space) = to_space {
        app.select_space(space);
    }
    if let Some(channel) = to_channel {
        app.select_channel(channel);
    }
    if let Some(channel) = to_voice {
        app.join_voice(channel);
    }
}

fn direct_sidebar(ui: &mut Ui, app: &mut App) {
    let edit_id = ui.make_persistent_id("backspace-direct-user-search");
    ui.horizontal(|ui| {
        let keyboard_submit = ui.memory(|memory| memory.has_focus(edit_id)) && plain_enter(ui);
        let query = ui.add(
            TextEdit::singleline(&mut app.direct.query)
                .id(edit_id)
                .hint_text("Имя пользователя")
                .desired_width((ui.available_width() - 70.0).max(75.0)),
        );
        if query.changed() {
            app.direct.query_changed();
        }
        let enabled = !app.direct.searching && !app.direct.query.trim().is_empty();
        let clicked = ui.add_enabled(enabled, Button::new("Найти")).clicked();
        if enabled && (clicked || keyboard_submit) {
            app.search_direct();
        }
    });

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
                nav_item(ui, &name, false, !app.direct.opening)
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
        section_label(ui, "Диалоги");
        if app.direct.loading {
            ui.spinner();
        } else if ui.small_button("Обновить").clicked() {
            app.load_direct_channels();
        }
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
        let active = app.selected_channel.as_deref() == Some(&dialog.id);
        let response = ui
            .push_id((&dialog.id, "direct-dialog"), |ui| {
                nav_item(ui, &name, active, true)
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

fn voice_panel(ui: &mut Ui, app: &mut App) {
    if app.voice_connecting {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Подключение к звонку…").size(13.0));
        });
    } else if app.voice_channel.is_some() {
        ui.label(
            RichText::new("●  Голос подключён")
                .size(13.0)
                .strong()
                .color(ONLINE),
        );
    }
    if let Some(channel) = &app.voice_channel
        && let Some(name) = app.channels.iter().find_map(|item| {
            (item.id == *channel && item.kind == "voice").then_some(item.name.as_str())
        })
    {
        ui.add(egui::Label::new(RichText::new(name).strong()).truncate())
            .on_hover_text(name);
    }
    if let Some(status) = &app.voice_status {
        ui.add(egui::Label::new(RichText::new(status).color(DANGER).size(13.0)).truncate())
            .on_hover_text(status);
    }

    if app.voice_connecting {
        if ui.add(Button::new("Отменить")).clicked() {
            app.leave_voice();
        }
    } else if app.voice_channel.is_some() {
        ui.horizontal_wrapped(|ui| {
            let microphone_off = app.voice_muted || app.voice_deafened;
            let microphone = ui
                .add_enabled(!app.voice_deafened, call_toggle("Микрофон", microphone_off))
                .on_hover_text(if microphone_off {
                    "Включить микрофон"
                } else {
                    "Выключить микрофон"
                })
                .on_disabled_hover_text("Сначала включите звук");
            if microphone.clicked() {
                app.toggle_voice_mute();
            }

            if ui
                .add(call_toggle("Звук", app.voice_deafened))
                .on_hover_text(if app.voice_deafened {
                    "Включить звук"
                } else {
                    "Выключить звук"
                })
                .clicked()
            {
                app.toggle_voice_deafen();
            }

            if ui
                .add(Button::new(RichText::new("Отключиться").color(DANGER)))
                .clicked()
            {
                app.leave_voice();
            }
        });
        app.camera_button(ui);
        let (text, enabled) = match app.share_phase {
            SharePhase::Idle => ("Демонстрация экрана", app.can_share_screen(false)),
            SharePhase::Selecting => ("Отменить выбор", true),
            SharePhase::Starting => ("Отменить демонстрацию", true),
            SharePhase::Active => ("Остановить демонстрацию", true),
            SharePhase::Stopping => ("Демонстрация завершается…", false),
        };
        if ui.add_enabled(enabled, Button::new(text)).clicked() {
            if app.share_phase == SharePhase::Idle {
                app.open_share_menu();
            } else {
                app.stop_screen_share();
            }
        }
        if let Some(status) = &app.share_status {
            ui.label(RichText::new(status).color(DANGER).size(13.0));
        }

        if !app.video_offers.is_empty() {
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

fn share_picker(ctx: &Context, app: &mut App) {
    let mut window = false;
    let mut monitor = None;
    let modal = egui::Modal::new(egui::Id::new("screen-source")).show(ctx, |ui| {
        ui.set_max_width(420.0);
        ui.heading("Демонстрация экрана");
        if ui.button("Открыть выбор Windows без звука").clicked() {
            window = true;
        }
        if let Some(monitors) = &app.share_monitors
            && !monitors.is_empty()
        {
            ui.separator();
            let audio_allowed = app.can_share_screen(true);
            ui.add_enabled(
                audio_allowed,
                egui::Checkbox::new(&mut app.share_system_audio, "Передавать системный звук"),
            );
            if app.share_system_audio {
                ui.label("Будет слышен звук всех приложений, кроме Backspace.");
            }
            ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                for (index, item) in monitors.iter().enumerate() {
                    if ui
                        .add_enabled(
                            !app.share_system_audio || audio_allowed,
                            Button::new(item.label()),
                        )
                        .clicked()
                    {
                        monitor = Some(index);
                    }
                }
            });
        }
        ui.button("Отмена").clicked()
    });
    if modal.inner || modal.should_close() {
        app.share_monitors = None;
    } else if window {
        app.choose_window();
    } else if let Some(monitor) = monitor {
        app.choose_monitor(monitor);
    }
}

fn video_view(ui: &mut Ui, app: &mut App) {
    ui.horizontal(|ui| {
        let offer = app
            .video_offers
            .iter()
            .find(|offer| app.watched_video.as_ref() == Some(&offer.target));
        if let Some(offer) = offer {
            ui.label(RichText::new(&offer.name).strong());
        }
        if ui.button("Вернуться в чат").clicked() {
            app.watch_video(None);
        }
    });
    if app.watched_video.is_none() {
        return;
    }
    let Some(view) = &mut app.video_view else {
        ui.spinner();
        return;
    };
    let Some(frame) = view.receiver.frame() else {
        if view.receiver.is_finished() {
            ui.label("Видеопоток завершён.");
        } else {
            ui.spinner();
        }
        return;
    };
    if view.texture_revision != frame.revision {
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [frame.width as usize, frame.height as usize],
            &frame.rgba,
        );
        let options = egui::TextureOptions::LINEAR;
        if let Some(texture) = &mut view.texture {
            texture.set(image, options);
        } else {
            view.texture = Some(ui.ctx().load_texture("remote-screen", image, options));
        }
        view.texture_revision = frame.revision;
    }
    if let Some(texture) = &view.texture {
        let original = texture.size_vec2();
        let maximum = ui.available_size();
        let scale = (maximum.x / original.x)
            .min(maximum.y / original.y)
            .max(0.0);
        ui.add(egui::Image::new(texture).fit_to_exact_size(original * scale));
    }
}

fn call_toggle(label: &str, off: bool) -> Button<'_> {
    let state = if off { "выкл." } else { "вкл." };
    let color = if off { DANGER } else { TEXT };
    Button::new(RichText::new(format!("{label} {state}")).color(color))
}

fn section_label(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).size(12.0).color(SECONDARY).strong());
}

fn nav_item(ui: &mut Ui, title: &str, selected: bool, enabled: bool) -> egui::Response {
    let label = RichText::new(title).color(if selected { ACCENT_TEXT } else { TEXT });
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

fn channel_header(ui: &mut Ui, app: &mut App) {
    let title = match app.chat_kind {
        ChatKind::Channel => app
            .channels
            .iter()
            .find(|channel| app.selected_channel.as_deref() == Some(channel.id.as_str()))
            .map(|channel| format!("#  {}", channel.name))
            .unwrap_or_else(|| "Сообщения".to_owned()),
        ChatKind::Direct => app
            .session
            .as_ref()
            .and_then(|session| {
                app.direct
                    .channels
                    .iter()
                    .find(|dialog| app.selected_channel.as_deref() == Some(dialog.id.as_str()))
                    .map(|dialog| dialog.title(&session.user.id))
            })
            .unwrap_or_else(|| "Личные сообщения".to_owned()),
    };
    ui.horizontal(|ui| {
        let connection_width = if app.socket_ready { 95.0 } else { 238.0 };
        ui.allocate_ui_with_layout(
            vec2((ui.available_width() - connection_width).max(70.0), 28.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add(egui::Label::new(RichText::new(&title).size(20.0).strong()).truncate())
                    .on_hover_text(title);
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !app.socket_ready && ui.small_button("Переподключить").clicked() {
                app.reconnect();
            }
            connection_label(ui, app.socket_ready);
        });
    });
    if let Some(status) = &app.status {
        ui.label(RichText::new(status).color(DANGER));
    }
}

fn connection_label(ui: &mut Ui, connected: bool) {
    let (label, color) = if connected {
        ("На связи", ONLINE)
    } else {
        ("Нет соединения", SECONDARY)
    };
    ui.label(RichText::new(format!("●  {label}")).size(12.0).color(color));
}

fn composer(ui: &mut Ui, app: &mut App) {
    let Some(channel) = app.selected_channel.as_deref() else {
        return;
    };
    let edit_id = ui.make_persistent_id(("backspace-composer-edit", app.chat_kind, channel));
    ui.horizontal(|ui| {
        let keyboard_submit = ui.memory(|memory| memory.has_focus(edit_id)) && plain_enter(ui);
        let width = (ui.available_width() - 122.0).max(90.0);
        let input = TextEdit::multiline(&mut app.draft)
            .id(edit_id)
            .hint_text("Сообщение")
            .desired_rows(2)
            .desired_width(width)
            .margin(Margin::symmetric(10, 8))
            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
        ui.add(input)
            .on_hover_text("Enter — отправить, Shift+Enter — новая строка");

        let ready = !app.sending && !app.draft.trim().is_empty();
        let triggered = ui
            .add_enabled(
                ready,
                primary_button(if app.sending {
                    "Отправка…"
                } else {
                    "Отправить"
                })
                .min_size(vec2(112.0, 40.0)),
            )
            .clicked();
        if ready && (triggered || keyboard_submit) {
            app.send_message();
            ui.memory_mut(|memory| memory.request_focus(edit_id));
        }
    });
}

fn history(ui: &mut Ui, app: &mut App) {
    let Some(channel) = &app.selected_channel else {
        match app.chat_kind {
            ChatKind::Channel => empty_state(ui, "Выберите канал", app.loading_channels),
            ChatKind::Direct => empty_state(ui, "Выберите диалог", app.direct.loading),
        }
        return;
    };
    if app.loading_messages && app.messages.is_empty() {
        empty_state(ui, "Загрузка сообщений…", true);
        return;
    }
    if app.messages.is_empty() {
        empty_state(ui, "Начало беседы", false);
        return;
    }

    let mut load_older = false;
    ScrollArea::vertical()
        .id_salt(("backspace-history", app.chat_kind, channel))
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if app.has_older {
                ui.vertical_centered(|ui| {
                    load_older = ui
                        .add_enabled(!app.loading_messages, Button::new("Загрузить предыдущие"))
                        .clicked();
                });
            }

            let mut previous_date = None;
            for message in &app.messages {
                let time = Local.timestamp_millis_opt(message.created_at).single();
                let date = time.as_ref().map(|value| value.date_naive());
                if date != previous_date
                    && let Some(date) = date
                {
                    ui.add_space(3.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(date.format("%d.%m.%Y").to_string())
                                .size(12.0)
                                .strong()
                                .color(SECONDARY),
                        );
                    });
                    ui.separator();
                    previous_date = Some(date);
                }

                let own_account = app
                    .session
                    .as_ref()
                    .map(|session| &session.user)
                    .filter(|user| user.id == message.user_id);
                let author = message
                    .user
                    .as_ref()
                    .or(own_account)
                    .map_or("Участник", display_name);
                let message_body = crate::message_text(&message.content);
                ui.horizontal_top(|ui| {
                    // The badge stays aligned when a body wraps over several lines.
                    mark(ui, &initial(author), ACCENT_BG, ACCENT_TEXT, 34.0, 16);
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            let name = RichText::new(author).strong().size(14.0);
                            ui.label(if own_account.is_some() {
                                name.color(ACCENT_TEXT)
                            } else {
                                name
                            });
                            if let Some(time) = time {
                                ui.label(
                                    RichText::new(time.format("%H:%M").to_string())
                                        .size(12.0)
                                        .color(SECONDARY),
                                );
                            }
                        });
                        ui.add(
                            egui::Label::new(RichText::new(message_body.as_ref()).size(15.0))
                                .wrap()
                                .selectable(true),
                        );
                    });
                });
                ui.add_space(5.0);
            }
        });
    if load_older {
        app.load_older();
    }
}

fn empty_state(ui: &mut Ui, title: &str, loading: bool) {
    ui.add_space((ui.available_height() * 0.35).max(16.0));
    ui.vertical_centered(|ui| {
        if loading {
            ui.spinner();
        }
        ui.label(RichText::new(title).size(17.0).color(SECONDARY));
    });
}

fn display_name(user: &User) -> &str {
    user.display_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&user.username)
}

fn initial(name: &str) -> String {
    name.chars()
        .find(|character| character.is_alphanumeric())
        .map_or_else(
            || "·".to_owned(),
            |character| character.to_uppercase().collect(),
        )
}

fn mark(ui: &mut Ui, label: &str, background: Color32, text: Color32, size: f32, rounding: u8) {
    let (area, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    if ui.is_rect_visible(area) {
        let painter = ui.painter();
        painter.rect_filled(area, rounding, background);
        painter.text(
            area.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(size * 0.48),
            text,
        );
    }
}

fn primary_button(label: &str) -> Button<'_> {
    Button::new(RichText::new(label).strong().color(Color32::WHITE))
        .fill(ACTION)
        .stroke(Stroke::NONE)
        .corner_radius(8)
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
