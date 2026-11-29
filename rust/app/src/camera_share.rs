use std::{sync::Arc, time::Duration};

use livekit::{
    prelude::{
        ConnectionState, LocalTrack, LocalVideoTrack, Room, TrackPublishOptions, TrackSource,
    },
    webrtc::{
        prelude::VideoBuffer,
        video_source::{RtcVideoSource, VideoResolution, native::NativeVideoSource},
    },
};
use tokio::{sync::oneshot, time::timeout};

use crate::{camera_capture::CameraDevice, screen_share::video_frame};

const START_TIMEOUT: Duration = Duration::from_secs(8);
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
const NO_PERMISSION: &str = "У вас нет разрешения на камеру в этом канале.";

pub(crate) fn can_publish(room: &Room) -> bool {
    room.local_participant()
        .permission()
        .is_some_and(|permission| {
            permission.can_publish
                && (permission.can_publish_sources.is_empty()
                    || permission
                        .can_publish_sources
                        .contains(&(livekit_protocol::TrackSource::Camera as i32)))
        })
}

pub(crate) fn video_track(
    width: u32,
    height: u32,
) -> (NativeVideoSource, LocalVideoTrack, TrackPublishOptions) {
    let source = NativeVideoSource::new(VideoResolution { width, height }, false);
    let track =
        LocalVideoTrack::create_video_track("camera", RtcVideoSource::Native(source.clone()));
    let options = TrackPublishOptions {
        source: TrackSource::Camera,
        ..TrackPublishOptions::default()
    };
    (source, track, options)
}

struct CameraTrack(LocalVideoTrack);

impl Drop for CameraTrack {
    fn drop(&mut self) {
        self.0.mute();
    }
}

pub(crate) async fn run(
    room: Arc<Room>,
    device: CameraDevice,
    mut stop: oneshot::Receiver<()>,
    active: impl AsyncFnOnce(),
) -> Result<(), String> {
    if stop.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
        return Ok(());
    }
    ensure_available(&room)?;
    let mut capture = device.start().map_err(|error| error.to_string())?;
    let first = tokio::select! {
        biased;
        _ = &mut stop => return Ok(()),
        frame = timeout(START_TIMEOUT, capture.next_frame()) => {
            frame
                .map_err(|_| "Windows не вернула изображение с камеры вовремя.")?
                .map_err(|error| error.to_string())?
                .ok_or("Камера прекратила захват до получения первого кадра.")?
        }
    };
    ensure_available(&room)?;
    let first = video_frame(first.width, first.height, &first.bgra, 0, 0)
        .ok_or("Формат изображения камеры не поддерживается.")?;
    let (source, track, options) = video_track(first.buffer.width(), first.buffer.height());
    // Publishing may finish after a cancellation. Keep it muted until the camera is ready.
    track.mute();
    let track = CameraTrack(track);
    let local = room.local_participant();
    let result = async {
        if stop.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
            return Ok(());
        }
        let publish = timeout(
            START_TIMEOUT,
            local.publish_track(LocalTrack::Video(track.0.clone()), options),
        );
        tokio::pin!(publish);
        let published = tokio::select! {
            biased;
            _ = &mut stop => {
                // Stop capture first. Let an in-flight publication settle so it can be removed.
                drop(capture);
                let _ = publish.await;
                return Ok(());
            }
            result = &mut publish => result,
        };
        published
            .map_err(|_| "LiveKit не ответил на запрос публикации камеры.")?
            .map_err(|_| "LiveKit отклонил публикацию камеры.")?;
        ensure_available(&room)?;
        if stop.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
            return Ok(());
        }

        track.0.unmute();
        source.capture_frame(&first);
        tokio::select! {
            biased;
            _ = &mut stop => return Ok(()),
            _ = active() => {}
        }
        loop {
            tokio::select! {
                biased;
                _ = &mut stop => return Ok(()),
                frame = capture.next_frame() => {
                    let Some(frame) = frame.map_err(|error| error.to_string())? else {
                        return Ok(());
                    };
                    ensure_available(&room)?;
                    if let Some(frame) = video_frame(frame.width, frame.height, &frame.bgra, 0, 0) {
                        source.capture_frame(&frame);
                    }
                }
            }
        }
    }
    .await;
    track.0.mute();
    let _ = timeout(STOP_TIMEOUT, local.unpublish_track(&track.0.sid())).await;
    result
}

fn ensure_available(room: &Room) -> Result<(), String> {
    if room.connection_state() != ConnectionState::Connected {
        return Err("Камера доступна после подключения к голосовому каналу.".into());
    }
    if !can_publish(room) {
        return Err(NO_PERMISSION.into());
    }
    Ok(())
}
