use livekit::prelude::{PlatformAudio, PlayoutDeviceId, RecordingDeviceId};
use wasapi::{DeviceEnumerator, Direction};
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AudioDevice {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct AudioDevices {
    pub(crate) inputs: Vec<AudioDevice>,
    pub(crate) outputs: Vec<AudioDevice>,
    pub(crate) default_input: Option<String>,
    pub(crate) default_output: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) input: Option<String>,
    pub(crate) output: Option<String>,
}

pub(crate) fn enumerate() -> Result<AudioDevices, String> {
    let audio = PlatformAudio::new()
        .map_err(|error| format!("Не удалось открыть звуковую подсистему Windows. {error}"))?;
    Ok(AudioDevices::read(&audio))
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AudioDeviceError {
    #[error("Устройство {0} Windows по умолчанию не найдено.")]
    DefaultUnavailable(&'static str),
    #[error("Выбранное устройство {0} Windows недоступно.")]
    Unavailable(&'static str),
    #[error("Не удалось выбрать устройство {0} Windows. {1}")]
    Selection(&'static str, #[source] livekit::AudioError),
}

impl AudioDevices {
    pub(crate) fn read(audio: &PlatformAudio) -> Self {
        let inputs = audio
            .recording_devices()
            .map(|device| AudioDevice {
                id: device.id.as_str().to_owned(),
                name: device.name,
            })
            .collect::<Vec<_>>();
        let outputs = audio
            .playout_devices()
            .map(|device| AudioDevice {
                id: device.id.as_str().to_owned(),
                name: device.name,
            })
            .collect::<Vec<_>>();
        let defaults = WindowsDefaults::read();
        let default_input = matching_default(defaults.input.as_deref(), &inputs);
        let default_output = matching_default(defaults.output.as_deref(), &outputs);
        Self {
            inputs,
            outputs,
            default_input,
            default_output,
        }
    }
}

pub(crate) fn set_input(
    audio: &PlatformAudio,
    choice: Option<&str>,
) -> Result<(), AudioDeviceError> {
    let id = resolve_input(audio, choice)?;
    audio
        .set_recording_device(&id)
        .map_err(|error| AudioDeviceError::Selection("ввода", error))
}

pub(crate) fn switch_input(
    audio: &PlatformAudio,
    choice: Option<&str>,
) -> Result<(), AudioDeviceError> {
    let id = resolve_input(audio, choice)?;
    audio
        .switch_recording_device(&id)
        .map_err(|error| AudioDeviceError::Selection("ввода", error))
}

pub(crate) fn set_output(
    audio: &PlatformAudio,
    choice: Option<&str>,
) -> Result<(), AudioDeviceError> {
    let id = resolve_output(audio, choice)?;
    audio
        .set_playout_device(&id)
        .map_err(|error| AudioDeviceError::Selection("вывода", error))
}

pub(crate) fn switch_output(
    audio: &PlatformAudio,
    choice: Option<&str>,
) -> Result<(), AudioDeviceError> {
    let id = resolve_output(audio, choice)?;
    audio
        .switch_playout_device(&id)
        .map_err(|error| AudioDeviceError::Selection("вывода", error))
}

fn resolve_input(
    audio: &PlatformAudio,
    choice: Option<&str>,
) -> Result<RecordingDeviceId, AudioDeviceError> {
    let defaults = choice.is_none().then(WindowsDefaults::read);
    let id = choice
        .or_else(|| {
            defaults
                .as_ref()
                .and_then(|defaults| defaults.input.as_deref())
        })
        .ok_or(AudioDeviceError::DefaultUnavailable("ввода"))?;
    audio
        .recording_devices()
        .find(|device| device.id.as_str().eq_ignore_ascii_case(id))
        .map(|device| device.id)
        .ok_or_else(|| missing(choice, "ввода"))
}

fn resolve_output(
    audio: &PlatformAudio,
    choice: Option<&str>,
) -> Result<PlayoutDeviceId, AudioDeviceError> {
    let defaults = choice.is_none().then(WindowsDefaults::read);
    let id = choice
        .or_else(|| {
            defaults
                .as_ref()
                .and_then(|defaults| defaults.output.as_deref())
        })
        .ok_or(AudioDeviceError::DefaultUnavailable("вывода"))?;
    audio
        .playout_devices()
        .find(|device| device.id.as_str().eq_ignore_ascii_case(id))
        .map(|device| device.id)
        .ok_or_else(|| missing(choice, "вывода"))
}

fn missing(choice: Option<&str>, direction: &'static str) -> AudioDeviceError {
    if choice.is_some() {
        AudioDeviceError::Unavailable(direction)
    } else {
        AudioDeviceError::DefaultUnavailable(direction)
    }
}

fn matching_default(id: Option<&str>, devices: &[AudioDevice]) -> Option<String> {
    let id = id?;
    devices
        .iter()
        .find(|device| device.id.eq_ignore_ascii_case(id))
        .map(|device| device.id.clone())
}

#[derive(Default)]
struct WindowsDefaults {
    input: Option<String>,
    output: Option<String>,
}

impl WindowsDefaults {
    fn read() -> Self {
        let Some(_apartment) = AudioComApartment::enter() else {
            return Self::default();
        };
        let Ok(enumerator) = DeviceEnumerator::new() else {
            return Self::default();
        };
        let device_id = |direction| enumerator.get_default_device(direction).ok()?.get_id().ok();
        Self {
            input: device_id(Direction::Capture),
            output: device_id(Direction::Render),
        }
    }
}

struct AudioComApartment(bool);

impl AudioComApartment {
    fn enter() -> Option<Self> {
        let status = wasapi::initialize_mta();
        if status.is_ok() {
            Some(Self(true))
        } else if status == RPC_E_CHANGED_MODE {
            // The current thread already has another apartment. WASAPI device
            // enumeration can use it without uninitializing that apartment.
            Some(Self(false))
        } else {
            None
        }
    }
}

impl Drop for AudioComApartment {
    fn drop(&mut self) {
        if self.0 {
            wasapi::deinitialize();
        }
    }
}
