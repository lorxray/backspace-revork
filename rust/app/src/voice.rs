use std::sync::Arc;

use livekit::prelude::{
    LocalAudioTrack, LocalTrack, PlatformAudio, RemoteTrack, RemoteTrackPublication, Room,
    RoomEvent, RoomOptions, TrackKind, TrackPublishOptions, TrackSource,
};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CallEvent {
    Reconnecting,
    Reconnected,
    Disconnected,
}

pub(crate) struct Call {
    room: Arc<Room>,
    events: mpsc::UnboundedReceiver<RoomEvent>,
    audio: PlatformAudio,
    microphone: Option<LocalAudioTrack>,
    muted: bool,
    deafened: bool,
    closed: bool,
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
    };
    call.sync_playout();
    Ok(call)
}

impl Call {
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
                RoomEvent::TrackPublished { publication, .. } => {
                    self.sync_publication(&publication);
                }
                RoomEvent::TrackSubscribed {
                    track: RemoteTrack::Audio(track),
                    ..
                } if self.deafened => {
                    track.disable();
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
            for publication in participant.track_publications().values() {
                self.sync_publication(publication);
            }
        }
    }

    fn sync_publication(&self, publication: &RemoteTrackPublication) {
        if publication.kind() != TrackKind::Audio
            || publication.source() == TrackSource::ScreenshareAudio
        {
            return;
        }
        if self.deafened
            && let Some(RemoteTrack::Audio(track)) = publication.track()
        {
            track.disable();
        }
        // Request the desired subscription even if WebRTC has not attached a track yet.
        publication.set_subscribed(!self.deafened);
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
            self.sync_playout();
            let room = Arc::clone(&self.room);
            runtime.spawn(async move {
                let _ = room.close().await;
            });
        }
    }
}
