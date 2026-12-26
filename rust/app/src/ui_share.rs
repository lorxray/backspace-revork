use crate::i18n::t;
use std::time::Duration;

use eframe::egui::{
    self, Align, Align2, Button, Color32, Context, Frame, Id, Layout, Margin, Rect, RichText,
    ScrollArea, Sense, Stroke, TextEdit, TextureHandle, Ui, UiBuilder, WidgetInfo, WidgetType,
    vec2,
};
use livekit::options::VideoCodec;
use tokio::{sync::watch, task::JoinHandle};

use crate::{
    App,
    screen_capture::{self, Monitor, ScreenSelection, Window},
    screen_share::Config,
    ui::{ACCENT, ONLINE, SECONDARY, TEXT, semibold},
    ui_style::{self, Icon},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Monitor(usize),
    Window(usize),
}

pub(crate) struct Setup {
    replacing: bool,
    monitors: Vec<Monitor>,
    windows: Vec<Window>,
    windows_tab: bool,
    settings: bool,
    query: String,
    selected: Option<Source>,
    preview: Option<Preview>,
    texture: Option<TextureHandle>,
    error: Option<String>,
}

struct Preview {
    task: JoinHandle<()>,
    latest: watch::Receiver<Option<egui::ColorImage>>,
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Setup {
    pub(crate) fn open(replacing: bool) -> Self {
        let monitors = screen_capture::monitors().unwrap_or_default();
        let windows = screen_capture::windows().unwrap_or_default();
        Self {
            replacing,
            monitors,
            windows,
            windows_tab: false,
            settings: false,
            query: String::new(),
            selected: None,
            preview: None,
            texture: None,
            error: None,
        }
    }

    fn label(&self, source: Source) -> &str {
        match source {
            Source::Monitor(index) => self.monitors[index].label(),
            Source::Window(index) => &self.windows[index].title,
        }
    }

    fn prepare(
        &self,
        source: Source,
    ) -> Result<ScreenSelection, screen_capture::ScreenCaptureError> {
        match source {
            Source::Monitor(index) => self.monitors[index].select(),
            Source::Window(index) => self.windows[index].select(),
        }
    }

    fn cancel_preview(&mut self) {
        self.preview = None;
        self.texture = None;
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.cancel_preview();
    }
}

#[derive(Default)]
enum Action {
    #[default]
    None,
    Close,
    Pick(Source),
    ChooseInWindows,
    Start,
}

pub(crate) fn render(ctx: &Context, app: &mut App) {
    let audio_allowed = app.can_share_screen(true);
    let allowed = app.can_share_screen(false);
    let Some(setup) = app.share_setup.as_mut() else {
        return;
    };
    if !allowed {
        app.share_setup = None;
        return;
    }
    if let Some(preview) = &mut setup.preview {
        if preview.latest.has_changed().unwrap_or(true) {
            if let Some(image) = preview.latest.borrow_and_update().clone() {
                if let Some(texture) = &mut setup.texture {
                    texture.set(image, egui::TextureOptions::LINEAR);
                } else {
                    setup.texture = Some(ctx.load_texture(
                        "share-preview",
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            } else {
                setup.texture = None;
            }
        }
        if preview.task.is_finished() {
            setup.preview = None;
        }
    }
    let dialog = dialog(
        ctx,
        setup,
        &mut app.share_config,
        &mut app.share_system_audio,
        audio_allowed,
    );
    if dialog.should_close() || matches!(dialog.inner, Action::Close) {
        app.share_setup = None;
    } else {
        match dialog.inner {
            Action::Start => {
                let Some(source) = setup.selected else { return };
                match setup.prepare(source) {
                    Ok(selection) => {
                        let audio =
                            audio_allowed && app.share_system_audio && selection.is_monitor();
                        app.share_setup = None;
                        app.start_screen_share(selection, audio);
                    }
                    Err(error) => setup.error = Some(error.to_string()),
                }
            }
            Action::Pick(source) => match setup.prepare(source) {
                Ok(selection) => {
                    setup.selected = Some(source);
                    setup.error = None;
                    setup.cancel_preview();
                    let ctx = ctx.clone();
                    let (sender, latest) = watch::channel(None);
                    let task = app.runtime.spawn(async move {
                        preview(selection, &sender, &ctx).await;
                        let _ = sender.send(None);
                        ctx.request_repaint();
                    });
                    setup.preview = Some(Preview { task, latest });
                }
                Err(error) => setup.error = Some(error.to_string()),
            },
            Action::ChooseInWindows => app.choose_window(),
            Action::None | Action::Close => {}
        }
    }
}

fn dialog(
    ctx: &Context,
    setup: &mut Setup,
    config: &mut Config,
    audio: &mut bool,
    audio_allowed: bool,
) -> egui::ModalResponse<Action> {
    egui::Modal::new(Id::new("stream-setup"))
        .frame(ui_style::modal_frame(ctx).inner_margin(Margin::same(14)))
        .show(ctx, |ui| {
            let size = ctx.content_rect().size();
            let width = (size.x - 62.0).clamp(280.0, 1200.0);
            ui.set_width(width);
            let top = ui.cursor().top();
            let mut action = heading(ui, setup);
            ui_style::rule(ui);
            let settings_width = 306.0;
            let wide = width >= 690.0;
            let footer = 82.0;
            let summary = if setup.selected.is_some() || setup.error.is_some() {
                26.0
            } else {
                0.0
            };
            let body_height =
                (size.y - (ui.cursor().top() - top) - footer - summary).clamp(32.0, 680.0);
            let source_width = if wide && setup.settings {
                width - settings_width - ui.spacing().item_spacing.x
            } else {
                width
            };
            let (body_rect, _) = ui.allocate_exact_size(vec2(width, body_height), Sense::hover());
            let mut body = ui.new_child(
                UiBuilder::new()
                    .id_salt("source-panes")
                    .max_rect(body_rect)
                    .layout(Layout::left_to_right(Align::Min)),
            );
            body.set_clip_rect(body.clip_rect().intersect(body_rect));
            {
                let ui = &mut body;
                if !setup.settings || wide {
                    ui.allocate_ui_with_layout(
                        vec2(source_width, body_height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(source_width);
                            if let Some(source) = sources(ui, setup, body_height) {
                                action = Action::Pick(source);
                            }
                        },
                    );
                }
                if setup.settings {
                    let pane_width = if wide { settings_width } else { width };
                    ui.allocate_ui_with_layout(
                        vec2(pane_width, body_height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(pane_width);
                            options(ui, setup, config, audio, body_height, audio_allowed);
                        },
                    );
                }
            }
            if let Some(error) = &setup.error {
                ui.add(egui::Label::new(RichText::new(error).color(crate::ui::DANGER)).truncate())
                    .on_hover_text(error);
            } else if let Some(source) = setup.selected {
                ui.add_space(2.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "{}  ·  {}",
                            t("native.readyToStart"),
                            setup.label(source)
                        ))
                        .font(semibold(13.0))
                        .color(ONLINE),
                    )
                    .truncate(),
                );
            }
            ui_style::rule(ui);
            ui.allocate_ui_with_layout(
                vec2(width, 37.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    let start = if setup.replacing {
                        t("voice.screenPicker.replaceTitle")
                    } else {
                        t("voice.screenPicker.start")
                    };
                    if ui_style::primary(ui, start, setup.selected.is_some()).clicked() {
                        action = Action::Start;
                    }
                    if ui_style::tab(ui, t("common.actions.cancel"), false).clicked() {
                        action = Action::Close;
                    }
                    let label = if setup.replacing {
                        t("native.shareSound")
                    } else if width < 465.0 {
                        t("common.labels.settings")
                    } else {
                        t("voice.streamSettings.title")
                    };
                    if ui_style::tab(ui, label, setup.settings).clicked() {
                        setup.settings = !setup.settings;
                    }
                },
            );
            action
        })
}

async fn preview(
    selection: ScreenSelection,
    sender: &watch::Sender<Option<egui::ColorImage>>,
    ctx: &Context,
) {
    let Ok(mut capture) = selection.start(8) else {
        return;
    };
    while let Ok(Ok(Some(frame))) =
        tokio::time::timeout(Duration::from_secs(2), capture.next_frame()).await
    {
        if let Some(image) = preview_image(frame) {
            if sender.send(Some(image)).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    }
}

fn preview_image(frame: screen_capture::ScreenFrame) -> Option<egui::ColorImage> {
    let mut rgba = frame.bgra;
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    let original = image::RgbaImage::from_raw(frame.width, frame.height, rgba)?;
    let thumbnail = image::DynamicImage::ImageRgba8(original)
        .thumbnail(560, 320)
        .into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [thumbnail.width() as usize, thumbnail.height() as usize],
        thumbnail.as_raw(),
    ))
}

