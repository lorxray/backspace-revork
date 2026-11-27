use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
use url::{Host, Url};

use super::{App, Envelope, egui};
use crate::api::Session;

type Observer = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn required_env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name} for the isolated voice test"))
}

fn loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    }
}

fn drain(app: &mut App) {
    while let Ok(Envelope { session, update }) = app.rx.try_recv() {
        if session == app.session_id {
            app.apply(update);
        }
    }
}

fn wait_for_app(app: &mut App, step: &str, complete: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        drain(app);
        if complete(app) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {step}, status: {:?}, voice status: {:?}",
            app.status,
            app.voice_status,
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

async fn wait_for_frame(socket: &mut Observer, step: &str, matches: impl Fn(&Value) -> bool) {
    timeout(Duration::from_secs(10), async {
        while let Some(message) = socket.next().await {
            match message.expect("the observer reads its local WebSocket") {
                Message::Text(text) => {
                    if serde_json::from_str::<Value>(&text).is_ok_and(|frame| matches(&frame)) {
                        return;
                    }
                }
                Message::Ping(_) => socket.flush().await.expect("send the observer pong"),
                Message::Close(_) => break,
                _ => {}
            }
        }
        panic!("observer disconnected before {step}");
    })
    .await
    .unwrap_or_else(|_| panic!("observer did not receive {step}"));
}

async fn observe(session: &Session) -> Observer {
    let mut url = session.origin.join("/ws").expect("fixture WebSocket path");
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme).expect("fixture WebSocket scheme");
    let (mut socket, _) = timeout(Duration::from_secs(10), connect_async(url.as_str()))
        .await
        .expect("observer connection deadline")
        .expect("observer connects to local Backspace");
    socket
        .send(Message::Text(
            json!({ "type": "auth", "token": session.token, "client": "desktop" })
                .to_string()
                .into(),
        ))
        .await
        .expect("send observer authentication");
    wait_for_frame(&mut socket, "observer ready", |frame| {
        frame["type"] == "ready"
    })
    .await;
    socket
}

fn voice_frame(frame: &Value, event: &str, user: &str, channel: &str) -> bool {
    frame["type"] == event && frame["userId"] == user && frame["channelId"] == channel
}

