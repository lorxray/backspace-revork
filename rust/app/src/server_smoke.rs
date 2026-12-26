use std::{
    collections::HashSet,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use url::{Host, Url};

use super::{App, ChatKind, Envelope, Update, direct::DirectEvent, egui, socket};

pub(crate) fn required_env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name} for the isolated server test"))
}

pub(crate) fn fixture_user(peer: bool) -> App {
    let mut app = App::new(&egui::Context::default()).unwrap();
    app.server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    assert!(app.server.starts_with("http://127.0.0.1:"));
    let prefix = if peer {
        "BACKSPACE_NATIVE_TEST_PEER"
    } else {
        "BACKSPACE_NATIVE_TEST"
    };
    app.username = required_env(&format!("{prefix}_USERNAME"));
    app.password = required_env(&format!("{prefix}_PASSWORD"));
    app.login();
    wait_for(&mut app, &mut HashSet::new(), "fixture user", |app, _| {
        app.socket_ready && !app.loading_channels
    });
    app
}

pub(crate) fn wait_for(
    app: &mut App,
    socket_messages: &mut HashSet<String>,
    step: &str,
    complete: impl Fn(&App, &HashSet<String>) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        while let Ok(Envelope { session, update }) = app.rx.try_recv() {
            if session != app.session_id {
                continue;
            }
            if let Update::Socket { revision, event } = &update
                && *revision == app.socket_revision
            {
                match event {
                    socket::Event::Changed(message) | socket::Event::Received(message) => {
                        socket_messages.insert(message.id.clone());
                    }
                    socket::Event::Direct(DirectEvent::MessageCreated { message }) => {
                        socket_messages.insert(message.id.clone());
                    }
                    _ => {}
                }
            }
            app.apply(update);
        }
        if complete(app, socket_messages) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {step}, status: {:?}",
            app.status
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "requires a separately started local Backspace fixture"]
fn isolated_server_native_chat_round_trip() {
    let server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    let origin = Url::parse(&server).expect("fixture origin is a valid URL");
    let loopback = match origin.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    assert!(
        loopback && matches!(origin.scheme(), "http" | "https"),
        "fixture uses an explicit HTTP(S) loopback address"
    );
    let space = required_env("BACKSPACE_NATIVE_TEST_SPACE");
    let channel = required_env("BACKSPACE_NATIVE_TEST_CHANNEL");
    let mut app = App::new(&egui::Context::default()).expect("native app starts");
    app.server = server;
    app.username = required_env("BACKSPACE_NATIVE_TEST_USERNAME");
    app.password = required_env("BACKSPACE_NATIVE_TEST_PASSWORD");
    let mut socket_messages = HashSet::new();

    app.login();
    assert!(app.password.is_empty());
    wait_for(&mut app, &mut socket_messages, "REST login", |app, _| {
        !app.logging_in
    });
    assert!(app.session.is_some(), "REST login failed: {:?}", app.status);
    wait_for(
        &mut app,
        &mut socket_messages,
        "authenticated WebSocket and fixture space",
        |app, _| app.socket_ready && app.spaces.iter().any(|item| item.id == space),
    );
    if app.selected_space.as_deref() != Some(space.as_str()) {
        app.select_space(space);
    }
    wait_for(&mut app, &mut socket_messages, "channel list", |app, _| {
        !app.loading_channels && app.channels.iter().any(|item| item.id == channel)
    });
    wait_for(
        &mut app,
        &mut socket_messages,
        "space roster and categories",
        |app, _| !app.loading_space_details,
    );
    let details = app.space_details.as_ref().expect("space details decoded");
    assert_eq!(Some(details.id.as_str()), app.selected_space.as_deref());
    assert!(
        details
            .members
            .iter()
            .any(|member| member.user_id == details.owner_id)
    );
    assert!(
        app.channels
            .iter()
            .filter_map(|channel| channel.category_id.as_ref())
            .all(|id| details.categories.iter().any(|category| category.id == *id))
    );
    assert!(!details.categories.is_empty());
    if app.selected_channel.as_deref() != Some(channel.as_str()) {
        app.select_channel(channel.clone());
    }
    wait_for(
        &mut app,
        &mut socket_messages,
        "initial history",
        |app, _| !app.loading_messages,
    );
    assert_eq!(app.status, None);
    assert_eq!(app.selected_channel.as_deref(), Some(channel.as_str()));

    let session = app.session.clone().expect("active fixture session");
    let initial = app
        .runtime
        .block_on(app.api.messages(&session, &channel, None))
        .expect("fetch fixture history through REST");
    assert_eq!(
        app.messages
            .iter()
            .map(|message| &message.id)
            .collect::<Vec<_>>(),
        initial
            .iter()
            .map(|message| &message.id)
            .collect::<Vec<_>>(),
    );
    assert_eq!(initial.len(), 50, "fixture fills the first history page");
    assert!(app.has_older);
    let cursor = initial.first().expect("full page has an oldest message");
    let older = app
        .runtime
        .block_on(app.api.messages(&session, &channel, Some(&cursor.id)))
        .expect("fetch the previous fixture history page");
    assert_eq!(older.len(), 4);
    app.load_older();
    wait_for(&mut app, &mut socket_messages, "older history", |app, _| {
        !app.loading_messages
    });
    assert_eq!(app.status, None);
    let expected: HashSet<_> = initial
        .iter()
        .chain(&older)
        .map(|message| &message.id)
        .collect();
    assert_eq!(
        app.messages
            .iter()
            .map(|message| &message.id)
            .collect::<HashSet<_>>(),
        expected,
    );
    assert!(!app.has_older);

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock is after epoch")
        .as_nanos();
    let sent = format!("Нативный клиент {nonce}");
    app.draft = sent.clone();
    app.send_message();
    assert!(app.sending);
    assert_eq!(app.draft, sent);
    wait_for(
        &mut app,
        &mut socket_messages,
        "send response and WebSocket echo",
        |app, socket_messages| {
            !app.sending
                && app
                    .messages
                    .iter()
                    .any(|message| message.content == sent && socket_messages.contains(&message.id))
        },
    );
    assert_eq!(app.status, None);
    assert!(app.draft.is_empty());
    assert_eq!(
        app.messages
            .iter()
            .filter(|message| message.content == sent)
            .count(),
        1
    );

    let second = format!("Второе сообщение {nonce}");
    let edited_draft = "Черновик после отправки";
    app.draft = second.clone();
    app.send_message();
    app.draft = edited_draft.to_owned();
    wait_for(&mut app, &mut socket_messages, "second send", |app, _| {
        !app.sending && app.messages.iter().any(|message| message.content == second)
    });
    assert_eq!(app.draft, edited_draft);

    let external = format!("Внешнее сообщение {nonce}");
    let published = app
        .runtime
        .block_on(app.api.send(
            &session,
            &channel,
            crate::message_actions::Outgoing::plain(&external),
        ))
        .expect("publish a message outside the application event loop");
    wait_for(
        &mut app,
        &mut socket_messages,
        "external message delivered over WebSocket",
        |app, socket_messages| {
            socket_messages.contains(&published.id)
                && app
                    .messages
                    .iter()
                    .any(|message| message.id == published.id && message.content == external)
        },
    );
    let ids: HashSet<_> = app.messages.iter().map(|message| &message.id).collect();
    assert_eq!(ids.len(), app.messages.len());
    assert_eq!(app.draft, edited_draft);
    assert!(app.socket_ready);
    app.reconnect();
    wait_for(
        &mut app,
        &mut socket_messages,
        "reconnect with the current draft",
        |app, _| {
            app.socket_ready
                && !app.loading_messages
                && app
                    .messages
                    .iter()
                    .any(|message| message.id == published.id)
        },
    );
    assert_eq!(app.draft, edited_draft);

    let gif = "https://static.klipy.com/native-fixture.gif";
    app.open_gif_picker(crate::gifs::Destination::Chat {
        kind: ChatKind::Channel,
        channel: channel.clone(),
    });
    app.use_gif(Some(gif));
    wait_for(
        &mut app,
        &mut socket_messages,
        "send GIF without changing the draft",
        |app, _| !app.sending && app.messages.iter().any(|message| message.content == gif),
    );
    assert_eq!(app.draft, edited_draft);

    let profile = tempfile::tempdir().expect("isolated native profile");
    app.profile = crate::profile::Profile::fixture(profile.path());
    app.profile
        .save_session(&session)
        .expect("save the authenticated session with DPAPI");
    app.clear_active_session();
    let mut restored = App::new(&egui::Context::default()).expect("native app restarts");
    restored.profile = crate::profile::Profile::fixture(profile.path());
    restored.restore_saved_session();
    wait_for(
        &mut restored,
        &mut HashSet::new(),
        "restore saved session after restart",
        |app, _| app.socket_ready,
    );
    assert_eq!(restored.session.as_ref().unwrap().user.id, session.user.id);
    restored.logout();
    assert!(restored.profile.session().unwrap().is_none());

    app.logout();
    assert!(app.session.is_none());
    assert!(app.messages.is_empty());
    assert!(app.draft.is_empty());
}

