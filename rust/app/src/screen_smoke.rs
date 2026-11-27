use std::{borrow::Cow, f64::consts::TAU, time::Duration};

use futures_util::StreamExt;
use livekit::{
    prelude::{
        LocalAudioTrack, LocalTrack, RemoteAudioTrack, RemoteTrack, RemoteVideoTrack, Room,
        RoomEvent, RoomOptions, TrackKind, TrackPublishOptions, TrackSource,
    },
    webrtc::{
        audio_source::native::NativeAudioSource,
        audio_stream::native::NativeAudioStream,
        prelude::{AudioFrame, AudioSourceOptions, RtcAudioSource},
        video_source::native::NativeVideoSource,
    },
};
use tokio::{sync::mpsc, time};

use crate::{
    api::{Api, VoiceToken},
    camera_share,
    remote_video::{self, RemoteVideo},
    screen_share,
    voice::{self, VideoTarget},
};

const RATE: u32 = 48_000;
const CHANNELS: u32 = 2;
const SAMPLES: u32 = RATE / 100;
const FREQUENCY: f64 = 900.0;
const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;

fn fixture(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name} for the loopback screen test"))
}

async fn publish(room: &Room) -> (NativeVideoSource, NativeAudioSource) {
    assert!(screen_share::can_publish(room, true));
    let (video_source, video, options) = screen_share::video_track(WIDTH, HEIGHT);
    let local = room.local_participant();
    let video = local
        .publish_track(LocalTrack::Video(video), options)
        .await
        .expect("publish screen video");
    assert_eq!(video.source(), TrackSource::Screenshare);

    let audio_source = NativeAudioSource::new(AudioSourceOptions::default(), RATE, CHANNELS, 40);
    let track = LocalAudioTrack::create_audio_track(
        "screen-share-audio",
        RtcAudioSource::Native(audio_source.clone()),
    );
    let audio = local
        .publish_track(
            LocalTrack::Audio(track),
            TrackPublishOptions {
                source: TrackSource::ScreenshareAudio,
                stream: "screen-share".into(),
                dtx: false,
                ..Default::default()
            },
        )
        .await
        .expect("publish screen audio");
    assert_eq!(audio.source(), TrackSource::ScreenshareAudio);
    (video_source, audio_source)
}

async fn subscribed(
    events: &mut mpsc::UnboundedReceiver<RoomEvent>,
) -> (RemoteVideoTrack, RemoteAudioTrack) {
    let mut video = None;
    let mut audio = None;
    loop {
        match events.recv().await.expect("viewer stays in the room") {
            RoomEvent::TrackPublished { publication, .. } => match publication.source() {
                TrackSource::Screenshare => {
                    assert_eq!(publication.kind(), TrackKind::Video);
                    publication.set_subscribed(true);
                }
                TrackSource::ScreenshareAudio => {
                    assert_eq!(publication.kind(), TrackKind::Audio);
                    publication.set_subscribed(true);
                }
                _ => {}
            },
            RoomEvent::TrackSubscribed {
                track, publication, ..
            } => match (track, publication.source()) {
                (RemoteTrack::Video(track), TrackSource::Screenshare) => video = Some(track),
                (RemoteTrack::Audio(track), TrackSource::ScreenshareAudio) => audio = Some(track),
                _ => {}
            },
            _ => {}
        }
        if let (Some(video), Some(audio)) = (&video, &audio) {
            return (video.clone(), audio.clone());
        }
    }
}

async fn feed_video(source: NativeVideoSource) {
    let mut bgra = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for _ in 0..HEIGHT {
        for x in 0..WIDTH {
            let pixel = if x < WIDTH / 2 {
                [24, 50, 210, 255]
            } else {
                [210, 50, 24, 255]
            };
            bgra.extend_from_slice(&pixel);
        }
    }
    let frame = screen_share::video_frame(WIDTH, HEIGHT, &bgra, 0)
        .expect("convert the fixture from captured BGRA");
    let mut tick = time::interval(Duration::from_millis(50));
    loop {
        tick.tick().await;
        source.capture_frame(&frame);
    }
}

