use std::{borrow::Cow, sync::Arc, time::Duration};

use livekit::{
    options::{VideoCodec, VideoEncoding},
    prelude::{
        ConnectionState, DataPacket, LocalAudioTrack, LocalTrack, LocalVideoTrack, Room,
        TrackPublishOptions, TrackSource,
    },
    webrtc::{
        audio_source::native::NativeAudioSource,
        native::yuv_helper::argb_to_i420,
        prelude::{AudioFrame, AudioSourceOptions, I420Buffer, RtcAudioSource, VideoBuffer},
        video_frame::{VideoFrame, VideoRotation},
        video_source::{RtcVideoSource, VideoResolution, native::NativeVideoSource},
    },
};
use tokio::{sync::oneshot, time::timeout};

use crate::{
    audio_capture::{self, AudioCapture, CaptureMode},
    screen_capture::ScreenSelection,
};

const SHARE_TIMEOUT: Duration = Duration::from_secs(8);
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const MAX_VIDEO_PIXELS: u32 = 4096 * 2160;

#[derive(Clone, Copy)]
pub(crate) struct Config {
    pub(crate) resolution: u32,
    pub(crate) fps: u16,
    pub(crate) text: bool,
    pub(crate) codec: VideoCodec,
    pub(crate) bitrate: Option<u16>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            resolution: 1080,
            fps: 30,
            text: true,
            codec: VideoCodec::VP9,
            bitrate: None,
        }
    }
}

/// Owns the local tracks so every exit path stops sending before cleanup.
struct Tracks {
    room: Arc<Room>,
    video: Option<LocalVideoTrack>,
    audio: Option<LocalAudioTrack>,
}

impl Tracks {
    fn disable(&self) {
        if let Some(track) = &self.video {
            track.mute();
        }
        if let Some(track) = &self.audio {
            track.mute();
        }
    }

    async fn unpublish(&self) {
        let local = self.room.local_participant();
        let video = async {
            if let Some(track) = &self.video {
                let _ = local.unpublish_track(&track.sid()).await;
            }
        };
        let audio = async {
            if let Some(track) = &self.audio {
                let _ = local.unpublish_track(&track.sid()).await;
            }
        };
        let _ = timeout(STOP_TIMEOUT, async { tokio::join!(video, audio) }).await;
    }
}

impl Drop for Tracks {
    fn drop(&mut self) {
        self.disable();
    }
}

pub(crate) fn can_publish(room: &Room, include_audio: bool) -> bool {
    room.local_participant()
        .permission()
        .is_some_and(|permission| {
            let sources = &permission.can_publish_sources;
            permission.can_publish
                && (sources.is_empty()
                    || (sources.contains(&(livekit_protocol::TrackSource::ScreenShare as i32))
                        && (!include_audio
                            || sources.contains(
                                &(livekit_protocol::TrackSource::ScreenShareAudio as i32),
                            ))))
        })
}

pub(crate) fn video_frame(
    width: u32,
    height: u32,
    bgra: &[u8],
    timestamp_us: i64,
    resolution: u32,
) -> Option<VideoFrame<I420Buffer>> {
    if width == 0
        || height == 0
        || width > 8192
        || height > 8192
        || u64::from(width) * u64::from(height) > 16_777_216
        || bgra.len() != width as usize * height as usize * 4
    {
        return None;
    }
    let mut buffer = I420Buffer::new(width, height);
    let (stride_y, stride_u, stride_v) = buffer.strides();
    let (y, u, v) = buffer.data_mut();
    // libyuv's ARGB naming describes the word order. On Windows x64 the bytes are BGRA.
    argb_to_i420(
        bgra,
        width * 4,
        y,
        stride_y,
        u,
        stride_u,
        v,
        stride_v,
        width as i32,
        height as i32,
    );
    let pixels_scale = (f64::from(MAX_VIDEO_PIXELS) / f64::from(width * height)).sqrt();
    let resolution_scale = if resolution == 0 {
        1.0
    } else {
        f64::from(resolution) / f64::from(width.min(height))
    };
    let scale = pixels_scale.min(resolution_scale);
    if scale < 1.0 {
        let scaled_width = ((f64::from(width) * scale).floor() as i32 & !1).max(2);
        let scaled_height = ((f64::from(height) * scale).floor() as i32 & !1).max(2);
        buffer = buffer.scale(scaled_width, scaled_height);
    }
    Some(VideoFrame {
        rotation: VideoRotation::VideoRotation0,
        timestamp_us,
        frame_metadata: None,
        buffer,
    })
}

