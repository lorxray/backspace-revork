use std::{borrow::Cow, future::Future, sync::Arc, time::Duration};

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
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
    time::timeout,
};

use crate::{
    audio_capture::{self, AudioCapture, AudioFrames, CaptureMode},
    screen_capture::{ScreenCapture, ScreenSelection},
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
    audio: Option<SystemAudio>,
    started: bool,
}

impl Tracks {
    fn disable(&self) {
        if let Some(track) = &self.video {
            track.mute();
        }
        if let Some(track) = &self.audio {
            track.track.mute();
            track.task.abort();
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
            if let Some(audio) = &self.audio {
                let _ = local.unpublish_track(&audio.track.sid()).await;
            }
        };
        let _ = timeout(STOP_TIMEOUT, async { tokio::join!(video, audio) }).await;
    }

    async fn stop_audio(&mut self) {
        if let Some(audio) = self.audio.take() {
            let sid = audio.track.sid();
            drop(audio);
            let _ = timeout(
                STOP_TIMEOUT,
                self.room.local_participant().unpublish_track(&sid),
            )
            .await;
        }
    }
}

impl Drop for Tracks {
    fn drop(&mut self) {
        self.disable();
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Active {
    pub(crate) monitor: bool,
    pub(crate) audio: bool,
}

pub(crate) enum Command {
    Replace(ScreenSelection, bool),
    Audio(bool),
}

pub(crate) enum Event {
    Started(Active),
    Changed(Active, Option<String>),
}

pub(crate) struct Control {
    pub(crate) stop: watch::Receiver<bool>,
    pub(crate) commands: mpsc::Receiver<Command>,
}

struct SystemAudio {
    track: LocalAudioTrack,
    task: JoinHandle<Result<(), String>>,
}

impl Drop for SystemAudio {
    fn drop(&mut self) {
        self.track.mute();
        self.task.abort();
    }
}

struct Prepared {
    capture: ScreenCapture,
    first: VideoFrame<I420Buffer>,
}

async fn stopped(stop: &watch::Receiver<bool>) {
    let _ = stop.clone().wait_for(|requested| *requested).await;
}

fn is_stopping(stop: &watch::Receiver<bool>) -> bool {
    *stop.borrow() || stop.has_changed().is_err()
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

pub(crate) async fn run<Response: Future<Output = ()> + Send>(
    room: Arc<Room>,
    selection: ScreenSelection,
    include_audio: bool,
    config: Config,
    control: Control,
    report: impl FnMut(Event) -> Response + Send,
) -> Result<(), String> {
    if is_stopping(&control.stop) {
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
        started: false,
    };
    let result = share(
        &mut tracks,
        selection,
        include_audio,
        config,
        control,
        report,
    )
    .await;
    tracks.disable();
    if tracks.started {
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

async fn share<Response: Future<Output = ()> + Send>(
    tracks: &mut Tracks,
    selection: ScreenSelection,
    include_audio: bool,
    config: Config,
    control: Control,
    report: impl FnMut(Event) -> Response + Send,
) -> Result<(), String> {
    let monitor = selection.is_monitor();
    let prepared = tokio::select! {
        biased;
        _ = stopped(&control.stop) => return Ok(()),
        result = prepare(selection, config) => result?,
    };
    let (source, video, options) = video_track(
        prepared.first.buffer.width(),
        prepared.first.buffer.height(),
        config,
    );
    video.mute();
    tracks.video = Some(video.clone());
    let local = tracks.room.local_participant();
    let publish = timeout(
        SHARE_TIMEOUT,
        local.publish_track(LocalTrack::Video(video.clone()), options),
    );
    tokio::pin!(publish);
    tokio::select! {
        biased;
        _ = stopped(&control.stop) => {
            drop(prepared);
            let _ = publish.await;
            return Ok(());
        }
        result = &mut publish => result,
    }
    .map_err(|_| "LiveKit не ответил на запрос публикации экрана.")?
    .map_err(|_| "LiveKit отклонил публикацию экрана.")?;
    if include_audio {
        tracks.audio = start_audio(&tracks.room, &control.stop).await?;
    }
    if is_stopping(&control.stop) {
        return Ok(());
    }

    video.unmute();
    tracks.started = true;
    let active = Active {
        monitor,
        audio: tracks.audio.is_some(),
    };
    let (changes, replacements) = mpsc::channel(1);
    let stop = control.stop.clone();
    let (video_result, ()) = tokio::join!(
        pump_video(source, prepared, replacements, config, &stop),
        apply_commands(tracks, active, config, control, changes, report)
    );
    video_result
}

async fn prepare(selection: ScreenSelection, config: Config) -> Result<Prepared, String> {
    let mut capture = selection
        .start(config.fps)
        .map_err(|error| error.to_string())?;
    let frame = timeout(SHARE_TIMEOUT, capture.next_frame())
        .await
        .map_err(|_| "Windows не вернула изображение выбранного источника.")?
        .map_err(|error| error.to_string())?
        .ok_or("Захват выбранного источника завершился.")?;
    let first = video_frame(frame.width, frame.height, &frame.bgra, 0, config.resolution)
        .ok_or("Размер изображения выбранного источника не поддерживается.")?;
    Ok(Prepared { capture, first })
}

struct Replacement {
    prepared: Prepared,
    applied: tokio::sync::oneshot::Sender<()>,
}

async fn pump_video(
    source: NativeVideoSource,
    prepared: Prepared,
    mut replacements: mpsc::Receiver<Replacement>,
    config: Config,
    stop: &watch::Receiver<bool>,
) -> Result<(), String> {
    let Prepared { mut capture, first } = prepared;
    source.capture_frame(&first);
    drop(first);
    loop {
        tokio::select! {
            biased;
            _ = stopped(stop) => return Ok(()),
            replacement = replacements.recv() => {
                let Some(Replacement { prepared, applied }) = replacement else {
                    return Ok(());
                };
                capture = prepared.capture;
                source.capture_frame(&prepared.first);
                let _ = applied.send(());
            }
            frame = capture.next_frame() => {
                let Some(frame) = frame.map_err(|error| error.to_string())? else {
                    return Ok(());
                };
                if let Some(frame) = video_frame(frame.width, frame.height, &frame.bgra, 0, config.resolution) {
                    source.capture_frame(&frame);
                }
            }
        }
    }
}

async fn apply_commands<Response: Future<Output = ()> + Send>(
    tracks: &mut Tracks,
    mut active: Active,
    config: Config,
    mut control: Control,
    changes: mpsc::Sender<Replacement>,
    mut report: impl FnMut(Event) -> Response + Send,
) {
    report(Event::Started(active)).await;
    loop {
        let error = tokio::select! {
            biased;
            _ = stopped(&control.stop) => return,
            _ = changes.closed() => return,
            command = control.commands.recv() => {
                let Some(command) = command else { return };
                apply_command(tracks, &mut active, config, &control.stop, &changes, command)
                    .await
                    .err()
            }
            result = async { (&mut tracks.audio.as_mut().expect("active audio task").task).await }, if tracks.audio.is_some() => {
                tracks.stop_audio().await;
                active.audio = false;
                Some(match result {
                    Ok(Err(error)) => error,
                    _ => "Windows остановила захват системного звука.".into(),
                })
            }
        };
        report(Event::Changed(active, error)).await;
    }
}

async fn apply_command(
    tracks: &mut Tracks,
    active: &mut Active,
    config: Config,
    stop: &watch::Receiver<bool>,
    changes: &mpsc::Sender<Replacement>,
    command: Command,
) -> Result<(), String> {
    let include_audio = match command {
        Command::Audio(enabled) => enabled,
        Command::Replace(selection, include_audio) => {
            if !can_publish(&tracks.room, false) {
                return Err("У вас нет разрешения на демонстрацию экрана в этом канале.".into());
            }
            let monitor = selection.is_monitor();
            let prepared = tokio::select! {
                biased;
                _ = stopped(stop) => return Ok(()),
                _ = changes.closed() => return Ok(()),
                result = prepare(selection, config) => result?,
            };
            let include_audio = monitor && include_audio;
            if !include_audio && active.audio {
                tracks.stop_audio().await;
                active.audio = false;
            }
            let (applied, wait) = tokio::sync::oneshot::channel();
            if changes
                .send(Replacement { prepared, applied })
                .await
                .is_err()
                || wait.await.is_err()
            {
                return Ok(());
            }
            active.monitor = monitor;
            include_audio
        }
    };

    if include_audio && !active.monitor {
        return Err("Системный звук доступен при захвате экрана.".into());
    }
    if include_audio && !active.audio {
        tracks.audio = start_audio(&tracks.room, stop).await?;
    } else if !include_audio && active.audio {
        tracks.stop_audio().await;
    }
    active.audio = tracks.audio.is_some();
    Ok(())
}

async fn start_audio(
    room: &Room,
    stop: &watch::Receiver<bool>,
) -> Result<Option<SystemAudio>, String> {
    if !can_publish(room, true) {
        return Err("У вас нет разрешения на передачу системного звука.".into());
    }
    let (guard, samples) = tokio::select! {
        biased;
        _ = stopped(stop) => return Ok(None),
        result = AudioCapture::start(CaptureMode::ExcludeBackspace) => {
            result.map_err(|error| error.to_string())?
        }
    };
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
    let options = TrackPublishOptions {
        source: TrackSource::ScreenshareAudio,
        stream: "screen-share".into(),
        dtx: false,
        audio_encoding: Some(livekit::options::audio::MUSIC_HIGH_QUALITY_STEREO.encoding),
        ..TrackPublishOptions::default()
    };
    let local = room.local_participant();
    let publish = timeout(
        SHARE_TIMEOUT,
        local.publish_track(LocalTrack::Audio(track.clone()), options),
    );
    tokio::pin!(publish);
    tokio::select! {
        biased;
        _ = stopped(stop) => {
            drop(guard);
            if let Ok(Ok(publication)) = publish.await {
                let _ = timeout(STOP_TIMEOUT, local.unpublish_track(&publication.sid())).await;
            }
            return Ok(None);
        }
        result = &mut publish => result,
    }
    .map_err(|_| "LiveKit не ответил на запрос публикации системного звука.")?
    .map_err(|_| "LiveKit отклонил публикацию системного звука.")?;
    if is_stopping(stop) || !can_publish(room, true) {
        drop(guard);
        let _ = timeout(STOP_TIMEOUT, local.unpublish_track(&track.sid())).await;
        return Ok(None);
    }
    track.unmute();
    let task = tokio::spawn(pump_audio(guard, source, samples));
    Ok(Some(SystemAudio { track, task }))
}

async fn pump_audio(
    _capture: AudioCapture,
    source: NativeAudioSource,
    mut samples: AudioFrames,
) -> Result<(), String> {
    loop {
        let data = samples
            .recv()
            .await
            .ok_or("Windows остановила захват системного звука.")?
            .map_err(|error| error.to_string())?;
        let frame = AudioFrame {
            samples_per_channel: audio_capture::SAMPLES_PER_CHANNEL,
            data: Cow::Owned(data),
            sample_rate: audio_capture::SAMPLE_RATE,
            num_channels: audio_capture::SYSTEM_CHANNELS,
        };
        source
            .capture_frame(&frame)
            .await
            .map_err(|_| "Не удалось отправить системный звук в LiveKit.")?;
    }
}