async fn feed_audio(source: NativeAudioSource) {
    let mut tick = time::interval(Duration::from_millis(10));
    let phase_delta = TAU * FREQUENCY / f64::from(RATE);
    let mut phase = 0.0_f64;
    loop {
        tick.tick().await;
        let mut data = Vec::with_capacity((SAMPLES * CHANNELS) as usize);
        for _ in 0..SAMPLES {
            let sample = (phase.sin() * 6_000.0) as i16;
            data.extend_from_slice(&[sample, sample]);
            phase = (phase + phase_delta) % TAU;
        }
        source
            .capture_frame(&AudioFrame {
                data: Cow::Owned(data),
                sample_rate: RATE,
                num_channels: CHANNELS,
                samples_per_channel: SAMPLES,
            })
            .await
            .expect("feed synthetic screen audio");
    }
}

async fn see_pattern(video: RemoteVideo) {
    let mut tick = time::interval(Duration::from_millis(25));
    loop {
        tick.tick().await;
        if let Some(frame) = video.frame() {
            let pixel = |x| ((frame.width * (frame.height / 2) + x) * 4) as usize;
            let red = pixel(frame.width / 4);
            let blue = pixel(frame.width * 3 / 4);
            if frame.rgba[red] > 130
                && frame.rgba[red + 2] < 80
                && frame.rgba[blue] < 80
                && frame.rgba[blue + 2] > 130
            {
                assert_eq!((frame.width, frame.height), (WIDTH, HEIGHT));
                assert_eq!((frame.rgba[red + 3], frame.rgba[blue + 3]), (255, 255));
                return;
            }
        }
        assert!(
            !video.is_finished(),
            "the video decoder exited before the test pattern"
        );
    }
}

async fn hear_tone(track: RemoteAudioTrack) {
    let mut audio = NativeAudioStream::new(track.rtc_track(), RATE as i32, CHANNELS as i32);
    while let Some(frame) = audio.next().await {
        let phase_delta = TAU * FREQUENCY / f64::from(RATE);
        let (cosine, sine) = frame
            .data
            .iter()
            .step_by(CHANNELS as usize)
            .enumerate()
            .fold((0.0, 0.0), |(c, s), (index, sample)| {
                let (sin, cos) = (phase_delta * index as f64).sin_cos();
                (c + f64::from(*sample) * cos, s + f64::from(*sample) * sin)
            });
        if cosine.hypot(sine) / f64::from(frame.samples_per_channel) > 400.0 {
            return;
        }
    }
    panic!("screen audio closed before delivering the synthetic tone");
}

