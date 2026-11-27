use eframe::egui::{
    self, Button, Color32, Context, Frame, Id, Margin, Rect, RichText, ScrollArea, Sense, TextEdit,
    Ui, Vec2, vec2,
};
use url::Url;

use crate::{
    App,
    gifs::{Destination, LoadImage, chat_url, vibe_url},
    ui::{ACCENT, DANGER, ELEVATED, SECONDARY},
};

pub(crate) fn render(ctx: &Context, app: &mut App) {
    let Some(destination) = app.gif_picker.target.clone() else {
        return;
    };
    if let Destination::Voice { channel, .. } = &destination
        && !app.show_channel_gif(channel)
    {
        app.gif_picker.target = None;
        return;
    }
    let voice = matches!(destination, Destination::Voice { .. });
    let removable = matches!(&destination, Destination::Voice { channel, .. } if app.channels.iter()
        .find(|item| &item.id == channel)
        .is_some_and(|item| item.topic.as_deref().and_then(vibe_url).is_some()));
    let mut submit = None;
    let mut choose = None;
    let mut more = false;
    let mut search = false;
    let mut remove = false;
    let mut close = false;
    let dialog = egui::Modal::new(Id::new("gif-picker")).show(ctx, |ui| {
        let width = (ctx.content_rect().width() - 46.0).clamp(270.0, 570.0);
        ui.set_width(width);
        ui.horizontal(|ui| {
            ui.heading(if voice {
                "GIF голосового канала"
            } else {
                "Отправить GIF"
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui
                    .add_enabled(!app.gif_picker.saving, Button::new("Закрыть"))
                    .clicked();
            });
        });
        ui.add_space(8.0);
        if app.gif_picker.enabled {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 70.0).max(100.0);
                let input = ui.add(
                    TextEdit::singleline(&mut app.gif_picker.query)
                        .hint_text("Поиск GIF в Klipy")
                        .desired_width(width),
                );
                search = ui.button("Найти").clicked()
                    || (input.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter)));
                if app.gif_picker.busy {
                    ui.spinner();
                }
            });
            let max_height = (ctx.content_rect().height() * 0.32).clamp(85.0, 280.0);
            ScrollArea::vertical()
                .id_salt("gif-results")
                .max_height(max_height)
                .show(ui, |ui| {
                    let columns = if width < 410.0 { 2 } else { 3 };
                    let tile_width = ((ui.available_width() - 8.0 * (columns - 1) as f32)
                        / columns as f32)
                        .max(65.0);
                    for row in app.gif_picker.results.chunks(columns) {
                        ui.horizontal(|ui| {
                            for item in row {
                                let (rect, response) =
                                    ui.allocate_exact_size(vec2(tile_width, 88.0), Sense::click());
                                if ui.is_rect_visible(rect) {
                                    let url = Url::parse(&item.preview_url).ok();
                                    paint(ui, app, url.as_ref(), rect);
                                }
                                if response.on_hover_text(&item.title).clicked() {
                                    if voice {
                                        choose = Some(item.url.clone());
                                    } else {
                                        submit = Some(item.url.clone());
                                    }
                                }
                            }
                        });
                    }
                    if app.gif_picker.results.is_empty() && !app.gif_picker.busy {
                        ui.label(RichText::new("GIF не найдены").color(SECONDARY));
                    }
                    if !app.gif_picker.next.is_empty() {
                        more = ui
                            .add_enabled(!app.gif_picker.busy, Button::new("Ещё GIF"))
                            .clicked();
                    }
                });
        } else {
            ui.label(
                RichText::new("Поиск GIF отключён на сервере. Можно вставить ссылку.")
                    .color(SECONDARY),
            );
        }
        if let Some(url) = choose {
            app.gif_picker.link = url;
        }
        ui.add_space(8.0);
        let hint = if voice {
            "HTTPS-ссылка на GIF или изображение"
        } else {
            "HTTPS-ссылка на GIF"
        };
        ui.add_enabled(
            !app.gif_picker.saving,
            TextEdit::singleline(&mut app.gif_picker.link)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
        let mut ready = !app.gif_picker.link.trim().is_empty();
        if voice && !app.gif_picker.link.is_empty() {
            let preview = Url::parse(app.gif_picker.link.trim())
                .ok()
                .filter(|url| url.scheme() == "https");
            if let Some(url) = preview {
                ready = image(ui, app, &url, vec2(width.min(235.0), 86.0));
            } else {
                ready = false;
            }
        }
        if let Some(error) = &app.gif_picker.error {
            ui.label(RichText::new(error).color(DANGER));
        }
        ui.horizontal(|ui| {
            if removable {
                remove = ui
                    .add_enabled(!app.gif_picker.saving, Button::new("Убрать GIF"))
                    .clicked();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if voice {
                    "Сохранить"
                } else {
                    "Отправить"
                };
                if ui
                    .add_enabled(
                        ready && !app.gif_picker.saving,
                        Button::new(RichText::new(label).color(Color32::WHITE)).fill(ACCENT),
                    )
                    .clicked()
                {
                    submit = Some(app.gif_picker.link.clone());
                }
                if app.gif_picker.saving {
                    ui.spinner();
                }
            });
        });
    });
    if (close || dialog.should_close()) && !app.gif_picker.saving {
        app.gif_picker.target = None;
    } else if remove {
        app.use_gif(None);
    } else if let Some(submit) = submit {
        app.use_gif(Some(&submit));
    } else if search || more {
        app.search_gifs(more);
    }
}

