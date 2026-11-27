use std::{
    collections::{HashSet, VecDeque},
    io::Cursor,
    sync::mpsc::{self, Sender},
    thread,
};

use rodio::{
    Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source,
    cpal::{self, traits::HostTrait as _},
};

macro_rules! original_cues {
    ($($cue:ident => $file:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Cue { $($cue),+ }
        impl Cue {
            fn bytes(self) -> &'static [u8] {
                match self {
                    $(Self::$cue => include_bytes!(concat!("../../../packages/web/public/sounds/", $file, ".ogg"))),+
                }
            }
            #[cfg(test)]
            const ALL: &[Cue] = &[$(Self::$cue),+];
        }
    }
}

original_cues! {
    Join => "user_join", Leave => "user_leave", Disconnect => "disconnect",
    Muted => "mute", Unmuted => "unmute", Deafened => "deafen", Undeafened => "undeafen",
    CameraOn => "camera_on", CameraOff => "camera_off",
    ShareStart => "stream_started", ShareEnd => "stream_ended",
    WatchStart => "stream_user_joined", WatchEnd => "stream_user_left",
    Message => "message", IncomingCall => "call_ringing", OutgoingCall => "call_calling",
}

#[derive(Clone, PartialEq, Eq)]
struct OutputSettings {
    device: Option<String>,
    volume: u16,
}

impl Default for OutputSettings {
    fn default() -> Self {
        Self {
            device: None,
            volume: 100,
        }
    }
}

enum Command {
    Config(OutputSettings),
    OneShot(Cue),
    Ring(Option<Cue>),
    Stop,
}

#[derive(Default)]
pub(crate) struct SoundPlayer {
    tx: Option<Sender<Command>>,
    config: OutputSettings,
    ring: Option<Cue>,
}

impl SoundPlayer {
    pub(crate) fn configure(&mut self, output: Option<String>, volume: u16) {
        let settings = OutputSettings {
            device: output,
            volume: volume.min(200),
        };
        if settings != self.config {
            self.config = settings;
            if let Some(tx) = &self.tx {
                let _ = tx.send(Command::Config(self.config.clone()));
            }
        }
    }

    fn send(&mut self, cmd: Command) {
        if cfg!(test) {
            return;
        }
        if self.tx.is_none() {
            let (tx, rx) = mpsc::channel();
            let config = self.config.clone();
            if thread::Builder::new()
                .name("backspace-sounds".into())
                .spawn(move || play(rx, config))
                .is_err()
            {
                return;
            }
            self.tx = Some(tx);
        }
        if self.tx.as_ref().is_some_and(|tx| tx.send(cmd).is_err()) {
            self.tx = None;
        }
    }

    pub(crate) fn cue(&mut self, cue: Cue) {
        if self.config.volume > 0 {
            self.send(Command::OneShot(cue));
        }
    }

    pub(crate) fn ring(&mut self, desired: Option<Cue>) {
        if self.ring != desired {
            self.ring = desired;
            self.send(Command::Ring(desired));
        }
    }

    pub(crate) fn stop(&mut self) {
        self.ring = None;
        if let Some(tx) = &self.tx {
            let _ = tx.send(Command::Stop);
        }
    }
}

fn output(device: Option<&str>) -> Option<MixerDeviceSink> {
    let mut sink = if let Some(id) = device {
        let host = cpal::default_host();
        let device = host.device_by_id(&cpal::DeviceId::new(host.id(), id))?;
        DeviceSinkBuilder::from_device(device)
            .ok()?
            .open_stream()
            .ok()?
    } else {
        DeviceSinkBuilder::open_default_sink().ok()?
    };
    sink.log_on_drop(false);
    Some(sink)
}

fn source(cue: Cue) -> Option<Decoder<Cursor<&'static [u8]>>> {
    Decoder::new_vorbis(Cursor::new(cue.bytes())).ok()
}

fn play(rx: mpsc::Receiver<Command>, mut config: OutputSettings) {
    let mut sink = None;
    let mut effects: Vec<Player> = Vec::new();
    let mut ring: Option<Player> = None;
    let mut desired_ring = None;
    while let Ok(command) = rx.recv() {
        let mut one_shot = None;
        match command {
            Command::Config(next) => {
                if next.device != config.device || next.volume == 0 {
                    ring = None;
                    effects.clear();
                    sink = None;
                }
                if let Some(player) = &ring {
                    player.set_volume(gain(next.volume));
                }
                config = next;
            }
            Command::OneShot(cue) => one_shot = Some(cue),
            Command::Ring(cue) => {
                if desired_ring != cue {
                    desired_ring = cue;
                    ring = None;
                }
            }
            Command::Stop => {
                desired_ring = None;
                ring = None;
                effects.clear();
                sink = None;
            }
        }
        if config.volume == 0 || (one_shot.is_none() && (desired_ring.is_none() || ring.is_some()))
        {
            continue;
        }
        if sink.is_none() {
            sink = output(config.device.as_deref());
        }
        let Some(device) = &sink else { continue };
        if ring.is_none()
            && let Some(sound) = desired_ring.and_then(source)
        {
            let player = Player::connect_new(device.mixer());
            player.set_volume(gain(config.volume));
            player.append(sound.repeat_infinite());
            ring = Some(player);
        }
        effects.retain(|player| !player.empty());
        if let Some(sound) = one_shot.and_then(source)
            && effects.len() < 8
        {
            let player = Player::connect_new(device.mixer());
            player.set_volume(gain(config.volume));
            player.append(sound);
            effects.push(player);
        }
    }
}