pub(crate) fn video_track(
    width: u32,
    height: u32,
    config: Config,
) -> (NativeVideoSource, LocalVideoTrack, TrackPublishOptions) {
    let source = NativeVideoSource::new(VideoResolution { width, height }, true);
    let track =
        LocalVideoTrack::create_video_track("screen-share", RtcVideoSource::Native(source.clone()));
    let options = TrackPublishOptions {
        source: TrackSource::Screenshare,
        stream: "screen-share".into(),
        video_codec: config.codec,
        degradation_preference: Some(if config.text {
            livekit::options::DegradationPreference::MaintainResolution
        } else {
            livekit::options::DegradationPreference::MaintainFramerate
        }),
        video_encoding: Some(VideoEncoding {
            max_framerate: f64::from(config.fps),
            max_bitrate: config.bitrate.map_or_else(
                || {
                    (u64::from(width) * u64::from(height) * u64::from(config.fps) / 12)
                        .clamp(600_000, 25_000_000)
                },
                |mbps| u64::from(mbps) * 1_000_000,
            ),
        }),
        ..TrackPublishOptions::default()
    };
    (source, track, options)
}

pub(crate) async fn run(
    room: Arc<Room>,
    selection: ScreenSelection,
    include_audio: bool,
    config: Config,
    mut stop: oneshot::Receiver<()>,
    active: impl AsyncFnOnce(),
) -> Result<(), String> {
    if stop.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
        return Ok(());
    }
    if (include_audio && !selection.is_monitor())
        || room.connection_state() != ConnectionState::Connected
        || !can_publish(&room, include_audio)
    {
        return Err("У вас нет разрешения на демонстрацию экрана в этом канале.".into());
    }
    let mut tracks = Tracks {
        room,
        video: None,
        audio: None,
    };
    let mut started = false;
    let result = share(
        &mut tracks,
        selection,
        include_audio,
        config,
        &mut stop,
        async || {
            started = true;
            active().await;
        },
    )
    .await;
    tracks.disable();
    if started {
        let local = tracks.room.local_participant();
        let packet = DataPacket {
            payload: br#"{"type":"stream_stop"}"#.to_vec(),
            reliable: true,
            ..Default::default()
        };
        let _ = timeout(Duration::from_millis(300), local.publish_data(packet)).await;
    }
    tracks.unpublish().await;
    result
}