pub(crate) fn chat_image(ui: &mut Ui, app: &App, content: &str) -> bool {
    let Some(url) = chat_url(content) else {
        return false;
    };
    chat_picture(ui, app, &url);
    true
}

pub(crate) fn chat_picture(ui: &mut Ui, app: &App, url: &Url) {
    let width = ui.available_width().clamp(50.0, 320.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, width * 0.63), Sense::click());
    if ui.is_rect_visible(rect) {
        paint(ui, app, Some(url), rect);
    }
    if response.on_hover_text(url.as_str()).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url.to_string()));
    }
}

pub(crate) fn channel_image(ui: &mut Ui, app: &App, url: Option<&Url>, can_manage: bool) -> bool {
    if url.is_none() && !can_manage {
        return false;
    }
    Frame::NONE
        .outer_margin(Margin {
            left: 33,
            right: 6,
            top: 2,
            bottom: 3,
        })
        .show(ui, |ui| {
            if let Some(url) = url {
                let width = ui.available_width().max(40.0);
                image(ui, app, url, vec2(width, width * 9.0 / 16.0));
            }
            can_manage
                && ui
                    .small_button(if url.is_some() {
                        "Изменить GIF"
                    } else {
                        "Добавить GIF"
                    })
                    .clicked()
        })
        .inner
}

fn image(ui: &mut Ui, app: &App, url: &Url, size: Vec2) -> bool {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.is_rect_visible(rect) && paint(ui, app, Some(url), rect)
}

fn paint(ui: &Ui, app: &App, url: Option<&Url>, rect: Rect) -> bool {
    ui.painter().rect_filled(rect, 6, ELEVATED);
    match url.map_or(LoadImage::Unavailable, |url| app.gif_texture(url, true)) {
        LoadImage::Ready(texture) => {
            let source = texture.size_vec2();
            let factor = (rect.width() / source.x).min(rect.height() / source.y);
            let destination = Rect::from_center_size(rect.center(), source * factor);
            ui.painter().image(
                texture.id(),
                destination,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            true
        }
        state => {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                if matches!(state, LoadImage::Loading) {
                    "Загрузка…"
                } else {
                    "Изображение недоступно"
                },
                egui::FontId::proportional(11.0),
                SECONDARY,
            );
            false
        }
    }
}
