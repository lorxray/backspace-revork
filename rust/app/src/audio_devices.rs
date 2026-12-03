use livekit::prelude::{PlatformAudio, PlayoutDeviceId};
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

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Selection {
    pub(crate) input: Option<String>,
    pub(crate) output: Option<String>,
    pub(crate) input_volume: u16,
    pub(crate) processing: crate::microphone::Preferences,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            input: None,
            output: None,
            input_volume: 100,
            processing: crate::microphone::Preferences::default(),
        }
    }
}

pub(crate) fn enumerate() -> Result<AudioDevices, String> {
    let _apartment = AudioComApartment::enter()
        .ok_or("Не удалось открыть список звуковых устройств Windows.")?;
    let enumerator = DeviceEnumerator::new().map_err(|error| error.to_string())?;
    let list = |direction| {
        let devices = enumerator
            .get_device_collection(direction)
            .map_err(|error| error.to_string())?;
        Ok::<Vec<AudioDevice>, String>(
            (&devices)
                .into_iter()
                .filter_map(|device| {
                    let device = device.ok()?;
                    Some(AudioDevice {
                        id: device.get_id().ok()?,
                        name: device.get_friendlyname().ok()?,
                    })
                })
                .collect(),
        )
    };
    let inputs = list(Direction::Capture)?;
    let outputs = list(Direction::Render)?;
    let default_input = default_id(&enumerator, Direction::Capture);
    let default_output = default_id(&enumerator, Direction::Render);
    Ok(AudioDevices {
        default_input: matching_default(default_input.as_deref(), &inputs),
        default_output: matching_default(default_output.as_deref(), &outputs),
        inputs,
        outputs,
    })
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AudioDeviceError {
    #[error("Устройство вывода Windows по умолчанию не найдено.")]
    DefaultUnavailable,
    #[error("Выбранное устройство вывода Windows недоступно.")]
    Unavailable,
    #[error("Не удалось выбрать устройство вывода Windows. {0}")]
    Selection(#[source] livekit::AudioError),
}

pub(crate) fn set_output(
    audio: &PlatformAudio,
    choice: Option<&str>,
) -> Result<(), AudioDeviceError> {
    let id = resolve_output(audio, choice)?;
    audio
        .set_playout_device(&id)
        .map_err(AudioDeviceError::Selection)
}

pub(crate) fn switch_output(
    audio: &PlatformAudio,
    choice: Option<&str>,
) -> Result<(), AudioDeviceError> {
    let id = resolve_output(audio, choice)?;
    audio
        .switch_playout_device(&id)
        .map_err(AudioDeviceError::Selection)
}

fn resolve_output(
    audio: &PlatformAudio,
    choice: Option<&str>,
) -> Result<PlayoutDeviceId, AudioDeviceError> {
    let default = choice.is_none().then(windows_default_output).flatten();
    let id = choice
        .or(default.as_deref())
        .ok_or(AudioDeviceError::DefaultUnavailable)?;
    audio
        .playout_devices()
        .find(|device| device.id.as_str().eq_ignore_ascii_case(id))
        .map(|device| device.id)
        .ok_or(if choice.is_some() {
            AudioDeviceError::Unavailable
        } else {
            AudioDeviceError::DefaultUnavailable
        })
}

fn matching_default(id: Option<&str>, devices: &[AudioDevice]) -> Option<String> {
    let id = id?;
    devices
        .iter()
        .find(|device| device.id.eq_ignore_ascii_case(id))
        .map(|device| device.id.clone())
}

fn default_id(enumerator: &DeviceEnumerator, direction: Direction) -> Option<String> {
    enumerator.get_default_device(direction).ok()?.get_id().ok()
}

fn windows_default_output() -> Option<String> {
    let _apartment = AudioComApartment::enter()?;
    default_id(&DeviceEnumerator::new().ok()?, Direction::Render)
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
