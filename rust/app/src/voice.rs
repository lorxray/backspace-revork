use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicU16, Ordering},
    },
    time::Duration,
};

use livekit::{
    prelude::{
        DataPacket, LocalAudioTrack, LocalTrack, PlatformAudio, RemoteTrack,
        RemoteTrackPublication, RemoteVideoTrack, Room, RoomEvent, RoomOptions, TrackKind,
        TrackPublishOptions, TrackSource,
    },
    rtc_engine::lk_runtime::LkRuntime,
    track::VideoQuality,
    webrtc::{
        audio_source::native::NativeAudioSource,
        peer_connection_factory::native::PeerConnectionFactoryExt,
        prelude::{AudioFrame, AudioSourceOptions, RtcAudioSource},
    },
};
use tokio::sync::mpsc;

use crate::{
    audio_capture::{self, AudioCapture, AudioFrames, CaptureError, CaptureMode},
    audio_devices::{self, Selection},
    microphone,
};

pub(crate) enum CallEvent {
    Reconnecting,
    Reconnected,
    Disconnected,
    RemoteVideoChanged,
    SpeakersChanged,
    PublishPermissionsChanged,
    MicrophoneFailed(String),
    MicrophoneProcessingChanged,
    StreamWatcher { identity: String, watching: bool },
    StreamEnded(String),
}

