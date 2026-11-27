use std::{sync::Arc, time::Duration};

use livekit::prelude::{
    DataPacket, LocalAudioTrack, LocalTrack, PlatformAudio, RemoteTrack, RemoteTrackPublication,
    RemoteVideoTrack, Room, RoomEvent, RoomOptions, TrackKind, TrackPublishOptions, TrackSource,
};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CallEvent {
    Reconnecting,
    Reconnected,
    Disconnected,
    RemoteVideoChanged,
    PublishPermissionsChanged,
}

#[derive(PartialEq, Eq)]
pub(crate) struct VideoOffer {
    pub(crate) target: VideoTarget,
    pub(crate) name: String,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct VideoTarget {
    pub(crate) identity: String,
    pub(crate) source: TrackSource,
}

fn is_participant_video(source: TrackSource) -> bool {
    matches!(source, TrackSource::Screenshare | TrackSource::Camera)
}

pub(crate) struct Call {
    room: Arc<Room>,
    events: mpsc::UnboundedReceiver<RoomEvent>,
    audio: PlatformAudio,
    microphone: Option<LocalAudioTrack>,
    muted: bool,
    deafened: bool,
    closed: bool,
    watched_video: Option<VideoTarget>,
}

pub(crate) async fn connect(url: &str, token: &str) -> Result<Call, String> {
    let audio = PlatformAudio::new()
        .map_err(|_| "Не удалось открыть звуковую подсистему Windows.".to_owned())?;
    let mut options = RoomOptions::default();
    options.auto_subscribe = false;
    let (room, events) = Room::connect(url, token, options)
        .await
        .map_err(|_| "Не удалось подключиться к комнате LiveKit.".to_owned())?;
    let call = Call {
        room: Arc::new(room),
        events,
        audio,
        microphone: None,
        muted: true,
        deafened: false,
        closed: false,
        watched_video: None,
    };
    call.sync_playout();
    Ok(call)
}

impl Call {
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
                if publications
                    .values()
                    .any(|publication| publication.source() == source && !publication.is_muted())
                {
                    offers.push(VideoOffer {
                        name: name.clone(),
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

    pub(crate) async fn set_muted(&mut self, muted: bool) -> Result<(), String> {
        self.sync_microphone(muted || self.deafened).await?;
        self.muted = muted;
        Ok(())
    }

    pub(crate) async fn set_deafened(&mut self, deafened: bool) -> Result<(), String> {
        self.sync_microphone(self.muted || deafened).await?;
        self.deafened = deafened;
        self.sync_playout();
        Ok(())
    }

    pub(crate) async fn next_event(&mut self) -> Option<CallEvent> {
        while let Some(event) = self.events.recv().await {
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
                    if !self.wants_publication(identity.as_str(), &publication) {
                        track.disable();
                    }
                }
                RoomEvent::TrackSubscribed { publication, .. }
                | RoomEvent::TrackUnsubscribed { publication, .. }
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
                RoomEvent::ParticipantDisconnected(_) => {
                    return Some(CallEvent::RemoteVideoChanged);
                }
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
        None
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
            TrackSource::ScreenshareAudio => selected(TrackSource::Screenshare) && !self.deafened,
            _ => publication.kind() == TrackKind::Audio && !self.deafened,
        }
    }

    fn sync_publication(&self, identity: &str, publication: &RemoteTrackPublication) {
        let subscribed = self.wants_publication(identity, publication);
        if !subscribed && let Some(RemoteTrack::Audio(track)) = publication.track() {
            track.disable()
        }
        // LiveKit queues each request on a separate task. With auto-subscribe
        // off, an unnecessary unsubscribe can overtake the first subscribe.
        if publication.is_desired() != subscribed {
            publication.set_subscribed(subscribed);
        }
    }

    fn silence_microphone(&self) {
        if let Some(microphone) = &self.microphone {
            microphone.mute();
            if self.audio.is_recording_initialized() {
                let _ = self.audio.stop_recording();
            }
        }
    }

    async fn sync_microphone(&mut self, silent: bool) -> Result<(), String> {
        if silent {
            self.silence_microphone();
            if let Some(track) = &self.microphone {
                let local = self.room.local_participant();
                if local.get_track_publication(&track.sid()).is_none()
                    || local.unpublish_track(&track.sid()).await.is_ok()
                {
                    self.microphone = None;
                }
            }
            return Ok(());
        }

        let local = self.room.local_participant();
        if local.permission().is_some_and(|permission| {
            !permission.can_publish
                || (!permission.can_publish_sources.is_empty()
                    && !permission
                        .can_publish_sources
                        .contains(&(livekit_protocol::TrackSource::Microphone as i32)))
        }) {
            return Err("В этой комнате у вас нет разрешения на микрофон.".to_owned());
        }
        if self.audio.recording_devices().next().is_none() {
            return Err("Windows не обнаружила доступный микрофон.".to_owned());
        }
        if let Some(track) = &self.microphone
            && local.get_track_publication(&track.sid()).is_some()
        {
            self.audio
                .start_recording()
                .map_err(|_| "Не удалось включить микрофон Windows.".to_owned())?;
            track.unmute();
            return Ok(());
        }

        let track = LocalAudioTrack::create_audio_track("microphone", self.audio.rtc_source());
        track.mute();
        // Track the pending source so cancelling the join or publish still stops recording.
        self.microphone = Some(track.clone());
        let options = TrackPublishOptions {
            source: TrackSource::Microphone,
            ..TrackPublishOptions::default()
        };
        if local
            .publish_track(LocalTrack::Audio(track.clone()), options)
            .await
            .is_err()
        {
            self.silence_microphone();
            self.microphone = None;
            return Err("Не удалось подключить микрофон к комнате LiveKit.".to_owned());
        }
        if self.audio.start_recording().is_err() {
            self.silence_microphone();
            if local.unpublish_track(&track.sid()).await.is_ok() {
                self.microphone = None;
            }
            return Err("Не удалось включить микрофон Windows.".to_owned());
        }
        track.unmute();
        Ok(())
    }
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