fn heading(ui: &mut Ui, setup: &mut Setup) -> Action {
    let mut action = Action::None;
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(width, 30.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            if ui_style::icon_button(
                ui,
                Icon::Close,
                t("common.actions.close"),
                [27.0, 27.0],
                true,
            )
            .clicked()
            {
                action = Action::Close;
            }
            let rect = ui.available_rect_before_wrap();
            ui.painter().with_clip_rect(rect).text(
                rect.left_center(),
                Align2::LEFT_CENTER,
                if setup.replacing {
                    t("voice.screenPicker.replaceTitle")
                } else {
                    t("voice.controls.shareScreen")
                },
                semibold(22.0),
                TEXT,
            );
        },
    );
    let hint = if setup.replacing {
        t("native.sourceChanging")
    } else {
        t("voice.screenPicker.subtitle")
    };
    ui.add(egui::Label::new(RichText::new(hint).color(SECONDARY)).truncate());
    ui.allocate_ui_with_layout(
        vec2(width, 34.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            if pill(
                ui,
                &format!(
                    "{}  {}",
                    t("voice.screenPicker.tabs.screens"),
                    setup.monitors.len()
                ),
                !setup.windows_tab,
            ) {
                setup.windows_tab = false;
            }
            if pill(
                ui,
                &format!(
                    "{}  {}",
                    t("voice.screenPicker.tabs.windows"),
                    setup.windows.len()
                ),
                setup.windows_tab,
            ) {
                setup.windows_tab = true;
            }
            if setup.windows_tab {
                let windows_label = if width >= 580.0 {
                    t("native.windowsPicker")
                } else {
                    "Windows…"
                };
                let search_width = (ui.available_width()
                    - if width >= 580.0 { 145.0 } else { 104.0 })
                .clamp(62.0, 240.0);
                ui.add(
                    TextEdit::singleline(&mut setup.query)
                        .hint_text(t("voice.screenPicker.searchWindows"))
                        .desired_width(search_width),
                );
                if ui_style::tab(ui, windows_label, false).clicked() {
                    action = Action::ChooseInWindows;
                }
            }
        },
    );
    action
}

