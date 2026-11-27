use std::time::{Duration, Instant};

use livekit::prelude::ConnectionState;
use url::Url;

use super::{App, ChatKind, Envelope, egui};
use crate::dm_call::State;

fn required_env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name} for the isolated DM call test"))
}

fn drain(app: &mut App) {
    while let Ok(Envelope { session, update }) = app.rx.try_recv() {
        if session == app.session_id {
            app.apply(update);
        }
    }
}

fn wait_for_apps(
    caller: &mut App,
    callee: &mut App,
    step: &str,
    complete: impl Fn(&App, &App) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        drain(caller);
        drain(callee);
        if complete(caller, callee) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {step}; caller: {:?} / {:?} / {:?}, callee: {:?} / {:?} / {:?}",
            caller.dm_call,
            caller.voice_status,
            caller.status,
            callee.dm_call,
            callee.voice_status,
            callee.status,
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn start_and_receive_ring(caller: &mut App, callee: &mut App, dialog: &str, caller_id: &str) {
    assert!(
        caller.can_start_dm_call(),
        "the local conversation can be called"
    );
    caller.start_dm_call();
    wait_for_apps(
        caller,
        callee,
        "outgoing and incoming call ring",
        |caller, callee| {
            matches!(caller.dm_call, State::Outgoing { .. })
                && caller.dm_call.dm_channel_id() == Some(dialog)
                && matches!(
                    &callee.dm_call,
                    State::Incoming { dm_channel_id, caller_id: id, caller_name }
                        if dm_channel_id == dialog && id == caller_id && !caller_name.is_empty()
                )
        },
    );
    assert!(caller.media_room.is_none());
    assert!(callee.media_room.is_none());
}

#[test]
#[ignore = "requires the isolated Backspace and LiveKit fixtures"]
fn isolated_server_native_dm_call_round_trip() {
    let server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    let origin = Url::parse(&server).expect("fixture origin is a valid URL");
    assert_eq!(origin.scheme(), "http");
    assert_eq!(origin.host_str(), Some("127.0.0.1"));
    assert_ne!(origin.port(), None);

    let mut caller = App::new(&egui::Context::default()).expect("caller app starts");
    caller.server = server.clone();
    caller.username = required_env("BACKSPACE_NATIVE_TEST_USERNAME");
    caller.password = required_env("BACKSPACE_NATIVE_TEST_PASSWORD");
    caller.login();

    let mut callee = App::new(&egui::Context::default()).expect("callee app starts");
    callee.server = server;
    callee.username = required_env("BACKSPACE_NATIVE_TEST_PEER_USERNAME");
    callee.password = required_env("BACKSPACE_NATIVE_TEST_PEER_PASSWORD");
    callee.login();
    wait_for_apps(
        &mut caller,
        &mut callee,
        "authenticated WebSockets",
        |caller, callee| caller.socket_ready && callee.socket_ready,
    );
    let caller_session = caller.session.clone().expect("caller authenticated");
    let callee_session = callee.session.clone().expect("callee authenticated");
    assert_ne!(caller_session.user.id, callee_session.user.id);

    // Exercise the unavailable-device path without opening a physical microphone.
    callee.audio_selection.send_modify(|selection| {
        selection.input = Some("backspace-fixture-unavailable-input".into());
    });
    caller.show_direct();
    caller.open_direct_chat(callee_session.user.id.clone());
    wait_for_apps(
        &mut caller,
        &mut callee,
        "open the local conversation",
        |caller, _| {
            caller.chat_kind == ChatKind::Direct
                && caller.selected_channel.is_some()
                && !caller.loading_messages
        },
    );
    let dialog = caller
        .selected_channel
        .clone()
        .expect("caller selected a direct chat");
    let grant = caller
        .runtime
        .block_on(caller.api.dm_voice_token(&caller_session, &dialog))
        .expect("local Backspace issues a DM LiveKit token");
    assert_eq!(grant.url.scheme(), "ws");
    assert_eq!(grant.url.host_str(), Some("127.0.0.1"));
    assert_ne!(grant.url.port(), None);
    assert!(caller.voice_muted && callee.voice_muted);

    start_and_receive_ring(&mut caller, &mut callee, &dialog, &caller_session.user.id);
    callee.decline_dm_call();
    wait_for_apps(
        &mut caller,
        &mut callee,
        "both apps clear a declined call",
        |caller, callee| {
            matches!(caller.dm_call, State::Idle) && matches!(callee.dm_call, State::Idle)
        },
    );

    start_and_receive_ring(&mut caller, &mut callee, &dialog, &caller_session.user.id);
    caller.leave_voice();
    wait_for_apps(
        &mut caller,
        &mut callee,
        "both apps clear a cancelled ring",
        |caller, callee| {
            matches!(caller.dm_call, State::Idle) && matches!(callee.dm_call, State::Idle)
        },
    );

    start_and_receive_ring(&mut caller, &mut callee, &dialog, &caller_session.user.id);
    callee.accept_dm_call();
    wait_for_apps(
        &mut caller,
        &mut callee,
        "both Apps join the same LiveKit room",
        |caller, callee| {
            matches!(caller.dm_call, State::Active { .. })
                && matches!(callee.dm_call, State::Active { .. })
                && caller
                    .media_room
                    .as_ref()
                    .is_some_and(|room| !room.remote_participants().is_empty())
                && callee
                    .media_room
                    .as_ref()
                    .is_some_and(|room| !room.remote_participants().is_empty())
        },
    );
    let caller_room = caller
        .media_room
        .clone()
        .expect("caller has a LiveKit room");
    let callee_room = callee
        .media_room
        .clone()
        .expect("callee has a LiveKit room");
    let expected_room = caller
        .direct
        .channels
        .iter()
        .find(|channel| channel.id == dialog)
        .and_then(|channel| channel.federated_id.clone())
        .unwrap_or_else(|| format!("dm-{dialog}"));
    assert_eq!(caller_room.name(), expected_room);
    assert_eq!(callee_room.name(), caller_room.name());
    assert!(
        caller_room
            .remote_participants()
            .contains_key(&callee_room.local_participant().identity())
    );
    assert!(
        callee_room
            .remote_participants()
            .contains_key(&caller_room.local_participant().identity())
    );
    assert!(caller.voice_muted && callee.voice_muted);
    assert!(
        caller_room
            .local_participant()
            .track_publications()
            .is_empty()
    );
    assert!(
        callee_room
            .local_participant()
            .track_publications()
            .is_empty()
    );
    assert!(callee.microphone_blocker().is_none());
    callee.toggle_voice_mute();
    wait_for_apps(
        &mut caller,
        &mut callee,
        "callee reports the unavailable microphone and stays in the call",
        |_, callee| callee.voice_status.is_some(),
    );
    assert_eq!(
        callee.voice_status.as_deref(),
        Some("Выбранное устройство ввода Windows недоступно.")
    );
    assert!(callee.voice_muted && callee.voice_active);
    assert!(
        callee_room
            .local_participant()
            .track_publications()
            .is_empty()
    );

    callee.leave_voice();
    wait_for_apps(
        &mut caller,
        &mut callee,
        "both Apps leave the DM call",
        |caller, callee| {
            matches!(caller.dm_call, State::Idle)
                && matches!(callee.dm_call, State::Idle)
                && caller.media_room.is_none()
                && callee.media_room.is_none()
                && caller_room.connection_state() == ConnectionState::Disconnected
                && callee_room.connection_state() == ConnectionState::Disconnected
        },
    );
    assert!(caller.socket_ready && callee.socket_ready);
    caller.logout();
    callee.logout();
}