#[derive(PartialEq, Eq)]
pub(crate) struct VideoOffer {
    pub(crate) target: VideoTarget,
    pub(crate) name: String,
    pub(crate) quality_selectable: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct VideoTarget {
    pub(crate) identity: String,
    pub(crate) source: TrackSource,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct VideoPlayback {
    pub(crate) max_quality: VideoQuality,
    pub(crate) mute_stream: bool,
}

impl Default for VideoPlayback {
    fn default() -> Self {
        Self {
            max_quality: VideoQuality::High,
            mute_stream: false,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct VideoRequest {
    pub(crate) target: VideoTarget,
    pub(crate) playback: VideoPlayback,
}

fn is_participant_video(source: TrackSource) -> bool {
    matches!(source, TrackSource::Screenshare | TrackSource::Camera)
}

pub(crate) struct Call {
    room: Arc<Room>,
    events: mpsc::UnboundedReceiver<RoomEvent>,
    audio: PlatformAudio,
    devices: Selection,
    pub(crate) playback_problem: Option<String>,
    microphone: Option<Microphone>,
    muted: bool,
    deafened: bool,
    closed: bool,
    watched_video: Option<VideoTarget>,
    playback: VideoPlayback,
    input_level: Arc<AtomicU16>,
}

struct Microphone {
    track: LocalAudioTrack,
    source: NativeAudioSource,
    _capture: AudioCapture,
    frames: AudioFrames,
    processing: microphone::Processor,
}

impl Microphone {
    async fn send_frame(&mut self, volume: u16, level: &AtomicU16) -> Result<(), String> {
        let mut samples = self
            .frames
            .recv()
            .await
            .ok_or("Захват микрофона завершился.")?
            .map_err(|error| format!("Захват микрофона прервался. {error}"))?;
        self.processing.process(&mut samples)?;
        level.store(scale_microphone(&mut samples, volume), Ordering::Relaxed);
        let frame = AudioFrame {
            data: Cow::Owned(samples),
            sample_rate: audio_capture::SAMPLE_RATE,
            num_channels: audio_capture::MICROPHONE_CHANNELS,
            samples_per_channel: audio_capture::SAMPLES_PER_CHANNEL,
        };
        self.source
            .capture_frame(&frame)
            .await
            .map_err(|error| format!("LiveKit не принял звук с микрофона. {error}"))
    }
}

fn scale_microphone(samples: &mut [i16], volume: u16) -> u16 {
    if samples.is_empty() {
        return 0;
    }
    let gain = f32::from(volume.min(200)) / 100.0;
    let mut power = 0.0;
    for sample in samples.iter_mut() {
        let value = (f32::from(*sample) * gain).clamp(f32::from(i16::MIN), f32::from(i16::MAX));
        *sample = value.round() as i16;
        let normalized = value / 32768.0;
        power += normalized * normalized;
    }
    let db = 10.0 * (power / samples.len() as f32).max(0.000001).log10();
    (((db + 60.0) / 60.0).clamp(0.0, 1.0) * 1000.0).round() as u16
}

impl Drop for Microphone {
    fn drop(&mut self) {
        self.track.mute();
        self.source.clear_buffer();
    }
}

pub(crate) async fn connect(url: &str, token: &str, devices: Selection) -> Result<Call, String> {
    let audio = PlatformAudio::new()
        .map_err(|error| format!("Не удалось открыть звуковую подсистему Windows. {error}"))?;
    // PlatformAudio enables both directions. Only WASAPI may open a microphone
    // in Backspace. Keep the platform module enabled for playout.
    LkRuntime::instance()
        .pc_factory()
        .set_adm_recording_enabled(false);
    let playback_problem = audio_devices::set_output(&audio, devices.output.as_deref())
        .err()
        .map(|error| error.to_string());
    let mut options = RoomOptions::default();
    options.auto_subscribe = false;
    let (room, events) = Room::connect(url, token, options)
        .await
        .map_err(|_| "Не удалось подключиться к комнате LiveKit.".to_owned())?;
    let call = Call {
        room: Arc::new(room),
        events,
        audio,
        devices,
        playback_problem,
        microphone: None,
        muted: true,
        deafened: false,
        closed: false,
        watched_video: None,
        playback: VideoPlayback::default(),
        input_level: Arc::new(AtomicU16::new(0)),
    };
    call.sync_playout();
    Ok(call)
}

pub(crate) fn microphone_allowed(room: &Room) -> bool {
    room.local_participant()
        .permission()
        .is_none_or(|permission| {
            permission.can_publish
                && (permission.can_publish_sources.is_empty()
                    || permission
                        .can_publish_sources
                        .contains(&(livekit_protocol::TrackSource::Microphone as i32)))
        })
}

impl Call {
    pub(crate) fn input_level(&self) -> Arc<AtomicU16> {
        Arc::clone(&self.input_level)
    }
    pub(crate) fn room(&self) -> Arc<Room> {
        Arc::clone(&self.room)
    }

    pub(crate) fn video_offers(&self) -> Vec<VideoOffer> {
        let mut offers = Vec::new();
        for participant in self.room.remote_participants().values() {
            let identity = participant.identity().to_string();
            let mut name = participant.name();
            if name.is_empty() {
                name = identity
                    .split_once(':')
                    .map_or(identity.as_str(), |(_, name)| name)
                    .to_owned();
            }
            let publications = participant.track_publications();
            for source in [TrackSource::Screenshare, TrackSource::Camera] {
                if let Some(publication) = publications.values().find(|publication| {
                    publication.kind() == TrackKind::Video
                        && publication.source() == source
                        && (source == TrackSource::Screenshare || !publication.is_muted())
                }) {
                    offers.push(VideoOffer {
                        name: name.clone(),
                        quality_selectable: publication.simulcasted(),
                        target: VideoTarget {
                            identity: identity.clone(),
                            source,
                        },
                    });
                }
            }
        }
        offers.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then(a.target.identity.cmp(&b.target.identity))
        });
        offers
    }

    pub(crate) async fn watch_video(&mut self, selected: Option<VideoTarget>) {
        if self.watched_video == selected {
            return;
        }
        let previous = std::mem::replace(&mut self.watched_video, selected);
        self.sync_playout();
        let local = self.room.local_participant();
        for (target, watching) in [
            (previous.as_ref(), false),
            (self.watched_video.as_ref(), true),
        ] {
            if let Some(VideoTarget {
                identity,
                source: TrackSource::Screenshare,
            }) = target
            {
                let identity = identity.as_str();
                let target = identity.split_once(':').map_or(identity, |(id, _)| id);
                let payload = serde_json::json!({
                    "type": "stream_watch",
                    "target": target,
                    "targetIdentity": identity,
                    "watching": watching,
                })
                .to_string()
                .into_bytes();
                let packet = DataPacket {
                    payload,
                    reliable: true,
                    ..Default::default()
                };
                let _ =
                    tokio::time::timeout(Duration::from_millis(200), local.publish_data(packet))
                        .await;
            }
        }
    }

    pub(crate) async fn request_video(&mut self, request: Option<VideoRequest>) {
        let playback = request
            .as_ref()
            .map(|request| request.playback)
            .unwrap_or_default();
        let previous = std::mem::replace(&mut self.playback, playback);
        let target = request.map(|request| request.target);
        if self.watched_video != target {
            self.watch_video(target).await;
        } else if previous != playback {
            self.sync_playout();
        }
    }

    pub(crate) fn current_video(&self) -> Option<(VideoTarget, RemoteVideoTrack)> {
        let target = self.watched_video.as_ref()?;
        for participant in self.room.remote_participants().values() {
            if participant.identity().as_str() != target.identity {
                continue;
            }
            for publication in participant.track_publications().values() {
                if publication.source() == target.source
                    && !publication.is_muted()
                    && let Some(RemoteTrack::Video(track)) = publication.track()
                {
                    return Some((target.clone(), track));
                }
            }
        }
        None
    }

    pub(crate) fn audio_problem(&self) -> Option<String> {
        self.playback_problem.clone().or_else(|| {
            self.microphone
                .as_ref()
                .and_then(|microphone| microphone.processing.problem.clone())
        })
    }

    pub(crate) async fn select_devices(&mut self, devices: Selection) {
        self.devices.input = devices.input;
        self.devices.input_volume = devices.input_volume;
        if self.devices.processing != devices.processing {
            self.devices.processing = devices.processing;
            if let Some(microphone) = &mut self.microphone {
                microphone.processing.configure(devices.processing).await;
            }
        }
        if self.devices.output != devices.output || self.playback_problem.is_some() {
            match audio_devices::switch_output(&self.audio, devices.output.as_deref()) {
                Ok(()) => {
                    self.devices.output = devices.output;
                    self.playback_problem = None;
                }
                Err(error) => self.playback_problem = Some(error.to_string()),
            }
        }
    }

    pub(crate) async fn set_muted(
        &mut self,
        muted: bool,
        wants_microphone: impl Fn() -> bool,
    ) -> Result<(), String> {
        self.sync_microphone(muted || self.deafened, wants_microphone)
            .await?;
        self.muted = muted;
        Ok(())
    }

    pub(crate) async fn set_deafened(
        &mut self,
        deafened: bool,
        wants_microphone: impl Fn() -> bool,
    ) -> Result<(), String> {
        self.sync_microphone(self.muted || deafened, wants_microphone)
            .await?;
        self.deafened = deafened;
        self.sync_playout();
        Ok(())
    }

    pub(crate) async fn next_event(&mut self) -> Option<CallEvent> {
        loop {
            let event = if let Some(microphone) = &mut self.microphone {
                let processing_failed = microphone.processing.problem.is_some();
                tokio::select! {
                    event = self.events.recv() => event?,
                    result = microphone.send_frame(self.devices.input_volume, &self.input_level) => {
                        if let Err(error) = result {
                            return Some(CallEvent::MicrophoneFailed(error));
                        }
                        if microphone.processing.problem.is_some() != processing_failed {
                            return Some(CallEvent::MicrophoneProcessingChanged);
                        }
                        continue;
                    }
                }
            } else {
                self.events.recv().await?
            };
            match event {
                RoomEvent::TrackPublished {
                    publication,
                    participant,
                } => {
                    let identity = participant.identity();
                    self.sync_publication(identity.as_str(), &publication);
                    if is_participant_video(publication.source()) {
                        return Some(CallEvent::RemoteVideoChanged);
                    }
                }
                RoomEvent::TrackSubscribed {
                    track: RemoteTrack::Audio(track),
                    publication,
                    participant,
                } => {
                    let identity = participant.identity();
                    if self.wants_publication(identity.as_str(), &publication) {
                        track.enable();
                    } else {
                        track.disable();
                    }
                    if publication.source() == TrackSource::ScreenshareAudio {
                        return Some(CallEvent::RemoteVideoChanged);
                    }
                }
                RoomEvent::TrackSubscribed {
                    publication,
                    participant,
                    ..
                } if is_participant_video(publication.source()) => {
                    self.sync_publication(participant.identity().as_str(), &publication);
                    return Some(CallEvent::RemoteVideoChanged);
                }
                RoomEvent::TrackUnsubscribed { publication, .. }
                | RoomEvent::TrackUnpublished { publication, .. }
                    if is_participant_video(publication.source()) =>
                {
                    return Some(CallEvent::RemoteVideoChanged);
                }
                RoomEvent::TrackMuted { publication, .. }
                | RoomEvent::TrackUnmuted { publication, .. }
                    if is_participant_video(publication.source()) =>
                {
                    return Some(CallEvent::RemoteVideoChanged);
                }
                RoomEvent::ParticipantConnected(_) | RoomEvent::ParticipantDisconnected(_) => {
                    return Some(CallEvent::RemoteVideoChanged);
                }
                RoomEvent::DataReceived {
                    payload,
                    participant: Some(participant),
                    ..
                } => {
                    if payload.len() <= 1024
                        && serde_json::from_slice::<serde_json::Value>(&payload)
                            .ok()
                            .is_some_and(|packet| {
                                packet.get("type").and_then(|kind| kind.as_str())
                                    == Some("stream_stop")
                            })
                    {
                        return Some(CallEvent::StreamEnded(participant.identity().to_string()));
                    }
                    if let Some(watching) = self.watcher_ping(&payload) {
                        return Some(CallEvent::StreamWatcher {
                            identity: participant.identity().to_string(),
                            watching,
                        });
                    }
                }
                RoomEvent::ActiveSpeakersChanged { .. } => return Some(CallEvent::SpeakersChanged),
                RoomEvent::ParticipantPermissionChanged { participant, .. }
                    if participant.identity() == self.room.local_participant().identity() =>
                {
                    return Some(CallEvent::PublishPermissionsChanged);
                }
                RoomEvent::Reconnecting => return Some(CallEvent::Reconnecting),
                RoomEvent::Reconnected => {
                    self.sync_playout();
                    if self.muted || self.deafened {
                        self.silence_microphone();
                    }
                    return Some(CallEvent::Reconnected);
                }
                RoomEvent::Disconnected { .. } => {
                    self.silence_microphone();
                    self.closed = true;
                    return Some(CallEvent::Disconnected);
                }
                _ => {}
            }
        }
    }

    fn watcher_ping(&self, bytes: &[u8]) -> Option<bool> {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Ping {
            #[serde(rename = "type")]
            kind: String,
            target: Option<String>,
            target_identity: Option<String>,
            watching: bool,
        }
        if bytes.len() > 1024 {
            return None;
        }
        let message: Ping = serde_json::from_slice(bytes).ok()?;
        if message.kind != "stream_watch" {
            return None;
        }
        let local = self.room.local_participant().identity();
        let (user, _) = local
            .as_str()
            .split_once(':')
            .unwrap_or((local.as_str(), ""));
        let matches = message.target_identity.as_deref().map_or_else(
            || message.target.as_deref() == Some(user),
            |identity| identity == local.as_str(),
        );
        matches.then_some(message.watching)
    }

    pub(crate) async fn close(mut self) -> Result<(), String> {
        self.silence_microphone();
        self.deafened = true;
        if !self.closed {
            self.watch_video(None).await;
            self.sync_playout();
            self.room
                .close()
                .await
                .map_err(|_| "Не удалось завершить подключение к LiveKit.".to_owned())?;
            self.closed = true;
        }
        Ok(())
    }

    fn sync_playout(&self) {
        for participant in self.room.remote_participants().values() {
            let identity = participant.identity();
            for publication in participant.track_publications().values() {
                self.sync_publication(identity.as_str(), publication);
            }
        }
    }

    fn wants_publication(&self, identity: &str, publication: &RemoteTrackPublication) -> bool {
        let source = publication.source();
        let selected = |source| {
            self.watched_video
                .as_ref()
                .is_some_and(|target| target.identity == identity && target.source == source)
        };
        match source {
            TrackSource::Screenshare | TrackSource::Camera => selected(source) && !self.closed,
            TrackSource::ScreenshareAudio => {
                selected(TrackSource::Screenshare) && !self.deafened && !self.playback.mute_stream
            }
            _ => publication.kind() == TrackKind::Audio && !self.deafened,
        }
    }

    fn sync_publication(&self, identity: &str, publication: &RemoteTrackPublication) {
        let subscribed = self.wants_publication(identity, publication);
        if let Some(RemoteTrack::Audio(track)) = publication.track() {
            if subscribed {
                track.enable();
            } else {
                track.disable();
            }
        }
        // LiveKit queues each request on a separate task. With auto-subscribe
        // off, an unnecessary unsubscribe can overtake the first subscribe.
        if publication.is_desired() != subscribed {
            publication.set_subscribed(subscribed);
        }
        if subscribed
            && publication.is_subscribed()
            && is_participant_video(publication.source())
            && publication.simulcasted()
        {
            publication.set_video_quality(self.playback.max_quality);
        }
    }

    fn silence_microphone(&mut self) -> Option<LocalAudioTrack> {
        self.input_level.store(0, Ordering::Relaxed);
        self.microphone
            .take()
            .map(|microphone| microphone.track.clone())
    }

    async fn sync_microphone(
        &mut self,
        silent: bool,
        wants_microphone: impl Fn() -> bool,
    ) -> Result<(), String> {
        if silent {
            if let Some(track) = self.silence_microphone() {
                let _ = self
                    .room
                    .local_participant()
                    .unpublish_track(&track.sid())
                    .await;
            }
            return Ok(());
        }

        if !microphone_allowed(&self.room) {
            return Err("В этой комнате у вас нет разрешения на микрофон.".to_owned());
        }
        if !wants_microphone() {
            return Err("Включение микрофона отменено.".into());
        }
        if self.microphone.is_some() {
            return Ok(());
        }

        let (capture, frames) =
            AudioCapture::start(CaptureMode::Microphone(self.devices.input.clone()))
                .await
                .map_err(|error| match error {
                    CaptureError::InputUnavailable | CaptureError::DefaultInputUnavailable => {
                        error.to_string()
                    }
                    _ => format!("Не удалось открыть микрофон Windows. {error}"),
                })?;
        self.publish_microphone(capture, frames, wants_microphone)
            .await
    }

    pub(crate) async fn publish_microphone(
        &mut self,
        capture: AudioCapture,
        mut frames: AudioFrames,
        wants_microphone: impl Fn() -> bool,
    ) -> Result<(), String> {
        let local = self.room.local_participant();
        let mut processing = microphone::Processor::default();
        processing.configure(self.devices.processing).await;
        if !wants_microphone() || !microphone_allowed(&self.room) {
            return Err("Включение микрофона отменено.".into());
        }
        let source = NativeAudioSource::new(
            AudioSourceOptions::default(),
            audio_capture::SAMPLE_RATE,
            audio_capture::MICROPHONE_CHANNELS,
            40,
        );
        let track = LocalAudioTrack::create_audio_track(
            "microphone",
            RtcAudioSource::Native(source.clone()),
        );
        track.mute();
        let options = TrackPublishOptions {
            source: TrackSource::Microphone,
            ..TrackPublishOptions::default()
        };
        if let Err(error) = local
            .publish_track(LocalTrack::Audio(track.clone()), options)
            .await
        {
            return Err(format!("LiveKit не смог опубликовать микрофон. {error}"));
        }
        if !wants_microphone() || !microphone_allowed(&self.room) {
            drop(capture);
            let _ = local.unpublish_track(&track.sid()).await;
            return Err("Включение микрофона отменено.".into());
        }
        // Drop the startup buffer. Only forward samples from an active track.
        while let Ok(result) = frames.try_recv() {
            if let Err(error) = result {
                drop(capture);
                let _ = local.unpublish_track(&track.sid()).await;
                return Err(format!("Захват микрофона прервался. {error}"));
            }
        }
        track.unmute();
        self.microphone = Some(Microphone {
            track,
            source,
            _capture: capture,
            frames,
            processing,
        });
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn microphone_gain_scales_and_measures_the_transmitted_samples() {
    let mut normal = [16000, -16000];
    let nominal = scale_microphone(&mut normal, 100);
    assert_eq!(normal, [16000, -16000]);
    let mut loud = [20000, -20000];
    assert!(scale_microphone(&mut loud, 200) > nominal);
    assert_eq!(loud, [i16::MAX, i16::MIN]);
    assert_eq!(scale_microphone(&mut loud, 0), 0);
    assert_eq!(loud, [0, 0]);
}

impl Drop for Call {
    fn drop(&mut self) {
        self.silence_microphone();
        if !self.closed
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            // A cancelled worker cannot await close. Stop local media before
            // handing the network teardown to its runtime.
            self.deafened = true;
            self.watched_video = None;
            self.sync_playout();
            let room = Arc::clone(&self.room);
            runtime.spawn(async move {
                let _ = room.close().await;
            });
        }
    }
}
