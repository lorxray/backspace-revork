use crate::i18n::t;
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

#[derive(Clone, Copy)]
pub(crate) struct Zoom {
    scale: f32,
    pan: Vec2,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            scale: 1.,
            pan: Vec2::ZERO,
        }
    }
}

impl Zoom {
    fn set(&mut self, scale: f32, anchor: Vec2) {
        let scale = scale.clamp(1.0, 4.0);
        self.pan = if scale == 1.0 {
            Vec2::ZERO
        } else {
            anchor - (anchor - self.pan) * (scale / self.scale)
        };
        self.scale = scale;
    }

    fn fit(&mut self, bounds: Rect, original: Vec2) -> Rect {
        let fit = (bounds.width() / original.x).min(bounds.height() / original.y);
        let size = original * fit * self.scale;
        let limit = ((size - bounds.size()) * 0.5).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-limit, limit);
        Rect::from_center_size(bounds.center() + self.pan, size)
    }

    fn controls(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            if ui
                .add_enabled(self.scale > 1., Button::new("−"))
                .on_hover_text(t("native.zoomOut"))
                .clicked()
            {
                self.set(self.scale - 0.25, Vec2::ZERO);
            }
            if ui
                .button(format!("{:.0}%", self.scale * 100.))
                .on_hover_text(t("native.zoomReset"))
                .clicked()
            {
                *self = Self::default();
            }
            if ui
                .add_enabled(self.scale < 4., Button::new("+"))
                .on_hover_text(t("native.zoomIn"))
                .clicked()
            {
                self.set(self.scale + 0.25, Vec2::ZERO);
            }
        });
    }
}

#[derive(Default)]
pub(crate) struct Viewer {
    pub(crate) zoom: Zoom,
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
                t("spaces.permissions.names.stream")
            } else {
                t("settings.voice.video.camera.label")
            },
            |offer| &offer.name,
        )
        .to_owned();
    let previous = app.stream_viewer.playback;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(name).font(semibold(14.0)).color(TEXT));
        if ui
            .button(t("native.toCall"))
            .on_hover_text(t("voice.stream.stopWatching"))
            .clicked()
        {
            app.watch_video(None);
            return;
        }
        let label = if app.stream_viewer.fullscreen {
            t("voice.controls.exitFullscreen")
        } else {
            t("voice.controls.fullscreen")
        };
        if ui.button(label).clicked() {
            app.set_stream_fullscreen(!app.stream_viewer.fullscreen);
        }
        app.stream_viewer.zoom.controls(ui);
        if stream {
            ui.toggle_value(
                &mut app.stream_viewer.playback.mute_stream,
                t("native.silent"),
            )
            .on_hover_text(t("voice.stream.mute"));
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
                .on_hover_text(t("voice.viewerQuality.title"));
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
        VideoQuality::High => t("native.high"),
        VideoQuality::Medium => t("voice.viewerQuality.medium"),
        VideoQuality::Low => t("native.low"),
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
        .map_or_else(
            || t("spaces.permissions.names.stream").to_owned(),
            |offer| offer.name.clone(),
        );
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
                            .on_hover_text(t("voice.stream.watch"))
                            .clicked()
                        {
                            app.home = crate::navigation::Home::Friends;
                            app.viewing_voice = true;
                        }
                        if ui
                            .add(
                                Button::new(if collapsed { "+" } else { "−" })
                                    .min_size(vec2(24.0, 25.0)),
                            )
                            .on_hover_text(if collapsed {
                                t("native.showMini")
                            } else {
                                t("native.hideMini")
                            })
                            .clicked()
                        {
                            app.stream_viewer.minimized = !app.stream_viewer.minimized;
                        }
                        if ui
                            .add(Button::new("×").min_size(vec2(24.0, 25.0)))
                            .on_hover_text(t("voice.stream.stopWatching"))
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
    if size.min_elem() <= 0. {
        return;
    }
    let (rect, response) = ui.allocate_exact_size(
        size,
        if mini {
            Sense::hover()
        } else {
            Sense::click_and_drag()
        },
    );
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 5, Color32::from_rgb(12, 12, 17));
    if let Some(texture) = texture(ui.ctx(), app).cloned() {
        if !mini && response.double_clicked() {
            app.set_stream_fullscreen(!app.stream_viewer.fullscreen);
        }
        let mut preview = Zoom::default();
        let zoom = if mini {
            &mut preview
        } else {
            &mut app.stream_viewer.zoom
        };
        if !mini {
            if let Some(pointer) = response.hover_pos() {
                let scroll = ui.input_mut(|input| {
                    if input.modifiers.ctrl || input.modifiers.command {
                        return 0.;
                    }
                    std::mem::take(&mut input.smooth_scroll_delta.y)
                });
                if scroll != 0.0 {
                    zoom.set(
                        zoom.scale * (scroll.clamp(-100., 100.) * 0.002).exp(),
                        pointer - rect.center(),
                    );
                }
            }
            if zoom.scale > 1.0 {
                zoom.pan += response.drag_delta();
                let cursor = if response.dragged() {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::Grab
                };
                response.on_hover_and_drag_cursor(cursor);
            }
        }
        let image_rect = zoom.fit(rect, texture.size_vec2());
        painter.image(
            texture.id(),
            image_rect,
            Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE,
        );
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
        t("native.videoEnded")
    } else if elapsed < deadline {
        ui.ctx().request_repaint_after(deadline - elapsed);
        t("native.videoWaiting")
    } else if app
        .video_offers
        .iter()
        .any(|offer| Some(&offer.target) == app.watched_video.as_ref())
    {
        t("native.noVideo")
    } else if mini {
        t("native.noSource")
    } else {
        t("native.streamUnavailable")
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

#[cfg(test)]
#[test]
fn stream_zoom_keeps_focus_clamps_drag_and_resets() {
    let mut zoom = Zoom::default();
    let bounds = Rect::from_min_size(egui::Pos2::ZERO, vec2(640., 480.));
    let video = vec2(1920., 1080.);
    let original = zoom.fit(bounds, video);
    assert_eq!(original.size(), vec2(640., 360.));
    zoom.set(2., vec2(64., 24.));
    assert_eq!(
        zoom.fit(bounds, video).center(),
        bounds.center() - vec2(64., 24.)
    );
    zoom.pan = vec2(4000., -4000.);
    let dragged = zoom.fit(bounds, video);
    assert_eq!(dragged.left(), bounds.left());
    assert_eq!(dragged.bottom(), bounds.bottom());
    zoom.set(8., Vec2::ZERO);
    assert_eq!(zoom.scale, 4.);
    zoom.set(0., vec2(40., 100.));
    assert_eq!(zoom.fit(bounds, video), original);
}
