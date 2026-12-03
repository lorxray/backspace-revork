use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use thiserror::Error;
use tokio::sync::{mpsc, oneshot};
use wasapi::{
    AudioClient, AudioClientProperties, DeviceEnumerator, DeviceState, Direction, SampleType,
    StreamCategory, StreamMode, WasapiError, WaveFormat,
};

pub(crate) const SAMPLE_RATE: u32 = 48_000;
pub(crate) const SYSTEM_CHANNELS: u32 = 2;
pub(crate) const MICROPHONE_CHANNELS: u32 = 1;
pub(crate) const SAMPLES_PER_CHANNEL: u32 = SAMPLE_RATE / 100;
const BYTES_PER_SAMPLE: usize = size_of::<i16>();
const FRAME_QUEUE: usize = 6;

pub(crate) enum CaptureMode {
    Microphone(Option<String>),
    ExcludeBackspace,
    IncludeBackspace,
    #[cfg(test)]
    IncludeProcess(std::num::NonZeroU32),
}

#[derive(Debug, Error)]
pub(crate) enum CaptureError {
    #[error("Не удалось запустить захват звука: {0}")]
    Worker(#[from] std::io::Error),
    #[error("WASAPI: {0}")]
    Windows(#[from] WasapiError),
    #[error("Windows не ответила на запрос захвата звука")]
    StartupTimeout,
    #[error("Захват звука завершился при запуске")]
    StartupStopped,
    #[error("WASAPI вернул слишком большой пакет звука")]
    InvalidPacket,
    #[error("Устройство ввода Windows по умолчанию не найдено.")]
    DefaultInputUnavailable,
    #[error("Выбранное устройство ввода Windows недоступно.")]
    InputUnavailable,
}

/// Dropping the guard requests stop. Consumers should discard its queued frames
/// after dropping it, even if a producer was already filling a frame.
pub(crate) struct AudioCapture {
    cancelled: Arc<AtomicBool>,
}

pub(crate) type AudioFrames = mpsc::Receiver<Result<Vec<i16>, CaptureError>>;

impl AudioCapture {
    #[cfg(test)]
    pub(crate) fn fixture_channel() -> (
        Self,
        AudioFrames,
        mpsc::Sender<Result<Vec<i16>, CaptureError>>,
    ) {
        let (sender, receiver) = mpsc::channel(FRAME_QUEUE);
        (
            Self {
                cancelled: Arc::new(AtomicBool::new(false)),
            },
            receiver,
            sender,
        )
    }

    pub(crate) async fn start(mode: CaptureMode) -> Result<(Self, AudioFrames), CaptureError> {
        let (ready, wait_ready) = oneshot::channel();
        let (frames, receiver) = mpsc::channel(FRAME_QUEUE);
        let guard = Self {
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let cancelled = Arc::clone(&guard.cancelled);
        thread::Builder::new()
            .name("backspace-audio-capture".into())
            .spawn(move || {
                let mut ready = Some(ready);
                if let Err(error) = record(mode, &cancelled, &frames, &mut ready) {
                    if let Some(ready) = ready {
                        let _ = ready.send(Err(error));
                    } else if !cancelled.load(Ordering::Acquire) {
                        let _ = frames.blocking_send(Err(error));
                    }
                }
            })?;
        tokio::time::timeout(Duration::from_secs(5), wait_ready)
            .await
            .map_err(|_| CaptureError::StartupTimeout)?
            .map_err(|_| CaptureError::StartupStopped)??;
        Ok((guard, receiver))
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

pub(crate) struct ComApartment;

impl ComApartment {
    pub(crate) fn new() -> Result<Self, WasapiError> {
        wasapi::initialize_mta().ok()?;
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        wasapi::deinitialize();
    }
}

fn pcm_format(channels: u32) -> WaveFormat {
    WaveFormat::new(
        16,
        16,
        SampleType::Int,
        SAMPLE_RATE as usize,
        channels as usize,
        None,
    )
}

fn microphone_client(id: Option<&str>) -> Result<AudioClient, CaptureError> {
    let enumerator = DeviceEnumerator::new()?;
    let device = match id {
        Some(id) => enumerator
            .get_device(id)
            .map_err(|_| CaptureError::InputUnavailable)?,
        None => enumerator
            .get_default_device(Direction::Capture)
            .map_err(|_| CaptureError::DefaultInputUnavailable)?,
    };
    if device.get_direction() != Direction::Capture || device.get_state()? != DeviceState::Active {
        return Err(CaptureError::InputUnavailable);
    }
    let client = device.get_iaudioclient()?;
    let _ = client
        .set_properties(AudioClientProperties::new().set_category(StreamCategory::Communications));
    Ok(client)
}

fn record(
    mode: CaptureMode,
    cancelled: &AtomicBool,
    frames: &mpsc::Sender<Result<Vec<i16>, CaptureError>>,
    ready: &mut Option<oneshot::Sender<Result<(), CaptureError>>>,
) -> Result<(), CaptureError> {
    let _apartment = ComApartment::new()?;
    let (mut client, channels) = match mode {
        CaptureMode::Microphone(id) => (microphone_client(id.as_deref())?, MICROPHONE_CHANNELS),
        CaptureMode::ExcludeBackspace => (
            AudioClient::new_application_loopback_client(std::process::id(), false)?,
            SYSTEM_CHANNELS,
        ),
        CaptureMode::IncludeBackspace => (
            AudioClient::new_application_loopback_client(std::process::id(), true)?,
            SYSTEM_CHANNELS,
        ),
        #[cfg(test)]
        CaptureMode::IncludeProcess(pid) => (
            AudioClient::new_application_loopback_client(pid.get(), true)?,
            SYSTEM_CHANNELS,
        ),
    };
    let bytes_per_frame = channels as usize * BYTES_PER_SAMPLE;
    let samples_per_frame = (SAMPLES_PER_CHANNEL * channels) as usize;
    client.initialize_client(
        &pcm_format(channels),
        Direction::Capture,
        StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: 0,
        },
        None,
    )?;
    let event = client.set_get_eventhandle()?;
    let input = client.get_audiocaptureclient()?;
    if cancelled.load(Ordering::Acquire) || frames.is_closed() {
        return Ok(());
    }
    client.start_stream()?;
    let started = ready.take().is_some_and(|ready| ready.send(Ok(())).is_ok());
    let read = || -> Result<(), CaptureError> {
        let mut packet = Vec::new();
        let mut pending = VecDeque::with_capacity(samples_per_frame * 2);
        while !cancelled.load(Ordering::Acquire) && !frames.is_closed() {
            // An idle render graph need not signal, so return to the stop and
            // device checks periodically even when there is no audio.
            match event.wait_for_event(50) {
                Ok(()) | Err(WasapiError::EventTimeout) => {}
                Err(error) => return Err(error.into()),
            }
            while !cancelled.load(Ordering::Acquire) && !frames.is_closed() {
                let count = input.get_next_packet_size()?.unwrap_or(0);
                if count == 0 {
                    break;
                }
                if count > SAMPLE_RATE {
                    return Err(CaptureError::InvalidPacket);
                }
                packet.resize(count as usize * bytes_per_frame, 0);
                let (count, info) = input.read_from_device(&mut packet)?;
                if info.flags.data_discontinuity {
                    pending.clear();
                }
                let length = count as usize * bytes_per_frame;
                let (bytes, _) = packet[..length].as_chunks::<BYTES_PER_SAMPLE>();
                pending.extend(bytes.iter().copied().map(i16::from_le_bytes));
                while pending.len() >= samples_per_frame && !cancelled.load(Ordering::Acquire) {
                    let frame = pending.drain(..samples_per_frame).collect();
                    if let Err(mpsc::error::TrySendError::Closed(_)) = frames.try_send(Ok(frame)) {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    };
    let result = if started { read() } else { Ok(()) };
    let stop = client.stop_stream().map_err(CaptureError::from);
    result.and(stop)
}

#[cfg(test)]
mod tests {
    use std::{f64::consts::TAU, num::NonZeroU32, time::Instant};

    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "briefly opens the physical Windows default microphone without saving audio"]
    async fn windows_default_microphone_delivers_pcm() {
        let count = tokio::time::timeout(Duration::from_millis(1800), async {
            let (_capture, mut frames) = AudioCapture::start(CaptureMode::Microphone(None))
                .await
                .expect("open the default Windows microphone");
            for _ in 0..10 {
                let samples = frames
                    .recv()
                    .await
                    .expect("the microphone is still open")
                    .expect("read a microphone packet");
                assert_eq!(samples.len(), SAMPLES_PER_CHANNEL as usize);
            }
            10
        })
        .await
        .expect("the Windows microphone supplies frames within two seconds");
        println!("Received {count} microphone PCM frames at {SAMPLE_RATE} Hz.");
    }

    fn play_fixture() -> Result<(), CaptureError> {
        let _apartment = ComApartment::new()?;
        let output = wasapi::DeviceEnumerator::new()?.get_default_device(Direction::Render)?;
        let mut client = output.get_iaudioclient()?;
        client.initialize_client(
            &pcm_format(SYSTEM_CHANNELS),
            Direction::Render,
            StreamMode::PollingShared {
                autoconvert: true,
                buffer_duration_hns: 300_000,
            },
            None,
        )?;
        let speaker = client.get_audiorenderclient()?;
        let samples: Vec<_> = (0..(SAMPLE_RATE / 4))
            .flat_map(|sample| {
                let seconds = f64::from(sample) / f64::from(SAMPLE_RATE);
                [700.0, 1100.0].into_iter().flat_map(move |frequency| {
                    (((TAU * seconds * frequency).sin() * 280.0) as i16).to_le_bytes()
                })
            })
            .collect();
        let deadline = Instant::now() + Duration::from_secs(2);
        client.start_stream()?;
        let mut remaining = samples.as_slice();
        while !remaining.is_empty() && Instant::now() < deadline {
            let available = client.get_available_space_in_frames()? as usize;
            let length = remaining
                .len()
                .min(available * SYSTEM_CHANNELS as usize * BYTES_PER_SAMPLE);
            if length > 0 {
                speaker.write_to_device(&remaining[..length], None)?;
                remaining = &remaining[length..];
            }
            thread::sleep(Duration::from_millis(3));
        }
        thread::sleep(Duration::from_millis(40));
        client.stop_stream()?;
        assert!(remaining.is_empty(), "the fixture finished rendering");
        Ok(())
    }

    fn tone_level(samples: &[i16], channel: usize, frequency: f64) -> f64 {
        let (cosine, sine) = samples
            .iter()
            .skip(channel)
            .step_by(SYSTEM_CHANNELS as usize)
            .enumerate()
            .fold((0.0, 0.0), |(cosine, sine), (index, &sample)| {
                let (s, c) = (TAU * frequency * index as f64 / f64::from(SAMPLE_RATE)).sin_cos();
                (cosine + c * f64::from(sample), sine + s * f64::from(sample))
            });
        cosine.hypot(sine) / f64::from(SAMPLES_PER_CHANNEL)
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires Windows process loopback and plays a quiet 250 ms fixture tone"]
    async fn wasapi_process_only_captures_two_fixture_tones() {
        let process = NonZeroU32::new(std::process::id()).expect("test process PID is nonzero");
        let (capture, mut frames) = AudioCapture::start(CaptureMode::IncludeProcess(process))
            .await
            .expect("open process-scoped WASAPI loopback");
        let playback = tokio::task::spawn_blocking(play_fixture);
        tokio::time::timeout(Duration::from_secs(4), async {
            let mut received = 0;
            while let Some(frame) = frames.recv().await {
                let samples = frame.expect("read a process loopback frame");
                assert_eq!(
                    samples.len(),
                    (SAMPLES_PER_CHANNEL * SYSTEM_CHANNELS) as usize
                );
                let left = tone_level(&samples, 0, 700.0);
                let right = tone_level(&samples, 1, 1100.0);
                if left > 5.0 && right > 5.0 {
                    assert!(left > tone_level(&samples, 0, 1100.0) * 2.0);
                    assert!(right > tone_level(&samples, 1, 700.0) * 2.0);
                    received += 1;
                    if received == 3 {
                        return;
                    }
                }
            }
            panic!("the process loopback closed before receiving the fixture tones");
        })
        .await
        .expect("receive three stereo WASAPI frames within the test deadline");
        playback
            .await
            .expect("the renderer did not panic")
            .expect("render the fixture");
        drop(capture);
        tokio::time::timeout(Duration::from_secs(1), async {
            while frames.recv().await.is_some() {}
        })
        .await
        .expect("the loopback worker stops after dropping its guard");
    }
}
