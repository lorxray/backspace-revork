use std::{borrow::Cow, f64::consts::TAU, time::Duration};

use futures_util::StreamExt;
use livekit::{
    prelude::{
        LocalAudioTrack, LocalTrack, RemoteTrack, Room, RoomEvent, RoomOptions,
        TrackPublishOptions, TrackSource,
    },
    webrtc::{
        audio_source::native::NativeAudioSource,
        audio_stream::native::NativeAudioStream,
        prelude::{AudioFrame, AudioSourceOptions, RtcAudioSource},
    },
};
use tokio::{sync::mpsc::UnboundedReceiver, time};

use crate::api::Api;

const RATE: u32 = 48_000;
const FRAMESIZE: usize = 480;

fn fixture(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name} for the loopback media test"))
}

async fn publish_tone(room: &Room) -> NativeAudioSource {
    let source = NativeAudioSource::new(AudioSourceOptions::default(), RATE, 1, 100);
    let track = LocalAudioTrack::create_audio_track(
        "native-fixture-tone",
        RtcAudioSource::Native(source.clone()),
    );
    room.local_participant()
        .publish_track(
            LocalTrack::Audio(track),
            TrackPublishOptions {
                source: TrackSource::Microphone,
                ..Default::default()
            },
        )
        .await
        .expect("publish the synthetic voice track");
    source
}

async fn feed_tone(source: NativeAudioSource, frequency: f64) {
    let mut tick = time::interval(Duration::from_millis(10));
    let phase_delta = TAU * frequency / f64::from(RATE);
    for frame in 0..180 {
        tick.tick().await;
        let data = (0..FRAMESIZE)
            .map(|sample| {
                ((phase_delta * ((frame * FRAMESIZE + sample) as f64)).sin() * 6_000.0) as i16
            })
            .collect();
        source
            .capture_frame(&AudioFrame {
                data: Cow::Owned(data),
                sample_rate: RATE,
                num_channels: 1,
                samples_per_channel: 480,
            })
            .await
            .expect("feed PCM to the synthetic voice track");
    }
}

fn tone_level(data: &[i16], frequency: f64) -> f64 {
    let phase_delta = TAU * frequency / f64::from(RATE);
    let (cosine, sine) = data
        .iter()
        .enumerate()
        .fold((0.0, 0.0), |(c, s), (index, sample)| {
            let (sin, cos) = (phase_delta * index as f64).sin_cos();
            (c + f64::from(*sample) * cos, s + f64::from(*sample) * sin)
        });
    cosine.hypot(sine) / data.len() as f64
}

async fn hear_tone(events: &mut UnboundedReceiver<RoomEvent>, expected: f64, other: f64) {
    time::timeout(Duration::from_secs(15), async {
        let track = loop {
            if let RoomEvent::TrackSubscribed {
                track: RemoteTrack::Audio(track),
                ..
            } = events.recv().await.expect("room stays connected")
            {
                break track;
            }
        };
        let mut input = NativeAudioStream::new(track.rtc_track(), RATE as i32, 1);
        let mut matching = 0;
        while let Some(frame) = input.next().await {
            if !frame.data.is_empty() {
                let level = tone_level(&frame.data, expected);
                if level > 200.0 && level > 4.0 * tone_level(&frame.data, other) {
                    matching += 1;
                    if matching >= 3 {
                        return;
                    }
                }
            }
        }
        panic!("the receiving track closed before delivering its tone");
    })
    .await
    .expect("receive the other participant's tone through LiveKit");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires the isolated Backspace and LiveKit fixtures"]
async fn isolated_server_native_media_transmits_both_ways() {
    let origin = fixture("BACKSPACE_NATIVE_TEST_ORIGIN");
    assert!(origin.starts_with("http://127.0.0.1:"));
    let channel = fixture("BACKSPACE_NATIVE_TEST_AUDIO_CHANNEL");
    let a_username = fixture("BACKSPACE_NATIVE_TEST_USERNAME");
    let a_password = fixture("BACKSPACE_NATIVE_TEST_PASSWORD");
    let b_username = fixture("BACKSPACE_NATIVE_TEST_PEER_USERNAME");
    let b_password = fixture("BACKSPACE_NATIVE_TEST_PEER_PASSWORD");
    let api = Api::new().expect("initialize the API client");
    let (a, b) = tokio::try_join!(
        api.login(&origin, &a_username, &a_password),
        api.login(&origin, &b_username, &b_password),
    )
    .expect("sign in to the local Backspace fixture");
    assert_ne!(a.user.id, b.user.id);
    let (a, b) = tokio::try_join!(api.voice_token(&a, &channel), api.voice_token(&b, &channel))
        .expect("get both room tokens");
    assert!(a.url.as_str().starts_with("ws://127.0.0.1:"));
    assert_eq!(a.url, b.url);
    let ((a, mut events_a), (b, mut events_b)) = time::timeout(Duration::from_secs(20), async {
        tokio::try_join!(
            Room::connect(a.url.as_str(), &a.token, RoomOptions::default()),
            Room::connect(b.url.as_str(), &b.token, RoomOptions::default()),
        )
    })
    .await
    .expect("room handshake has a deadline")
    .expect("connect two native LiveKit clients");
    let (source_a, source_b) = tokio::join!(publish_tone(&a), publish_tone(&b));
    tokio::join!(
        feed_tone(source_a, 700.0),
        feed_tone(source_b, 1100.0),
        hear_tone(&mut events_a, 1100.0, 700.0),
        hear_tone(&mut events_b, 700.0, 1100.0),
    );
    let (a, b) = tokio::join!(a.close(), b.close());
    a.expect("close the first room connection");
    b.expect("close the second room connection");
}
