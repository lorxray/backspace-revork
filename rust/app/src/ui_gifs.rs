use crate::i18n::t;
use eframe::egui::{
    self, Button, Context, Frame, Id, Margin, Rect, RichText, ScrollArea, Sense, TextEdit, Ui, vec2,
};
use url::Url;

use crate::{
    App,
    gifs::{Destination, LoadImage, chat_url},
    ui::{DANGER, SECONDARY},
    ui_style::{self, Icon},
};

pub(crate) fn render(ctx: &Context, app: &mut App) {
    let Some(destination) = app.gif_picker.target.clone() else {
        return;
    };
    if let Destination::Voice { channel, .. } = destination {
        if app.show_channel_gif(&channel) {
            crate::ui_vibe::render(ctx, app);
        } else {
            app.gif_picker.target = None;
        }
        return;
    }
    let mut submit = None;
    let mut more = false;
    let mut search = false;
    let mut close = false;
    let dialog = egui::Modal::new(Id::new("gif-picker"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            let width = (ctx.content_rect().width() - 46.0).clamp(270.0, 570.0);
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.heading(t("native.sendGif"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui_style::icon_button(
                        ui,
                        Icon::Close,
                        t("common.actions.close"),
                        [28.0, 28.0],
                        !app.gif_picker.saving,
                    )
                    .clicked();
                });
            });
            ui.add_space(8.0);
            if app.gif_picker.enabled {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 70.0).max(100.0);
                    let input = ui.add(
                        TextEdit::singleline(&mut app.gif_picker.query)
                            .hint_text(t("chat.gif.searchPlaceholder"))
                            .desired_width(width),
                    );
                    search = ui.button(t("common.actions.search")).clicked()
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
                                    let (rect, response) = ui.allocate_exact_size(
                                        vec2(tile_width, 88.0),
                                        Sense::click(),
                                    );
                                    if ui.is_rect_visible(rect) {
                                        let url = Url::parse(&item.preview_url).ok();
                                        paint(ui, app, url.as_ref(), rect, true, true);
                                    }
                                    if response.on_hover_text(&item.title).clicked() {
                                        submit = Some(item.url.clone());
                                    }
                                }
                            });
                        }
                        if app.gif_picker.results.is_empty() && !app.gif_picker.busy {
                            ui.label(RichText::new(t("chat.gif.noResults")).color(SECONDARY));
                        }
                        if !app.gif_picker.next.is_empty() {
                            more = ui
                                .add_enabled(
                                    !app.gif_picker.busy,
                                    Button::new(t("native.moreGifs")),
                                )
                                .clicked();
                        }
                    });
            } else {
                ui.label(RichText::new(t("native.gifDisabled")).color(SECONDARY));
            }
            ui.add_space(8.0);
            ui.add_enabled(
                !app.gif_picker.saving,
                TextEdit::singleline(&mut app.gif_picker.link)
                    .hint_text(t("native.gifHttps"))
                    .desired_width(f32::INFINITY),
            );
            let ready = crate::gifs::chat_url(&app.gif_picker.link).is_some();
            if let Some(error) = &app.gif_picker.error {
                ui.label(RichText::new(error).color(DANGER));
            }
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui_style::primary(
                        ui,
                        t("chat.composer.send"),
                        ready && !app.gif_picker.saving,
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
    chat_picture_link(ui, app, url, url);
}

pub(crate) fn chat_picture_link(ui: &mut Ui, app: &App, preview: &Url, target: &Url) {
    let width = ui.available_width().clamp(50.0, 320.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, width * 0.63), Sense::click());
    if ui.is_rect_visible(rect) {
        paint(ui, app, Some(preview), rect, false, true);
    }
    if response.on_hover_text(target.as_str()).clicked() {
        ui.ctx()
            .open_url(egui::OpenUrl::new_tab(target.to_string()));
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ChannelVibeAction {
    Edit,
    Remove,
}

pub(crate) fn channel_image(
    ui: &mut Ui,
    app: &App,
    url: Option<&Url>,
    can_manage: bool,
) -> Option<ChannelVibeAction> {
    if url.is_none() && !can_manage {
        return None;
    }
    Frame::NONE
        .outer_margin(Margin {
            left: 38,
            right: 8,
            top: 3,
            bottom: 3,
        })
        .show(ui, |ui| {
            let Some(url) = url else {
                return (can_manage && ui_style::tab(ui, t("voice.vibe.set"), false).clicked())
                    .then_some(ChannelVibeAction::Edit);
            };
            let width = ui.available_width().max(40.0);
            let (rect, _) = ui.allocate_exact_size(vec2(width, width * 9.0 / 16.0), Sense::hover());
            if !ui.is_rect_visible(rect) {
                return None;
            }
            paint(ui, app, Some(url), rect, false, true);
            if !can_manage {
                return None;
            }
            let overlay =
                Rect::from_min_size(rect.right_top() + vec2(-68.0, 4.0), vec2(64.0, 32.0));
            ui.painter().rect_filled(overlay, 7, ui_style::PANEL);
            let mut toolbar = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(overlay.shrink2(vec2(2.0, 1.0)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            toolbar.spacing_mut().item_spacing.x = 2.0;
            if ui_style::icon_button(
                &mut toolbar,
                Icon::Edit,
                t("voice.vibe.change"),
                [29.0, 30.0],
                true,
            )
            .clicked()
            {
                Some(ChannelVibeAction::Edit)
            } else if ui_style::icon_button(
                &mut toolbar,
                Icon::Trash,
                t("voice.vibe.remove"),
                [29.0, 30.0],
                true,
            )
            .clicked()
            {
                Some(ChannelVibeAction::Remove)
            } else {
                None
            }
        })
        .inner
}

pub(crate) fn paint(
    ui: &Ui,
    app: &App,
    url: Option<&Url>,
    rect: Rect,
    cover: bool,
    animate: bool,
) -> bool {
    ui.painter().rect_filled(rect, 8, ui_style::ELEVATED);
    match url.map_or(LoadImage::Unavailable, |url| app.gif_texture(url, animate)) {
        LoadImage::Ready(texture) => {
            let source = texture.size_vec2();
            let x_scale = rect.width() / source.x;
            let y_scale = rect.height() / source.y;
            let (destination, uv) = if cover {
                let factor = x_scale.max(y_scale);
                (
                    rect,
                    Rect::from_center_size(
                        egui::pos2(0.5, 0.5),
                        vec2(x_scale / factor, y_scale / factor),
                    ),
                )
            } else {
                (
                    Rect::from_center_size(rect.center(), source * x_scale.min(y_scale)),
                    Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                )
            };
            egui::Image::new((texture.id(), source))
                .uv(uv)
                .corner_radius(8)
                .paint_at(ui, destination);
            true
        }
        state => {
            if url.is_none() {
                return false;
            }
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                if matches!(state, LoadImage::Loading) {
                    t("common.states.loading")
                } else {
                    t("native.imageMissing")
                },
                egui::FontId::proportional(11.0),
                SECONDARY,
            );
            false
        }
    }
}
