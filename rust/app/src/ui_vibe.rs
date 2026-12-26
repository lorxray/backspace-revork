use crate::i18n::t;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, Context, Frame, Id, Layout, Margin, Rect, RichText, ScrollArea, Sense,
    Stroke, TextEdit, Ui, UiBuilder, WidgetInfo, WidgetType, pos2, vec2,
};
use url::Url;

use crate::{
    App,
    gifs::{CATEGORIES, safe_https},
    ui::{ACCENT, DANGER, SECONDARY, TEXT, semibold},
    ui_gifs,
    ui_style::{self, Icon},
};

pub(crate) fn render(ctx: &Context, app: &mut App) {
    let mut submit = None;
    let mut close = false;
    let dialog = egui::Modal::new(Id::new("voice-vibe"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            let size = ctx.content_rect().size();
            let width = (size.x - 58.0).clamp(220.0, 690.0);
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 9.0;
            let top = ui.cursor().top();
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("voice.vibe.set")).font(semibold(22.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
            let description = "Выберите GIF для голосового канала. \
                               Карточка видна, пока вы подключены к этому войсу.";
            ui.label(RichText::new(description).size(15.0).color(SECONDARY));
            ui.allocate_ui_with_layout(
                vec2(width, 36.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    if ui_style::tab(ui, t("voice.vibe.gifTab"), !app.gif_picker.link_tab).clicked()
                    {
                        app.gif_picker.link_tab = false;
                    }
                    if ui_style::tab(ui, t("voice.vibe.linkTab"), app.gif_picker.link_tab).clicked()
                    {
                        app.gif_picker.link_tab = true;
                    }
                },
            );
            let available_height = (size.y - 56.0 - (ui.cursor().top() - top)).clamp(50.0, 610.0);
            let (body, _) = ui.allocate_exact_size(vec2(width, available_height), Sense::hover());
            let mut content = ui.new_child(UiBuilder::new().id_salt("vibe-body").max_rect(body));
            content.set_clip_rect(body.intersect(ui.clip_rect()));
            ScrollArea::vertical()
                .id_salt(("vibe-dialog-body", app.gif_picker.link_tab))
                .max_height(available_height)
                .auto_shrink([false, app.gif_picker.link_tab])
                .show(&mut content, |ui| {
                    ui.add_enabled_ui(!app.gif_picker.saving, |ui| {
                        submit = if app.gif_picker.link_tab {
                            link(ui, app, available_height)
                        } else {
                            selection(ui, app, available_height)
                        };
                    });
                    if app.gif_picker.saving {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Сохраняем…");
                        });
                    } else if let Some(error) = &app.gif_picker.error {
                        ui.label(RichText::new(error).color(DANGER));
                    }
                });
        });
    if (close || dialog.should_close()) && !app.gif_picker.saving {
        app.gif_picker.target = None;
    } else if let Some(url) = submit {
        app.use_gif(Some(&url));
    }
}

fn selection(ui: &mut Ui, app: &mut App, height: f32) -> Option<String> {
    if !app.gif_picker.enabled {
        ui.label(
            RichText::new(
                "На этом сервере поиск GIF отключён. Вставьте ссылку или выберите недавний GIF.",
            )
            .color(SECONDARY),
        );
        return recent(ui, app, height);
    }
    app.load_gif_categories();
    let mut submitted = None;
    let mut search = false;
    let mut more = false;
    Frame::NONE
        .stroke(Stroke::new(1.0_f32, ui_style::BORDER))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let input = ui.add(
                TextEdit::singleline(&mut app.gif_picker.query)
                    .hint_text(t("chat.gif.searchPlaceholder"))
                    .margin(vec2(12.0, 8.0))
                    .desired_width(f32::INFINITY),
            );
            let has_query = !app.gif_picker.query.trim().is_empty();
            if input.changed() {
                app.gif_picker.clear_results();
                app.gif_picker.query_due =
                    has_query.then(|| Instant::now() + Duration::from_millis(350));
            }
            if let Some(due) = app.gif_picker.query_due {
                let wait = due.saturating_duration_since(Instant::now());
                search |= wait.is_zero();
                ui.ctx().request_repaint_after(wait);
            }
            search |= has_query
                && input.lost_focus()
                && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if has_query && ui_style::tab(ui, "‹  К категориям", false).clicked() {
                app.gif_picker.query.clear();
                app.gif_picker.clear_results();
                search = false;
            }
            let has_query = !app.gif_picker.query.trim().is_empty();
            let galleries = !has_query && !app.preferences.recent_voice_gifs.is_empty();
            let gallery_height = (height * if galleries { 0.68 } else { 0.88 } - 60.0).max(52.0);
            let tiles = ScrollArea::vertical()
                .id_salt(if has_query {
                    "vibe-results"
                } else {
                    "vibe-categories"
                })
                .max_height(gallery_height)
                .auto_shrink([false, true]);
            tiles.show(ui, |ui| {
                if has_query {
                    submitted = gallery(
                        ui,
                        app,
                        app.gif_picker.results.iter().map(|gif| {
                            (
                                gif.title.as_str(),
                                gif.preview_url.as_str(),
                                gif.url.as_str(),
                            )
                        }),
                    );
                    if app.gif_picker.busy || app.gif_picker.query_due.is_some() {
                        ui.spinner();
                    } else if app.gif_picker.results.is_empty()
                        && app.gif_picker.error.is_none()
                        && !search
                    {
                        ui.label(RichText::new(t("chat.gif.noResults")).color(SECONDARY));
                    }
                    if !app.gif_picker.next.is_empty() {
                        more = ui
                            .add_enabled(
                                !app.gif_picker.busy,
                                egui::Button::new(t("native.moreGifs")),
                            )
                            .clicked();
                    }
                } else if let Some(query) = categories(ui, app) {
                    app.gif_picker.query = query.into();
                    app.gif_picker.clear_results();
                    search = true;
                }
            });
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(t("chat.gif.attribution"))
                            .size(11.0)
                            .color(ui_style::MUTED),
                    );
                });
            });
        });
    if search || more {
        app.search_gifs(more && !search);
    }
    submitted.or_else(|| {
        if app.gif_picker.query.trim().is_empty() {
            recent(ui, app, (height * 0.28).max(56.0))
        } else {
            None
        }
    })
}