async fn share(
    tracks: &mut Tracks,
    selection: ScreenSelection,
    include_audio: bool,
    config: Config,
    stop: &mut oneshot::Receiver<()>,
    active: impl AsyncFnOnce(),
) -> Result<(), String> {
    let mut capture = selection
        .start(config.fps)
        .map_err(|error| error.to_string())?;
    let first = tokio::select! {
        biased;
        _ = &mut *stop => return Ok(()),
        frame = timeout(SHARE_TIMEOUT, capture.next_frame()) => {
            frame.map_err(|_| "Windows не вернула изображение выбранного источника.")?
                .map_err(|error| error.to_string())?
        }
    };
    let first = match first {
        Some(frame) => video_frame(frame.width, frame.height, &frame.bgra, 0, config.resolution)
            .ok_or("Размер изображения выбранного источника не поддерживается.")?,
        None => return Ok(()),
    };
    let loopback = if include_audio {
        let input = tokio::select! {
            biased;
            _ = &mut *stop => return Ok(()),
            result = timeout(SHARE_TIMEOUT, AudioCapture::start(CaptureMode::ExcludeBackspace)) => {
                result.map_err(|_| "Windows не запустила захват системного звука вовремя.")?
                    .map_err(|error| error.to_string())?
            }
        };
        Some(input)
    } else {
        None
    };
    let (video_source, video, options) =
        video_track(first.buffer.width(), first.buffer.height(), config);
    video.mute();
    tracks.video = Some(video.clone());
    let local = tracks.room.local_participant();
    let publish = timeout(
        SHARE_TIMEOUT,
        local.publish_track(LocalTrack::Video(video), options),
    );
    tokio::pin!(publish);
    tokio::select! {
        biased;
        _ = &mut *stop => {
            drop(capture);
            drop(loopback);
            let _ = publish.await;
            return Ok(());
        }
        result = &mut publish => result,
    }
    .map_err(|_| "LiveKit не ответил на запрос публикации экрана.")?
    .map_err(|_| "LiveKit отклонил публикацию экрана.")?;
    if stop.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
        return Ok(());
    }
    let (audio_source, _audio_guard, mut samples) = if let Some((guard, samples)) = loopback {
        let source = NativeAudioSource::new(
            AudioSourceOptions::default(),
            audio_capture::SAMPLE_RATE,
            audio_capture::SYSTEM_CHANNELS,
            40,
        );
        let track = LocalAudioTrack::create_audio_track(
            "screen-share-audio",
            RtcAudioSource::Native(source.clone()),
        );
        track.mute();
        tracks.audio = Some(track.clone());
        let options = TrackPublishOptions {
            source: TrackSource::ScreenshareAudio,
            stream: "screen-share".into(),
            dtx: false,
            audio_encoding: Some(livekit::options::audio::MUSIC_HIGH_QUALITY_STEREO.encoding),
            ..TrackPublishOptions::default()
        };
        let publish = timeout(
            SHARE_TIMEOUT,
            local.publish_track(LocalTrack::Audio(track), options),
        );
        tokio::pin!(publish);
        tokio::select! {
            biased;
            _ = &mut *stop => {
                drop(capture);
                drop(guard);
                let _ = publish.await;
                return Ok(());
            }
            result = &mut publish => result,
        }
        .map_err(|_| "LiveKit не ответил на запрос публикации системного звука.")?
        .map_err(|_| "LiveKit отклонил публикацию системного звука.")?;
        (Some(source), Some(guard), Some(samples))
    } else {
        (None, None, None)
    };
    if stop.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
        return Ok(());
    }
    if let Some(track) = &tracks.video {
        track.unmute();
    }
    if let Some(track) = &tracks.audio {
        track.unmute();
    }
    video_source.capture_frame(&first);
    drop(first);
    tokio::select! {
        biased;
        _ = &mut *stop => return Ok(()),
        _ = active() => {}
    }
    loop {
        tokio::select! {
            _ = &mut *stop => return Ok(()),
            frame = capture.next_frame() => {
                let Some(frame) = frame.map_err(|error| error.to_string())? else {
                    return Ok(());
                };
                if stop.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
                    return Ok(());
                }
                if let Some(frame) = video_frame(frame.width, frame.height, &frame.bgra, 0, config.resolution) {
                    video_source.capture_frame(&frame);
                }
            }
            packet = async { samples.as_mut().unwrap().recv().await }, if samples.is_some() => {
                let data = packet
                    .ok_or("Windows остановила захват системного звука.")?
                    .map_err(|error| error.to_string())?;
                let frame = AudioFrame {
                    samples_per_channel: audio_capture::SAMPLES_PER_CHANNEL,
                    data: Cow::Owned(data),
                    sample_rate: audio_capture::SAMPLE_RATE,
                    num_channels: audio_capture::SYSTEM_CHANNELS,
                };
                let source = audio_source.as_ref().expect("the sample receiver has a LiveKit source");
                tokio::select! {
                    biased;
                    _ = &mut *stop => return Ok(()),
                    result = source.capture_frame(&frame) => {
                        result.map_err(|_| "Не удалось отправить системный звук в LiveKit.")?;
                    }
                }
            }
        }
    }
}
