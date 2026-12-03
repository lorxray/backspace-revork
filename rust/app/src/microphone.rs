use livekit::webrtc::native::apm::AudioProcessingModule;
use nnnoiseless::DenoiseState;
use tokio::sync::mpsc::error::TryRecvError;

use crate::audio_capture::{
    AudioCapture, AudioFrames, CaptureMode, MICROPHONE_CHANNELS, SAMPLE_RATE, SAMPLES_PER_CHANNEL,
    SYSTEM_CHANNELS,
};

const FRAME: usize = SAMPLES_PER_CHANNEL as usize;
const HOLD: u32 = SAMPLE_RATE / 5;
const ATTACK: f32 = 200.0 / SAMPLE_RATE as f32;
const RELEASE: f32 = 12.5 / SAMPLE_RATE as f32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub(crate) echo: bool,
    pub(crate) auto_gain: bool,
    pub(crate) rnnoise: bool,
    pub(crate) gate: bool,
    pub(crate) gate_db: i16,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            echo: true,
            auto_gain: true,
            rnnoise: true,
            gate: false,
            gate_db: -50,
        }
    }
}

struct Reference {
    _capture: AudioCapture,
    frames: AudioFrames,
}

impl Reference {
    fn fill(&mut self, render: &mut [i16]) -> Result<(), String> {
        loop {
            match self.frames.try_recv() {
                Ok(Ok(frame)) if frame.len() == render.len() => render.copy_from_slice(&frame),
                Ok(Ok(_)) => return Err("Получен неверный размер кадра воспроизведения.".into()),
                Ok(Err(error)) => return Err(error.to_string()),
                Err(TryRecvError::Disconnected) => {
                    return Err("Захват воспроизведения завершился.".into());
                }
                Err(TryRecvError::Empty) => return Ok(()),
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Processor {
    settings: Option<Preferences>,
    reference: Option<Reference>,
    apm: Option<AudioProcessingModule>,
    denoiser: Option<Box<DenoiseState<'static>>>,
    gate: Option<Gate>,
    pub(crate) problem: Option<String>,
}

impl Processor {
    pub(crate) async fn configure(&mut self, settings: Preferences) {
        let previous = self.settings;
        if previous.is_none_or(|old| old.echo != settings.echo) {
            self.reference = None;
            self.problem = None;
            if settings.echo {
                match AudioCapture::start(CaptureMode::IncludeBackspace).await {
                    Ok((_capture, frames)) => self.reference = Some(Reference { _capture, frames }),
                    Err(error) => {
                        self.problem = Some(format!("Эхоподавление недоступно. {error}"));
                    }
                }
            }
        }
        if previous
            .is_none_or(|old| old.echo != settings.echo || old.auto_gain != settings.auto_gain)
        {
            let echo = self.reference.is_some();
            self.apm = (echo || settings.auto_gain)
                .then(|| AudioProcessingModule::new(echo, settings.auto_gain, true, false));
        }
        if previous.is_none_or(|old| old.rnnoise != settings.rnnoise) {
            self.denoiser = settings.rnnoise.then(DenoiseState::new);
        }
        if previous.is_none_or(|old| old.gate != settings.gate) {
            self.gate = settings.gate.then(Gate::default);
        }
        self.settings = Some(settings);
    }

    pub(crate) fn process(&mut self, samples: &mut [i16]) -> Result<(), String> {
        if samples.len() != FRAME {
            return Err("Микрофон вернул неожиданный размер кадра.".into());
        }
        if let (Some(apm), Some(reference)) = (&mut self.apm, &mut self.reference) {
            let mut render = [0; FRAME * SYSTEM_CHANNELS as usize];
            let result = reference.fill(&mut render).and_then(|()| {
                apm.process_reverse_stream(&mut render, SAMPLE_RATE as i32, SYSTEM_CHANNELS as i32)
                    .map_err(|error| error.to_string())
            });
            if let Err(error) = result {
                self.reference = None;
                let auto_gain = self.settings.is_some_and(|settings| settings.auto_gain);
                self.apm = auto_gain.then(|| AudioProcessingModule::new(false, true, true, false));
                self.problem = Some(format!("Эхоподавление недоступно. {error}"));
            }
        }
        if let Some(apm) = &mut self.apm {
            apm.process_stream(samples, SAMPLE_RATE as i32, MICROPHONE_CHANNELS as i32)
                .map_err(|error| format!("Обработка микрофона не удалась. {error}"))?;
        }
        if let Some(gate) = &mut self.gate {
            gate.process(samples, self.settings.unwrap_or_default().gate_db);
        }
        if let Some(denoiser) = &mut self.denoiser {
            let input: [f32; FRAME] = std::array::from_fn(|index| f32::from(samples[index]));
            let mut output = [0.0; FRAME];
            denoiser.process_frame(&mut output, &input);
            for (sample, value) in samples.iter_mut().zip(output) {
                *sample = value.round() as i16;
            }
        }
        Ok(())
    }
}

struct Gate {
    delay: [i16; FRAME],
    offset: usize,
    energy: i64,
    hold: u32,
    gain: f32,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            delay: [0; FRAME],
            offset: 0,
            energy: 0,
            hold: 0,
            gain: 0.0,
        }
    }
}

impl Gate {
    fn process(&mut self, samples: &mut [i16], db: i16) {
        let db = f64::from(db.clamp(-80, 0));
        let threshold = |db| 10_f64.powf(db / 10.0) * FRAME as f64 * 32_768_f64.powi(2);
        let open = threshold(db);
        let close = threshold(db - 3.0);
        for sample in samples {
            let delayed = std::mem::replace(&mut self.delay[self.offset], *sample);
            self.offset = (self.offset + 1) % FRAME;
            self.energy += i64::from(*sample).pow(2) - i64::from(delayed).pow(2);
            let cutoff = if self.hold == 0 { open } else { close };
            if self.energy as f64 >= cutoff {
                self.hold = HOLD;
            } else {
                self.hold = self.hold.saturating_sub(1);
            }
            self.gain = if self.hold == 0 {
                (self.gain - RELEASE).max(0.0)
            } else {
                (self.gain + ATTACK).min(1.0)
            };
            *sample = (f32::from(delayed) * self.gain).round() as i16;
        }
    }
}

#[cfg(test)]
#[test]
fn gate_keeps_speech_onset_and_closes_after_the_hold() {
    let mut gate = Gate::default();
    for _ in 0..2 {
        let mut quiet = [20; FRAME];
        gate.process(&mut quiet, -45);
        assert!(quiet.iter().all(|&sample| sample == 0));
    }
    let mut onset = [4_000; FRAME];
    gate.process(&mut onset, -45);
    let mut following = [4_000; FRAME];
    gate.process(&mut following, -45);
    assert!(following.iter().all(|&sample| sample == 4_000));
    for _ in 0..32 {
        gate.process(&mut [20; FRAME], -45);
    }
    assert_eq!(gate.gain, 0.0);
}

#[cfg(test)]
#[tokio::test]
async fn processes_mic_and_playback_frames_and_survives_reference_loss() {
    let mut processor = Processor::default();
    processor
        .configure(Preferences {
            echo: false,
            ..Default::default()
        })
        .await;
    let (_capture, frames, source) = AudioCapture::fixture_channel();
    processor.reference = Some(Reference { _capture, frames });
    processor.apm = Some(AudioProcessingModule::new(true, true, true, false));
    for frame_index in 0..12 {
        let signal = |index: usize| (((index + frame_index * FRAME) * 97 % 2048) as i16) - 1024;
        let playback = (0..FRAME).flat_map(|index| [signal(index); 2]).collect();
        source
            .send(Ok(playback))
            .await
            .expect("feed stereo playback");
        let mut microphone = std::array::from_fn::<_, FRAME, _>(signal);
        processor
            .process(&mut microphone)
            .expect("process one PCM frame");
        assert!(processor.reference.is_some());
        assert!(processor.problem.is_none());
    }

    drop(source);
    processor
        .process(&mut [0; FRAME])
        .expect("continue processing without the playback reference");
    assert!(processor.reference.is_none());
    assert!(processor.problem.is_some());
}