fn gain(volume: u16) -> f32 {
    0.8 * f32::from(volume) / 100.0
}

#[derive(Default)]
pub(crate) struct VoiceSounds {
    pub(crate) channel: Option<String>,
    pub(crate) ready: bool,
    pub(crate) muted: bool,
    pub(crate) deafened: bool,
    pub(crate) camera: bool,
    pub(crate) participants: HashSet<String>,
    pub(crate) shares: HashSet<String>,
}

impl VoiceSounds {
    pub(crate) fn update(&mut self, mut next: Self) -> Vec<Cue> {
        let mut cues = Vec::new();
        if self.channel != next.channel {
            if self.channel.is_some() {
                cues.push(Cue::Disconnect);
            }
            if next.channel.is_some() {
                cues.push(Cue::Join);
            }
        } else if next.channel.is_some() {
            if self.deafened != next.deafened {
                cues.push(if next.deafened {
                    Cue::Deafened
                } else {
                    Cue::Undeafened
                });
            } else if self.muted != next.muted {
                cues.push(if next.muted { Cue::Muted } else { Cue::Unmuted });
            }
            if self.camera != next.camera {
                cues.push(if next.camera {
                    Cue::CameraOn
                } else {
                    Cue::CameraOff
                });
            }
            if next.ready {
                let diffs = [
                    (&next.participants, &self.participants, Cue::Join),
                    (&self.participants, &next.participants, Cue::Leave),
                    (&next.shares, &self.shares, Cue::ShareStart),
                    (&self.shares, &next.shares, Cue::ShareEnd),
                ];
                for (after, before, cue) in diffs {
                    if after.difference(before).next().is_some() {
                        cues.push(cue);
                    }
                }
            } else {
                next.participants = std::mem::take(&mut self.participants);
                next.shares = std::mem::take(&mut self.shares);
            }
        }
        *self = next;
        cues
    }
}

#[derive(Default)]
pub(crate) struct RecentAlerts(VecDeque<String>);

impl RecentAlerts {
    pub(crate) fn insert(&mut self, id: &str) -> bool {
        if self.0.iter().any(|previous| previous == id) {
            return false;
        }
        if self.0.len() >= 128 {
            self.0.pop_front();
        }
        self.0.push_back(id.to_owned());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_original_cues_decode() {
        for &cue in Cue::ALL {
            let peak = source(cue)
                .expect("bundled Vorbis cue")
                .map(f32::abs)
                .fold(0.0_f32, f32::max);
            assert!(peak > 0.01, "{cue:?}");
        }
    }

    #[test]
    fn entering_and_deafening_do_not_duplicate_cues() {
        let mut sounds = VoiceSounds::default();
        assert_eq!(
            sounds.update(VoiceSounds {
                channel: Some("one".into()),
                ready: true,
                muted: true,
                participants: HashSet::from(["existing".into()]),
                ..Default::default()
            }),
            [Cue::Join]
        );
        assert_eq!(
            sounds.update(VoiceSounds {
                channel: Some("one".into()),
                ready: true,
                muted: true,
                deafened: true,
                participants: HashSet::from(["existing".into()]),
                ..Default::default()
            }),
            [Cue::Deafened]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "briefly plays the original Backspace message cue at low volume"]
    async fn plays_original_cue_through_windows_output() {
        use crate::audio_capture::{AudioCapture, CaptureMode};
        use std::{num::NonZeroU32, time::Duration};

        let pid = NonZeroU32::new(std::process::id()).unwrap();
        let (_capture, mut audio) = AudioCapture::start(CaptureMode::IncludeProcess(pid))
            .await
            .expect("capture this process's output");
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            play(
                rx,
                OutputSettings {
                    volume: 7,
                    device: None,
                },
            )
        });
        tx.send(Command::OneShot(Cue::Message)).unwrap();
        tokio::time::timeout(Duration::from_secs(4), async {
            while let Some(frame) = audio.recv().await {
                if frame
                    .unwrap()
                    .iter()
                    .any(|sample| sample.unsigned_abs() > 25)
                {
                    return;
                }
            }
            panic!("audio capture stopped before receiving the cue");
        })
        .await
        .expect("hear the original Backspace effect through Windows");
        drop(tx);
        worker.join().unwrap();
    }
}