fn sources(ui: &mut Ui, setup: &Setup, height: f32) -> Option<Source> {
    let entries: Vec<_> = if setup.windows_tab {
        let query = setup.query.trim().to_lowercase();
        setup
            .windows
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                (query.is_empty() || item.title.to_lowercase().contains(&query))
                    .then_some(Source::Window(index))
            })
            .collect()
    } else {
        (0..setup.monitors.len()).map(Source::Monitor).collect()
    };
    Frame::NONE
        .fill(Color32::from_rgb(12, 12, 17))
        .corner_radius(9)
        .stroke(Stroke::new(1.0_f32, ui_style::BORDER))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ScrollArea::vertical()
                .max_height((height - 18.0).max(12.0))
                .auto_shrink([false, false])
                .id_salt(setup.windows_tab)
                .show(ui, |ui| {
                    let columns = ((ui.available_width() / 192.0) as usize).clamp(1, 3);
                    let width =
                        (ui.available_width() - 8.0 * (columns - 1) as f32) / columns as f32;
                    let mut chosen = None;
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    for row in entries.chunks(columns) {
                        ui.horizontal(|ui| {
                            for &source in row {
                                if source_card(ui, setup, source, width) {
                                    chosen = Some(source);
                                }
                            }
                        });
                    }
                    if entries.is_empty() {
                        ui.label(RichText::new(t("native.noSources")).color(SECONDARY));
                    }
                    chosen
                })
                .inner
        })
        .inner
}

fn source_card(ui: &mut Ui, setup: &Setup, source: Source, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, (width * 0.56).min(180.0) + 32.0),
        Sense::click(),
    );
    let picked = setup.selected == Some(source);
    let name = setup.label(source);
    response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, picked, name));
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, 7, ui_style::CARD);
        let picture = Rect::from_min_max(rect.min + vec2(4.0, 4.0), rect.max - vec2(4.0, 32.0));
        ui.painter().rect_filled(picture, 5, ui_style::PANEL);
        if let Some(texture) = setup.texture.as_ref().filter(|_| picked) {
            let size = texture.size_vec2();
            let factor = (picture.width() / size.x).min(picture.height() / size.y);
            egui::Image::new(texture)
                .paint_at(ui, Rect::from_center_size(picture.center(), size * factor));
        } else {
            let message = if picked && setup.preview.is_some() {
                t("native.previewLoading")
            } else if picked {
                t("native.previewMissing")
            } else if matches!(source, Source::Window(_)) {
                t("voice.screenPicker.kind.window")
            } else {
                t("voice.connectionInfo.source.screen")
            };
            ui.painter().text(
                picture.center(),
                Align2::CENTER_CENTER,
                message,
                semibold(13.0),
                ui_style::MUTED,
            );
        }
        let caption = Rect::from_min_max(
            rect.left_bottom() + vec2(10.0, -30.0),
            rect.right_bottom() - vec2(8.0, 2.0),
        );
        ui.painter().with_clip_rect(caption).text(
            caption.left_center(),
            Align2::LEFT_CENTER,
            name,
            semibold(13.0),
            TEXT,
        );
        if picked || response.hovered() || response.has_focus() {
            ui_style::outline(ui, rect, 7.into(), if picked { ACCENT } else { SECONDARY });
        }
    }
    response.on_hover_text(name).clicked()
}