#[test]
#[ignore = "requires the isolated Backspace fixture with local accounts"]
fn isolated_server_native_dm_navigation() {
    let server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    let origin = Url::parse(&server).expect("fixture origin is a valid URL");
    assert_eq!(origin.host_str(), Some("127.0.0.1"));
    assert_eq!(origin.scheme(), "http");

    let channel = required_env("BACKSPACE_NATIVE_TEST_CHANNEL");
    let peer_username = required_env("BACKSPACE_NATIVE_TEST_PEER_USERNAME");
    let mut first = App::new(&egui::Context::default()).expect("native app starts");
    first.server = server.clone();
    first.username = required_env("BACKSPACE_NATIVE_TEST_USERNAME");
    first.password = required_env("BACKSPACE_NATIVE_TEST_PASSWORD");
    let mut first_events = HashSet::new();
    first.login();
    wait_for(
        &mut first,
        &mut first_events,
        "join the text workflow",
        |app, _| {
            app.socket_ready
                && app.selected_channel.as_deref() == Some(channel.as_str())
                && !app.loading_messages
        },
    );
    first.draft = "Черновик в канале".into();

    let mut peer = App::new(&egui::Context::default()).expect("peer app starts");
    peer.server = server;
    peer.username = peer_username.clone();
    peer.password = required_env("BACKSPACE_NATIVE_TEST_PEER_PASSWORD");
    let mut peer_events = HashSet::new();
    peer.login();
    wait_for(&mut peer, &mut peer_events, "peer connects", |app, _| {
        app.socket_ready
    });
    verify_voice_channel_gif(&mut first, &mut peer);
    peer.show_direct();

    first.show_direct();
    assert!(first.draft.is_empty());
    verify_friends_home(&mut first, &mut peer);
    first.direct.query = peer_username;
    first.search_direct();
    wait_for(
        &mut first,
        &mut first_events,
        "find the local peer",
        |app, _| !app.direct.searching && app.direct.results.len() == 1,
    );
    let peer_id = first.direct.results[0].id.clone();
    first.open_direct_chat(peer_id);
    wait_for(
        &mut first,
        &mut first_events,
        "open the direct chat",
        |app, _| {
            app.chat_kind == ChatKind::Direct
                && app.selected_channel.is_some()
                && !app.loading_messages
        },
    );
    let dialog = first
        .selected_channel
        .clone()
        .expect("the direct chat is selected");
    let text = "Нативное личное сообщение";
    first.draft = text.into();
    first.send_message();
    wait_for(
        &mut first,
        &mut first_events,
        "send a DM from the composer",
        |app, ids| {
            !app.sending
                && app
                    .messages
                    .iter()
                    .any(|message| message.content == text && ids.contains(&message.id))
        },
    );
    assert!(first.draft.is_empty());
    let sent = first
        .messages
        .iter()
        .find(|message| message.content == text)
        .unwrap()
        .id
        .clone();
    wait_for(
        &mut peer,
        &mut peer_events,
        "receive the DM and open its conversation",
        |app, ids| {
            ids.contains(&sent)
                && app.direct.channels.iter().any(|item| item.id == dialog)
                && app.unread_count(&dialog) > 0
        },
    );
    peer.select_direct(dialog.clone());
    wait_for(
        &mut peer,
        &mut peer_events,
        "read the DM from history",
        |app, _| !app.loading_messages && app.messages.iter().any(|message| message.id == sent),
    );
    assert!(peer.unread_count(&dialog) > 0);
    peer.acknowledge_visible_chat();
    wait_for(
        &mut peer,
        &mut peer_events,
        "acknowledge the visible DM on the server",
        |app, _| app.unread_count(&dialog) == 0,
    );

    let response = "Нативный ответ";
    peer.draft = response.into();
    peer.send_message();
    wait_for(
        &mut first,
        &mut first_events,
        "read the live DM reply",
        |app, ids| {
            app.messages
                .iter()
                .any(|message| message.content == response && ids.contains(&message.id))
        },
    );
    first.draft = "Черновик в диалоге".into();
    first.select_channel(channel.clone());
    assert_eq!(first.draft, "Черновик в канале");
    first.select_direct(dialog);
    assert_eq!(first.draft, "Черновик в диалоге");
    first.reconnect();
    wait_for(
        &mut first,
        &mut first_events,
        "preserve the DM through reconnect",
        |app, _| {
            app.socket_ready
                && !app.loading_messages
                && app.chat_kind == ChatKind::Direct
                && app
                    .messages
                    .iter()
                    .any(|message| message.content == response)
        },
    );
    assert_eq!(first.draft, "Черновик в диалоге");
    first.logout();
    assert!(first.direct.channels.is_empty());
}

