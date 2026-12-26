use crate::i18n::t;
use eframe::egui::{
    self, Align2, Button, Color32, Margin, Rect, RichText, ScrollArea, Sense, Ui, WidgetInfo,
    WidgetType, vec2,
};

use crate::{
    audio_devices::AudioDevice,
    microphone,
    ui::{DANGER, SECONDARY, TEXT, semibold},
    ui_style::{self, Icon},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    All,
    Input,
    Output,
}

pub(crate) struct State<'a> {
    pub(crate) inputs: &'a [AudioDevice],
    pub(crate) outputs: &'a [AudioDevice],
    pub(crate) default_input: Option<&'a str>,
    pub(crate) default_output: Option<&'a str>,
    pub(crate) input: Option<&'a str>,
    pub(crate) output: Option<&'a str>,
    pub(crate) loading: bool,
    pub(crate) can_select: bool,
    pub(crate) microphone_status: Option<&'a str>,
    pub(crate) error: Option<&'a str>,
    pub(crate) volume: u16,
    pub(crate) processing: microphone::Preferences,
    pub(crate) level: u16,
    pub(crate) measuring: bool,
}

pub(crate) enum Action {
    Refresh,
    SelectInput(Option<String>),
    SelectOutput(Option<String>),
    InputVolume(u16),
    Processing(microphone::Preferences),
}

pub(crate) fn show(ui: &mut Ui, state: State<'_>, scope: Scope) -> Option<Action> {
    let mut action = None;
    if scope != Scope::Output {
        action = device_row(
            ui,
            t("settings.voice.input.title"),
            state.inputs,
            state.input,
            state.default_input,
            state.can_select && !state.loading,
        )
        .map(Action::SelectInput);
        ui_style::rule(ui);
        ui.add_space(5.0);
        let mut volume = state.volume;
        ui.label(RichText::new(t("settings.voice.input.volume.label")).font(semibold(15.0)));
        if ui_style::percent_slider(ui, &mut volume, 200)
            .on_hover_text(format!("{volume}%"))
            .changed()
        {
            action = Some(Action::InputVolume(volume));
        }
        peak_meter(ui, state.level, state.measuring);
        if scope == Scope::All {
            if let Some(status) = state.microphone_status {
                ui.label(RichText::new(status).size(12.0).color(SECONDARY));
            }
            ui.add_space(5.0);
            ui_style::rule(ui);
            ui.label(RichText::new(t("native.micFx")).font(semibold(15.0)));
            let mut processing = state.processing;
            ui.checkbox(
                &mut processing.echo,
                t("settings.voice.processing.echoCancellation.label"),
            );
            ui.checkbox(
                &mut processing.auto_gain,
                t("settings.voice.processing.autoGain.label"),
            );
            ui.checkbox(&mut processing.rnnoise, t("native.denoise"));
            ui.checkbox(&mut processing.gate, t("native.gate"));
            if processing.gate {
                ui.add(
                    egui::Slider::new(&mut processing.gate_db, -80..=0)
                        .suffix(" dBFS")
                        .text(t("native.threshold")),
                );
            }
            if processing != state.processing {
                action = Some(Action::Processing(processing));
            }
            ui_style::rule(ui);
        }
    }
    if scope != Scope::Input {
        action = device_row(
            ui,
            t("settings.voice.output.title"),
            state.outputs,
            state.output,
            state.default_output,
            !state.loading,
        )
        .map(Action::SelectOutput)
        .or(action);
    }
    if let Some(error) = state.error {
        ui.label(RichText::new(error).size(12.0).color(DANGER));
    }
    if scope == Scope::All {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !state.loading,
                    Button::new(t("native.refreshDevices")).frame(false),
                )
                .clicked()
            {
                action = Some(Action::Refresh);
            }
            if state.loading {
                ui.spinner();
            }
        });
    }
    action
}

fn device_row(
    ui: &mut Ui,
    title: &'static str,
    devices: &[AudioDevice],
    selected: Option<&str>,
    default_id: Option<&str>,
    enabled: bool,
) -> Option<Option<String>> {
    let find_name = |id: &str| {
        devices
            .iter()
            .find(|device| device.id == id)
            .map(|device| device.name.as_str())
    };
    let selection = selected.map_or(t("settings.voice.input.device.systemDefault"), |id| {
        find_name(id).unwrap_or(t("native.deviceUnavailable"))
    });
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), 52.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let id = ui.make_persistent_id(("audio-device-list", title));
    let mut expanded = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
    if enabled && response.clicked() {
        expanded = !expanded;
        ui.data_mut(|data| data.insert_temp(id, expanded));
    }
    if enabled && response.hovered() {
        ui.painter()
            .rect_filled(rect.expand2(vec2(5.0, 0.0)), 5, ui_style::ELEVATED);
    }
    let content = Rect::from_min_max(rect.left_top(), rect.right_bottom() - vec2(24.0, 0.0));
    let painter = ui.painter().with_clip_rect(content);
    painter.text(
        content.left_top() + vec2(0.0, 5.0),
        Align2::LEFT_TOP,
        title,
        semibold(15.0),
        TEXT,
    );
    painter.text(
        content.left_top() + vec2(0.0, 26.0),
        Align2::LEFT_TOP,
        selection,
        egui::FontId::proportional(13.0),
        SECONDARY,
    );
    ui_style::paint_icon(
        ui,
        rect.right_center() - vec2(11.0, 0.0),
        if expanded { Icon::Up } else { Icon::Right },
        ui_style::MUTED,
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, title));
    let tooltip = if !enabled && title == t("settings.voice.input.title") {
        t("native.muteToSwitch")
    } else {
        selected
            .or(default_id)
            .and_then(find_name)
            .unwrap_or(selection)
    };
    response.on_hover_text(tooltip);
    if !enabled || !expanded {
        return None;
    }

    let mut chosen = None;
    egui::Frame::NONE
        .fill(ui_style::PANEL)
        .stroke(egui::Stroke::new(1.0_f32, ui_style::BORDER))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(5, 3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ScrollArea::vertical()
                .id_salt(id)
                .max_height(162.0)
                .show(ui, |ui| {
                    if ui
                        .add(
                            Button::selectable(
                                selected.is_none(),
                                t("settings.voice.input.device.systemDefault"),
                            )
                            .min_size(vec2(ui.available_width(), 27.0)),
                        )
                        .clicked()
                    {
                        chosen = Some(None);
                    }
                    for device in devices {
                        if ui
                            .add(
                                Button::selectable(
                                    selected == Some(device.id.as_str()),
                                    &device.name,
                                )
                                .truncate()
                                .min_size(vec2(ui.available_width(), 27.0)),
                            )
                            .on_hover_text(&device.name)
                            .clicked()
                        {
                            chosen = Some(Some(device.id.clone()));
                        }
                    }
                });
        });
    if chosen.is_some() {
        ui.data_mut(|data| data.insert_temp(id, false));
    }
    chosen
}

fn peak_meter(ui: &mut Ui, level: u16, measuring: bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    let width = ((rect.width() - 19.0 * 3.0) / 20.0).max(0.0);
    let active = u32::from(level) * 20 / 1000;
    for index in 0..20 {
        let origin = rect.left_top() + vec2(index as f32 * (width + 3.0), 0.0);
        ui.painter().rect_filled(
            Rect::from_min_size(origin, vec2(width, 7.0)),
            1,
            if index < active {
                Color32::from_rgb(138, 132, 160)
            } else {
                Color32::from_rgb(54, 54, 66)
            },
        );
    }
    if measuring {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(40));
    } else {
        response.on_hover_text(t("native.micMeter"));
    }
}