fn options(
    ui: &mut Ui,
    setup: &Setup,
    config: &mut Config,
    audio: &mut bool,
    height: f32,
    audio_allowed: bool,
) {
    let monitor = matches!(setup.selected, Some(Source::Monitor(_)));
    ScrollArea::vertical()
        .id_salt("share-options")
        .max_height(height)
        .show(ui, |ui| {
            let title = if setup.replacing {
                t("voice.streamSettings.systemAudio")
            } else {
                t("voice.streamSettings.title")
            };
            ui.label(RichText::new(title).font(semibold(16.0)));
            ui_style::rule(ui);
            if !setup.replacing {
                option_group(
                    ui,
                    t("voice.streamSettings.resolution"),
                    &mut config.resolution,
                    &[
                        (540, "540p"),
                        (720, "720p"),
                        (1080, "1080p"),
                        (1440, "1440p"),
                        (2160, "4K"),
                        (0, "Native"),
                    ],
                );
                option_group(
                    ui,
                    t("voice.streamSettings.frameRate"),
                    &mut config.fps,
                    &[(30, "30"), (45, "45"), (60, "60")],
                );
                option_group(
                    ui,
                    t("voice.streamSettings.contentMode"),
                    &mut config.text,
                    &[
                        (false, t("voice.streamSettings.mode.gaming")),
                        (true, t("voice.streamSettings.mode.text")),
                    ],
                );
                option_group(
                    ui,
                    t("voice.streamSettings.codec"),
                    &mut config.codec,
                    &[
                        (VideoCodec::VP9, "VP9"),
                        (VideoCodec::H264, "H264"),
                        (VideoCodec::VP8, "VP8"),
                    ],
                );
                let mut manual = config.bitrate.is_some();
                option_group(
                    ui,
                    t("voice.streamSettings.bitrate"),
                    &mut manual,
                    &[
                        (false, t("voice.streamSettings.auto")),
                        (true, t("voice.streamSettings.custom")),
                    ],
                );
                if manual {
                    let mut value = config.bitrate.unwrap_or(15);
                    ui.add(egui::Slider::new(&mut value, 2..=30).suffix(t("native.mbps")));
                    config.bitrate = Some(value);
                } else {
                    config.bitrate = None;
                }
            }
            ui.add_enabled(
                monitor && audio_allowed,
                egui::Checkbox::new(audio, t("voice.streamSettings.systemAudio")),
            );
            let description = if monitor {
                t("native.shareAudioNote")
            } else {
                t("native.screenAudioOnly")
            };
            ui.label(RichText::new(description).size(12.0).color(SECONDARY));
        });
}

fn option_group<T: Copy + PartialEq>(
    ui: &mut Ui,
    title: &str,
    value: &mut T,
    choices: &[(T, &str)],
) {
    ui.add_space(5.0);
    ui.label(RichText::new(title).color(SECONDARY).size(12.0));
    ui.horizontal_wrapped(|ui| {
        for &(choice, label) in choices {
            if pill(ui, label, *value == choice) {
                *value = choice;
            }
        }
    });
}

fn pill(ui: &mut Ui, label: &str, selected: bool) -> bool {
    ui.add(
        Button::new(
            RichText::new(label)
                .font(semibold(13.0))
                .color(if selected { TEXT } else { SECONDARY }),
        )
        .fill(if selected { ACCENT } else { ui_style::ELEVATED })
        .stroke(Stroke::NONE)
        .corner_radius(16)
        .min_size(vec2(52.0, 30.0)),
    )
    .clicked()
}

#[cfg(test)]
#[test]
fn source_and_quality_panes_fit_small_and_large_windows() {
    for (width, height) in [(426.0, 280.0), (768.0, 480.0), (1280.0, 900.0)] {
        let ctx = Context::default();
        crate::ui::configure(&ctx);
        let mut setup = Setup {
            replacing: false,
            monitors: Vec::new(),
            windows: Vec::new(),
            windows_tab: true,
            settings: false,
            query: String::new(),
            selected: None,
            preview: None,
            texture: None,
            error: None,
        };
        let mut config = Config::default();
        let mut audio = false;
        for settings in [false, true] {
            setup.settings = settings;
            for _ in 0..3 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(width, height),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        dialog(ctx, &mut setup, &mut config, &mut audio, true);
                    },
                );
            }
            let panel = ctx
                .memory(|memory| memory.area_rect(Id::new("stream-setup")))
                .unwrap();
            assert!(
                ctx.content_rect().expand(1.0).contains_rect(panel),
                "{panel:?} at {width}×{height}, settings={settings}"
            );
        }
    }
}