fn verify_friends_home(first: &mut App, peer: &mut App) {
    use crate::social::Change;
    let account = peer.session.as_ref().unwrap().user.clone();
    let user = first.session.as_ref().unwrap().user.id.clone();
    let mut events = HashSet::new();
    first.change_social(Change::Send(account.username));
    wait_for(
        first,
        &mut events,
        "send a local friend request",
        |app, _| {
            assert!(
                app.direct.social.error.is_none(),
                "{:?}",
                app.direct.social.error
            );
            app.direct.social.notice.is_some()
        },
    );
    wait_for(
        peer,
        &mut events,
        "receive the friend request over the existing socket",
        |app, _| {
            app.direct
                .social
                .list
                .requests
                .iter()
                .any(|request| request.from_id == user)
        },
    );
    let request = peer
        .direct
        .social
        .list
        .requests
        .iter()
        .find(|request| request.from_id == user)
        .unwrap();
    peer.change_social(Change::Respond {
        id: request.id.clone(),
        accept: true,
    });
    wait_for(
        peer,
        &mut events,
        "add the accepted account to Friends",
        |app, _| {
            app.direct
                .social
                .list
                .friends
                .iter()
                .any(|friend| friend.id == user)
        },
    );
    wait_for(
        first,
        &mut events,
        "refresh Friends after the peer accepts",
        |app, _| {
            app.direct
                .social
                .list
                .friends
                .iter()
                .any(|friend| friend.id == account.id)
        },
    );
}