async fn fixture_grants(channel_variable: &str) -> (VoiceToken, VoiceToken) {
    let origin = fixture("BACKSPACE_NATIVE_TEST_ORIGIN");
    assert!(origin.starts_with("http://127.0.0.1:"));
    let channel = fixture(channel_variable);
    let sender_username = fixture("BACKSPACE_NATIVE_TEST_USERNAME");
    let sender_password = fixture("BACKSPACE_NATIVE_TEST_PASSWORD");
    let viewer_username = fixture("BACKSPACE_NATIVE_TEST_PEER_USERNAME");
    let viewer_password = fixture("BACKSPACE_NATIVE_TEST_PEER_PASSWORD");
    let api = Api::new().expect("initialize the API client");
    let (sender, viewer) = tokio::try_join!(
        api.login(&origin, &sender_username, &sender_password),
        api.login(&origin, &viewer_username, &viewer_password)
    )
    .expect("sign in both clients to the test Backspace");
    let (sender, viewer) = tokio::try_join!(
        api.voice_token(&sender, &channel),
        api.voice_token(&viewer, &channel)
    )
    .expect("grant both clients a LiveKit token");
    assert!(sender.url.as_str().starts_with("ws://127.0.0.1:"));
    assert_eq!(sender.url, viewer.url);
    (sender, viewer)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires the isolated Backspace and LiveKit fixtures"]
async fn isolated_server_native_screen_video_and_audio_round_trip() {
    let (sender, viewer) = fixture_grants("BACKSPACE_NATIVE_TEST_SCREEN_CHANNEL").await;
    let mut viewer_options = RoomOptions::default();
    viewer_options.auto_subscribe = false;
    time::timeout(Duration::from_secs(28), async {
        let ((sender, _), (viewer, mut events)) = tokio::try_join!(
            Room::connect(sender.url.as_str(), &sender.token, RoomOptions::default()),
            Room::connect(viewer.url.as_str(), &viewer.token, viewer_options)
        )
        .expect("connect both native clients to LiveKit");
        let (video_source, audio_source) = publish(&sender).await;
        let (video, audio) = subscribed(&mut events).await;
        let video = remote_video::spawn(video, || {});
        let (video_feeder, audio_feeder) = (feed_video(video_source), feed_audio(audio_source));
        tokio::select! {
            _ = video_feeder => unreachable!("synthetic video is continuous"),
            _ = audio_feeder => unreachable!("synthetic audio is continuous"),
            _ = async { tokio::join!(see_pattern(video), hear_tone(audio)); } => {}
        }
        let (sender, viewer) = tokio::join!(sender.close(), viewer.close());
        sender.expect("close the screen sender");
        viewer.expect("close the screen viewer");
    })
    .await
    .expect("receive both synthetic media tracks within the test deadline");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires the isolated Backspace and LiveKit fixtures"]
async fn isolated_server_native_camera_offer_and_video_round_trip() {
    let (sender, viewer) = fixture_grants("BACKSPACE_NATIVE_TEST_CAMERA_CHANNEL").await;
    time::timeout(Duration::from_secs(28), async {
        let (sender, _) = Room::connect(sender.url.as_str(), &sender.token, RoomOptions::default())
            .await
            .expect("connect the camera publisher");
        eprintln!("camera fixture: publisher connected");
        let mut viewer = voice::connect(viewer.url.as_str(), &viewer.token, Default::default())
            .await
            .expect("connect the actual native viewer");
        eprintln!("camera fixture: viewer connected");

        assert!(camera_share::can_publish(&sender));
        let local = sender.local_participant();
        let (source, track, options) = camera_share::video_track(WIDTH, HEIGHT);
        let publication = local
            .publish_track(LocalTrack::Video(track), options)
            .await
            .expect("publish a synthetic Camera track");
        let target = VideoTarget {
            identity: local.identity().to_string(),
            source: TrackSource::Camera,
        };
        while !viewer
            .video_offers()
            .iter()
            .any(|offer| offer.target == target)
        {
            viewer
                .next_event()
                .await
                .expect("camera offer notifications");
        }
        assert!(viewer.current_video().is_none());
        eprintln!("camera fixture: viewer sees the offer");
        viewer.watch_video(Some(target.clone())).await;
        let receive_video = async {
            loop {
                if let Some((selected, track)) = viewer.current_video() {
                    assert!(selected == target);
                    eprintln!("camera fixture: viewer attached track");
                    see_pattern(remote_video::spawn(track, || {})).await;
                    return;
                }
                viewer
                    .next_event()
                    .await
                    .expect("subscribe to the Camera track");
            }
        };
        tokio::select! {
            _ = feed_video(source) => unreachable!("synthetic video is continuous"),
            _ = receive_video => {}
        }
        eprintln!("camera fixture: viewer received the image");
        local
            .unpublish_track(&publication.sid())
            .await
            .expect("stop the synthetic camera");
        while viewer
            .video_offers()
            .iter()
            .any(|offer| offer.target == target)
        {
            viewer
                .next_event()
                .await
                .expect("camera shutdown notification");
        }
        viewer.close().await.expect("close the native viewer");
        sender.close().await.expect("close the camera publisher");
    })
    .await
    .expect("receive and stop a test Camera track");
}
