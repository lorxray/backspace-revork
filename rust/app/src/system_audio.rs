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
use wasapi::{AudioClient, Direction, SampleType, StreamMode, WasapiError, WaveFormat};

pub(crate) const SAMPLE_RATE: u32 = 48_000;
pub(crate) const CHANNELS: u32 = 2;
pub(crate) const SAMPLES_PER_CHANNEL: u32 = SAMPLE_RATE / 100;
const SAMPLES_PER_FRAME: usize = (SAMPLES_PER_CHANNEL * CHANNELS) as usize;
const BYTES_PER_SAMPLE: usize = size_of::<i16>();
const FRAME_QUEUE: usize = 6;

pub(crate) enum LoopbackMode {
    ExcludeBackspace,
    #[cfg(test)]
    IncludeProcess(std::num::NonZeroU32),
}

#[derive(Debug, Error)]
pub(crate) enum SystemAudioError {
    #[error("Не удалось запустить захват системного звука: {0}")]
    Worker(#[from] std::io::Error),
    #[error("WASAPI: {0}")]
    Windows(#[from] WasapiError),
    #[error("Windows не ответила на запрос захвата системного звука")]
    StartupTimeout,
    #[error("Захват системного звука завершился при запуске")]
    StartupStopped,
    #[error("WASAPI вернул слишком большой пакет системного звука")]
    InvalidPacket,
}

/// Dropping the guard requests stop. Consumers should discard its queued frames
/// when the user stops sharing, even if a producer was already filling a frame.
pub(crate) struct SystemAudioCapture {
    cancelled: Arc<AtomicBool>,
}

impl SystemAudioCapture {
    /// Start only after the user has chosen the full display and explicitly
    /// allowed sharing system audio. There is no default-endpoint fallback.
    pub(crate) async fn start(
        mode: LoopbackMode,
    ) -> Result<(Self, mpsc::Receiver<Result<Vec<i16>, SystemAudioError>>), SystemAudioError> {
        let (ready, wait_ready) = oneshot::channel();
        let (frames, receiver) = mpsc::channel(FRAME_QUEUE);
        let guard = Self {
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let cancelled = Arc::clone(&guard.cancelled);
        thread::Builder::new()
            .name("backspace-system-audio".into())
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
            .map_err(|_| SystemAudioError::StartupTimeout)?
            .map_err(|_| SystemAudioError::StartupStopped)??;
        Ok((guard, receiver))
    }
}

impl Drop for SystemAudioCapture {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

struct ComApartment;

impl ComApartment {
    fn new() -> Result<Self, WasapiError> {
        wasapi::initialize_mta().ok()?;
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        wasapi::deinitialize();
    }
}

fn pcm_format() -> WaveFormat {
    WaveFormat::new(
        16,
        16,
        SampleType::Int,
        SAMPLE_RATE as usize,
        CHANNELS as usize,
        None,
    )
}

fn record(
    mode: LoopbackMode,
    cancelled: &AtomicBool,
    frames: &mpsc::Sender<Result<Vec<i16>, SystemAudioError>>,
    ready: &mut Option<oneshot::Sender<Result<(), SystemAudioError>>>,
) -> Result<(), SystemAudioError> {
    let _apartment = ComApartment::new()?;
    let (pid, include_tree) = match mode {
        LoopbackMode::ExcludeBackspace => (std::process::id(), false),
        #[cfg(test)]
        LoopbackMode::IncludeProcess(pid) => (pid.get(), true),
    };
    let mut client = AudioClient::new_application_loopback_client(pid, include_tree)?;
    client.initialize_client(
        &pcm_format(),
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
    let read = || -> Result<(), SystemAudioError> {
        let mut packet = Vec::new();
        let mut pending = VecDeque::with_capacity(SAMPLES_PER_FRAME * 2);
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
                    return Err(SystemAudioError::InvalidPacket);
                }
                packet.resize(count as usize * CHANNELS as usize * BYTES_PER_SAMPLE, 0);
                let (count, info) = input.read_from_device(&mut packet)?;
                if info.flags.data_discontinuity {
                    pending.clear();
                }
                let length = count as usize * CHANNELS as usize * BYTES_PER_SAMPLE;
                let (bytes, _) = packet[..length].as_chunks::<BYTES_PER_SAMPLE>();
                pending.extend(bytes.iter().copied().map(i16::from_le_bytes));
                while pending.len() >= SAMPLES_PER_FRAME && !cancelled.load(Ordering::Acquire) {
                    let frame = pending.drain(..SAMPLES_PER_FRAME).collect();
                    if let Err(mpsc::error::TrySendError::Closed(_)) = frames.try_send(Ok(frame)) {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    };
    let result = if started { read() } else { Ok(()) };
    let stop = client.stop_stream().map_err(SystemAudioError::from);
    result.and(stop)
}

#[cfg(test)]
mod tests {
    use std::{f64::consts::TAU, num::NonZeroU32, time::Instant};

    use super::*;

    fn play_fixture() -> Result<(), SystemAudioError> {
        let _apartment = ComApartment::new()?;
        let output = wasapi::DeviceEnumerator::new()?.get_default_device(Direction::Render)?;
        let mut client = output.get_iaudioclient()?;
        client.initialize_client(
            &pcm_format(),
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
                .min(available * CHANNELS as usize * BYTES_PER_SAMPLE);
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
            .step_by(CHANNELS as usize)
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
        let (capture, mut frames) =
            SystemAudioCapture::start(LoopbackMode::IncludeProcess(process))
                .await
                .expect("open process-scoped WASAPI loopback");
        let playback = tokio::task::spawn_blocking(play_fixture);
        tokio::time::timeout(Duration::from_secs(4), async {
            let mut received = 0;
            while let Some(frame) = frames.recv().await {
                let samples = frame.expect("read a process loopback frame");
                assert_eq!(samples.len(), SAMPLES_PER_FRAME);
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