fn verify_voice_channel_gif(owner: &mut App, peer: &mut App) {
    let channel = required_env("BACKSPACE_NATIVE_TEST_VOICE_CHANNEL");
    let mut events = HashSet::new();
    wait_for(
        owner,
        &mut events,
        "permission to manage the voice channel",
        |app, _| app.can_manage_vibe(&channel),
    );
    wait_for(
        peer,
        &mut events,
        "the peer sees the voice channel",
        |app, _| app.space_details.is_some() && app.channels.iter().any(|item| item.id == channel),
    );
    assert!(!peer.can_manage_vibe(&channel));
    let original_topic = owner
        .channels
        .iter()
        .find(|item| item.id == channel)
        .and_then(|item| item.topic.clone());
    let space = owner.selected_space.clone().unwrap();
    let gif = "https://static.klipy.com/native-vibe.gif";
    for link in [Some(gif), None] {
        owner.open_gif_picker(crate::gifs::Destination::Voice {
            space: space.clone(),
            channel: channel.clone(),
        });
        owner.use_gif(link);
        wait_for(
            owner,
            &mut events,
            "save the voice channel GIF",
            |app, _| {
                assert!(app.gif_picker.error.is_none(), "{:?}", app.gif_picker.error);
                app.gif_picker.target.is_none()
            },
        );
        wait_for(
            peer,
            &mut events,
            "receive voice channel GIF updates via WebSocket",
            |app, _| {
                app.channels
                    .iter()
                    .find(|item| item.id == channel)
                    .is_some_and(|item| {
                        let current = item.topic.as_deref().and_then(crate::gifs::vibe_url);
                        match link {
                            Some(url) => current.is_some_and(|value| value.as_str() == url),
                            None => current.is_none() && item.topic == original_topic,
                        }
                    })
            },
        );
    }
    assert_eq!(
        owner
            .preferences
            .recent_voice_gifs
            .first()
            .map(String::as_str),
        Some(gif)
    );

    let previous_channel = owner.selected_channel.clone().unwrap();
    let previous_draft = owner.draft.clone();
    owner.select_channel(channel.clone());
    wait_for(
        owner,
        &mut events,
        "open the voice channel's text chat",
        |app, _| {
            assert!(app.status.is_none(), "{:?}", app.status);
            app.selected_channel.as_deref() == Some(&channel) && !app.loading_messages
        },
    );
    owner.select_channel(previous_channel);
    assert_eq!(owner.draft, previous_draft);
}
