use eframe::egui::{Button, ComboBox, RichText, Ui};

use crate::{
    audio_devices::AudioDevice,
    ui::{DANGER, SECONDARY, semibold},
};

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
}

pub(crate) enum Action {
    Refresh,
    SelectInput(Option<String>),
    SelectOutput(Option<String>),
}

const SYSTEM_DEFAULT: &str = "По умолчанию в Windows";
const MISSING_DEVICE: &str = "Устройство недоступно";

pub(crate) fn show(ui: &mut Ui, state: State<'_>) -> Option<Action> {
    let enabled = state.can_select && !state.loading;
    let input = device_selector(
        ui,
        "Микрофон",
        state.inputs,
        state.input,
        state.default_input,
        enabled,
    );
    if let Some(status) = state.microphone_status {
        ui.label(RichText::new(status).color(SECONDARY));
    } else if !state.loading && state.error.is_none() && state.inputs.is_empty() {
        ui.label(RichText::new("Windows не обнаружила микрофоны.").color(SECONDARY));
    }

    ui.add_space(4.0);
    let output = device_selector(
        ui,
        "Устройство вывода",
        state.outputs,
        state.output,
        state.default_output,
        enabled,
    );
    if !state.loading && state.error.is_none() && state.outputs.is_empty() {
        ui.label(RichText::new("Windows не обнаружила устройства вывода.").color(SECONDARY));
    }

    if let Some(error) = state.error {
        ui.label(RichText::new(error).color(DANGER));
    }

    ui.add_space(8.0);
    let refresh = ui
        .horizontal(|ui| {
            let clicked = ui
                .add_enabled(!state.loading, Button::new("Обновить устройства"))
                .clicked();
            if state.loading {
                ui.spinner();
            }
            clicked
        })
        .inner;

    input
        .map(Action::SelectInput)
        .or(output.map(Action::SelectOutput))
        .or(refresh.then_some(Action::Refresh))
}

fn device_selector(
    ui: &mut Ui,
    label: &'static str,
    devices: &[AudioDevice],
    selected: Option<&str>,
    default_id: Option<&str>,
    enabled: bool,
) -> Option<Option<String>> {
    let label_response = ui.label(RichText::new(label).font(semibold(13.0)));
    let find_name = |id: &str| {
        devices
            .iter()
            .find(|device| device.id == id)
            .map(|device| device.name.as_str())
    };
    let default_text = default_id.and_then(find_name).map_or_else(
        || SYSTEM_DEFAULT.to_owned(),
        |name| format!("{SYSTEM_DEFAULT} · {name}"),
    );
    let selected_text = match selected {
        Some(id) => find_name(id).unwrap_or(MISSING_DEVICE),
        None => &default_text,
    };

    let mut result = None;
    ui.add_enabled_ui(enabled, |ui| {
        let combo = ComboBox::from_id_salt(label)
            .width(ui.available_width())
            .height(170.0)
            .truncate()
            .selected_text(selected_text)
            .show_ui(ui, |ui| {
                if ui
                    .add(Button::selectable(selected.is_none(), &default_text).truncate())
                    .on_hover_text(&default_text)
                    .clicked()
                    && selected.is_some()
                {
                    result = Some(None);
                }
                for device in devices {
                    let current = selected == Some(device.id.as_str());
                    ui.push_id(&device.id, |ui| {
                        if ui
                            .add(Button::selectable(current, &device.name).truncate())
                            .on_hover_text(&device.name)
                            .clicked()
                            && !current
                        {
                            result = Some(Some(device.id.clone()));
                        }
                    });
                }
            });
        combo
            .response
            .labelled_by(label_response.id)
            .on_hover_text(selected_text);
    });
    result
}