#[test]
#[ignore = "requires separate local Backspace and LiveKit fixtures"]
fn isolated_server_native_voice_round_trip() {
    let server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    let origin = Url::parse(&server).expect("fixture origin is a valid URL");
    assert!(
        loopback(&origin) && matches!(origin.scheme(), "http" | "https"),
        "Backspace fixture uses an explicit HTTP(S) loopback address",
    );
    let space = required_env("BACKSPACE_NATIVE_TEST_SPACE");
    let channel = required_env("BACKSPACE_NATIVE_TEST_VOICE_CHANNEL");
    let mut app = App::new(&egui::Context::default()).expect("native app starts");
    app.server = server.clone();
    app.username = required_env("BACKSPACE_NATIVE_TEST_USERNAME");
    app.password = required_env("BACKSPACE_NATIVE_TEST_PASSWORD");

    app.login();
    wait_for_app(&mut app, "REST login", |app| !app.logging_in);
    let session = app
        .session
        .clone()
        .unwrap_or_else(|| panic!("REST fixture login failed: {:?}", app.status));
    wait_for_app(
        &mut app,
        "authenticated Backspace WebSocket and fixture space",
        |app| app.socket_ready && app.spaces.iter().any(|item| item.id == space),
    );
    if app.selected_space.as_deref() != Some(space.as_str()) {
        app.select_space(space);
    }
    wait_for_app(&mut app, "fixture voice channel", |app| {
        !app.loading_channels
            && app
                .channels
                .iter()
                .any(|item| item.id == channel && item.kind == "voice")
    });

    let grant = app
        .runtime
        .block_on(app.api.voice_token(&session, &channel))
        .expect("local Backspace issues a LiveKit token");
    assert!(
        loopback(&grant.url),
        "LiveKit fixture uses a loopback address"
    );
    let mut observer = app.runtime.block_on(observe(&session));

    app.join_voice(channel.clone());
    assert!(app.voice_connecting);
    wait_for_app(&mut app, "LiveKit join", |app| !app.voice_connecting);
    assert!(
        app.voice_active,
        "LiveKit join failed: {:?}",
        app.voice_status
    );
    assert_eq!(app.voice_channel.as_deref(), Some(channel.as_str()));
    assert!(app.voice_muted);
    assert!(!app.voice_deafened);
    assert!(
        app.microphone_blocker().is_none(),
        "the mic can be enabled by a member with the default grant"
    );

    let user = session.user.id.as_str();
    let channel_id = channel.as_str();
    app.runtime.block_on(wait_for_frame(
        &mut observer,
        "Backspace voice join",
        |frame| {
            voice_frame(frame, "voice_state_update", user, channel_id) && frame["action"] == "join"
        },
    ));
    app.runtime.block_on(wait_for_frame(
        &mut observer,
        "initial muted voice status",
        |frame| {
            voice_frame(frame, "voice_status_update", user, channel_id)
                && frame["isMuted"].as_bool() == Some(true)
                && frame["isDeafened"].as_bool() == Some(false)
        },
    ));

    let mut viewer = App::new(&egui::Context::default()).expect("voice roster viewer starts");
    viewer.server = server;
    viewer.username = required_env("BACKSPACE_NATIVE_TEST_PEER_USERNAME");
    viewer.password = required_env("BACKSPACE_NATIVE_TEST_PEER_PASSWORD");
    viewer.login();
    wait_for_app(
        &mut viewer,
        "voice roster snapshot and space profiles",
        |viewer| {
            viewer.socket_ready
                && viewer.voice_roster.occupants(channel_id) == [user]
                && viewer.voice_roster.elapsed_seconds(channel_id).is_some()
                && viewer.voice_roster.status(user).is_muted
                && viewer.space_details.as_ref().is_some_and(|details| {
                    details.members.iter().any(|member| {
                        member.user_id == user
                            && member.user.account.avatar.as_deref() == Some("fixture-avatar.png")
                    })
                })
        },
    );
    wait_for_app(
        &mut viewer,
        "avatar texture from the server upload",
        |viewer| viewer.profile_image("fixture-avatar.png").is_some(),
    );
    assert!(viewer.voice_channel.is_none());

    for deafened in [true, false] {
        app.toggle_voice_deafen();
        wait_for_app(&mut app, "self deafen applied", |app| {
            app.voice_applied.deafened == deafened
        });
        assert!(app.voice_muted);
        assert_eq!(app.voice_deafened, deafened);
        assert_eq!(app.microphone_blocker().is_some(), deafened);
        app.runtime.block_on(wait_for_frame(
            &mut observer,
            "updated Backspace voice status",
            |frame| {
                voice_frame(frame, "voice_status_update", user, channel_id)
                    && frame["isMuted"].as_bool() == Some(true)
                    && frame["isDeafened"].as_bool() == Some(deafened)
            },
        ));
        wait_for_app(
            &mut viewer,
            "live voice status outside the channel",
            |viewer| viewer.voice_roster.status(user).is_deafened == deafened,
        );
    }

    app.leave_voice();
    assert!(app.voice_channel.is_none());
    assert!(!app.voice_active);
    assert!(!app.voice_connecting);
    assert!(app.voice_muted);
    assert!(!app.voice_deafened);
    app.runtime.block_on(wait_for_frame(
        &mut observer,
        "Backspace voice leave",
        |frame| {
            voice_frame(frame, "voice_state_update", user, channel_id) && frame["action"] == "leave"
        },
    ));
    wait_for_app(
        &mut viewer,
        "live voice leave outside the channel",
        |viewer| viewer.voice_roster.occupants(channel_id).is_empty(),
    );
    drain(&mut app);
    assert!(app.socket_ready);
    viewer.logout();
    app.logout();
}
