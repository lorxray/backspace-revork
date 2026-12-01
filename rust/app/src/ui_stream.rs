use std::time::Duration;

use eframe::egui::{
    self, Align2, Area, Button, Color32, ComboBox, FontId, Frame, Id, Margin, Order, Rect,
    RichText, Sense, Stroke, Ui, Vec2, vec2,
};
use livekit::{prelude::TrackSource, track::VideoQuality};

use crate::{
    App,
    ui::{BORDER, ELEVATED, SECONDARY, TEXT, semibold},
    voice::VideoPlayback,
};

#[derive(Default)]
pub(crate) struct Viewer {
    pub(crate) minimized: bool,
    pub(crate) fullscreen: bool,
    pub(crate) playback: VideoPlayback,
}

pub(crate) fn full(ui: &mut Ui, app: &mut App) {
    let Some(target) = app.watched_video.as_ref() else {
        return;
    };
    let stream = target.source == TrackSource::Screenshare;
    let offer = app
        .video_offers
        .iter()
        .find(|offer| &offer.target == target);
    let quality_selectable = offer.is_some_and(|offer| offer.quality_selectable);
    let name = offer
        .map_or(
            if stream {
                "Трансляция"
            } else {
                "Камера"
            },
            |offer| &offer.name,
        )
        .to_owned();
    let previous = app.stream_viewer.playback;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(name).font(semibold(14.0)).color(TEXT));
        if ui
            .button("К участникам")
            .on_hover_text("Прекратить просмотр")
            .clicked()
        {
            app.watch_video(None);
            return;
        }
        let label = if app.stream_viewer.fullscreen {
            "Выйти из полноэкранного режима"
        } else {
            "На весь экран"
        };
        if ui.button(label).clicked() {
            app.set_stream_fullscreen(!app.stream_viewer.fullscreen);
        }
        if stream {
            ui.toggle_value(&mut app.stream_viewer.playback.mute_stream, "Без звука")
                .on_hover_text("Отключить звук этой трансляции");
        }
        if quality_selectable {
            ComboBox::from_id_salt("stream-max-quality")
                .selected_text(quality_label(app.stream_viewer.playback.max_quality))
                .show_ui(ui, |ui| {
                    for quality in [VideoQuality::High, VideoQuality::Medium, VideoQuality::Low] {
                        ui.selectable_value(
                            &mut app.stream_viewer.playback.max_quality,
                            quality,
                            quality_label(quality),
                        );
                    }
                })
                .response
                .on_hover_text("Максимальное качество трансляции");
        }
    });
    if app.watched_video.is_some() {
        if previous != app.stream_viewer.playback {
            app.sync_video_playback();
        }
        picture(ui, app, ui.available_size(), false);
    }
}

fn quality_label(quality: VideoQuality) -> &'static str {
    match quality {
        VideoQuality::High => "Высокое",
        VideoQuality::Medium => "Среднее",
        VideoQuality::Low => "Низкое",
    }
}

pub(crate) fn mini(ctx: &egui::Context, app: &mut App, bounds: Rect) {
    let Some(target) = app.watched_video.as_ref() else {
        return;
    };
    if bounds.width() < 116.0 || bounds.height() < 60.0 {
        return;
    }
    let bounds = bounds.shrink(8.0);
    let width = bounds.width().min(288.0);
    let height = (width * 9.0 / 16.0).min((bounds.height() * 0.6 - 30.0).max(0.0));
    let collapsed = app.stream_viewer.minimized || height < 42.0;
    let offset = vec2(width, if collapsed { 34.0 } else { height + 42.0 });
    let name = app
        .video_offers
        .iter()
        .find(|offer| &offer.target == target)
        .map_or_else(|| "Трансляция".to_owned(), |offer| offer.name.clone());
    Area::new(Id::new("backspace-stream-mini"))
        .order(Order::Foreground)
        .default_pos(bounds.right_bottom() - offset)
        .constrain_to(bounds)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(ELEVATED)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .inner_margin(Margin::same(5))
                .corner_radius(10)
                .show(ui, |ui| {
                    ui.set_width(width - 12.0);
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.horizontal(|ui| {
                        if ui
                            .add(Button::new("↗").min_size(vec2(24.0, 25.0)))
                            .on_hover_text("Открыть трансляцию")
                            .clicked()
                        {
                            app.viewing_voice = true;
                        }
                        if ui
                            .add(
                                Button::new(if collapsed { "+" } else { "−" })
                                    .min_size(vec2(24.0, 25.0)),
                            )
                            .on_hover_text(if collapsed {
                                "Показать мини-плеер"
                            } else {
                                "Свернуть мини-плеер"
                            })
                            .clicked()
                        {
                            app.stream_viewer.minimized = !app.stream_viewer.minimized;
                        }
                        if ui
                            .add(Button::new("×").min_size(vec2(24.0, 25.0)))
                            .on_hover_text("Прекратить просмотр")
                            .clicked()
                        {
                            app.watch_video(None);
                        }
                        ui.add(egui::Label::new(RichText::new(&name).size(12.0)).truncate());
                    });
                    if !collapsed && app.watched_video.is_some() {
                        picture(ui, app, vec2(width - 12.0, height), true);
                    }
                });
        });
}

fn picture(ui: &mut Ui, app: &mut App, size: Vec2, mini: bool) {
    let size = size.max(Vec2::ZERO);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 5, Color32::from_rgb(12, 12, 17));
    if let Some(texture) = texture(ui.ctx(), app) {
        let original = texture.size_vec2();
        let scale = (rect.width() / original.x).min(rect.height() / original.y);
        let image_rect = Rect::from_center_size(rect.center(), original * scale);
        egui::Image::new(texture).paint_at(ui, image_rect);
        return;
    }

    let elapsed = app
        .video_requested_at
        .map_or(Duration::ZERO, |started| started.elapsed());
    let deadline = Duration::from_secs(7);
    let text = if app
        .video_view
        .as_ref()
        .is_some_and(|view| view.receiver.is_finished())
    {
        "Видеопоток завершён"
    } else if elapsed < deadline {
        ui.ctx().request_repaint_after(deadline - elapsed);
        "Ожидаем видеопоток…"
    } else if app
        .video_offers
        .iter()
        .any(|offer| Some(&offer.target) == app.watched_video.as_ref())
    {
        "Видеопоток пока не поступил"
    } else if mini {
        "Источник недоступен"
    } else {
        "Источник трансляции сейчас недоступен"
    };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(if mini { 12.0 } else { 14.0 }),
        SECONDARY,
    );
}

fn texture<'a>(ctx: &egui::Context, app: &'a mut App) -> Option<&'a egui::TextureHandle> {
    let view = app.video_view.as_mut()?;
    let frame = view.receiver.frame()?;
    if view.texture_revision != frame.revision {
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [frame.width as usize, frame.height as usize],
            &frame.rgba,
        );
        let options = egui::TextureOptions::LINEAR;
        if let Some(texture) = &mut view.texture {
            texture.set(image, options);
        } else {
            view.texture = Some(ctx.load_texture("remote-screen", image, options));
        }
        view.texture_revision = frame.revision;
    }
    view.texture.as_ref()
}