fn link(ui: &mut Ui, app: &mut App, height: f32) -> Option<String> {
    let response = ui.add(
        TextEdit::singleline(&mut app.gif_picker.link)
            .hint_text("HTTPS-ссылка на GIF или изображение")
            .margin(vec2(12.0, 9.0))
            .desired_width(f32::INFINITY),
    );
    let url = safe_https(&app.gif_picker.link);
    let available = ui.available_width();
    let ready = if let Some(url) = &url {
        let (rect, _) = ui.allocate_exact_size(
            vec2(available, (height - 75.0).clamp(55.0, 190.0)),
            Sense::hover(),
        );
        ui_gifs::paint(ui, app, Some(url), rect, false, true)
    } else {
        false
    };
    let save = ui
        .horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui_style::primary(ui, t("common.actions.save"), ready).clicked()
            })
            .inner
        })
        .inner;
    (ready
        && (save || response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter))))
    .then(|| app.gif_picker.link.clone())
}

fn recent(ui: &mut Ui, app: &App, height: f32) -> Option<String> {
    if app.preferences.recent_voice_gifs.is_empty() {
        return None;
    }
    ui.label(
        RichText::new(t("voice.vibe.recent"))
            .font(semibold(13.0))
            .color(SECONDARY),
    );
    ScrollArea::vertical()
        .id_salt("vibe-recent")
        .max_height(height)
        .show(ui, |ui| {
            gallery(
                ui,
                app,
                app.preferences
                    .recent_voice_gifs
                    .iter()
                    .map(|url| ("Недавний GIF", url.as_str(), url.as_str())),
            )
        })
        .inner
}

fn categories(ui: &mut Ui, app: &App) -> Option<&'static str> {
    let width = (ui.available_width() - 8.0) / 2.0;
    let mut query = None;
    for (row, group) in CATEGORIES.chunks(2).enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (column, &(title, term)) in group.iter().enumerate() {
                let (rect, response) = tile(ui, width, title);
                if ui.is_rect_visible(rect) {
                    let url = app
                        .gif_picker
                        .category_previews
                        .as_ref()
                        .and_then(|items| items.get(row * 2 + column)?.as_ref())
                        .and_then(|gif| Url::parse(&gif.preview_url).ok());
                    ui_gifs::paint(ui, app, url.as_ref(), rect, true, false);
                    shade(ui, rect);
                    let galley =
                        ui.painter()
                            .layout(title.into(), semibold(14.0), TEXT, width - 16.0);
                    ui.painter().galley(
                        rect.center_bottom() - vec2(galley.size().x * 0.5, galley.size().y + 10.0),
                        galley,
                        TEXT,
                    );
                    if response.hovered() || response.has_focus() {
                        ui_style::outline(ui, rect, 8.into(), ACCENT);
                    }
                }
                if response.clicked() {
                    query = Some(term);
                }
            }
        });
    }
    query
}

fn gallery<'a>(
    ui: &mut Ui,
    app: &App,
    items: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
) -> Option<String> {
    let columns = if ui.available_width() < 300.0 { 2 } else { 3 };
    let width = (ui.available_width() - (columns - 1) as f32 * 8.0) / columns as f32;
    let mut selected = None;
    let mut items = items.peekable();
    while items.peek().is_some() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (title, preview, url) in items.by_ref().take(columns) {
                let (rect, response) = tile(ui, width, title);
                if ui.is_rect_visible(rect) {
                    let preview = safe_https(preview);
                    ui_gifs::paint(ui, app, preview.as_ref(), rect, true, response.hovered());
                    if response.hovered() || response.has_focus() {
                        ui_style::outline(ui, rect, 8.into(), ACCENT);
                    }
                }
                if response.on_hover_text(title).clicked() {
                    selected = Some(url.to_owned());
                }
            }
        });
    }
    selected
}

fn tile(ui: &mut Ui, width: f32, title: &str) -> (Rect, egui::Response) {
    let (rect, response) = ui.allocate_exact_size(vec2(width, width * 9.0 / 16.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
    (rect, response)
}

fn shade(ui: &Ui, rect: Rect) {
    let mut mesh = egui::Mesh::default();
    for (point, alpha) in [
        (rect.left_top() + vec2(7.0, 0.0), 32),
        (rect.right_top() - vec2(7.0, 0.0), 32),
        (pos2(rect.left(), rect.bottom() - 8.0), 194),
        (pos2(rect.right(), rect.bottom() - 8.0), 194),
        (rect.left_bottom() + vec2(8.0, 0.0), 212),
        (rect.right_bottom() - vec2(8.0, 0.0), 212),
    ] {
        mesh.colored_vertex(point, Color32::from_black_alpha(alpha));
    }
    for i in [0, 2] {
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}
