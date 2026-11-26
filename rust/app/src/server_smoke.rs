use std::{
    collections::HashSet,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use url::{Host, Url};

use super::{App, Envelope, Update, egui, socket};

fn required_env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name} for the isolated server test"))
}

fn wait_for(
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
            if let Update::Socket {
                revision,
                event: socket::Event::Changed(message),
            } = &update
                && *revision == app.socket_revision
            {
                socket_messages.insert(message.id.clone());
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
        .block_on(app.api.send(&session, &channel, &external))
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
    app.logout();
    assert!(app.session.is_none());
    assert!(app.messages.is_empty());
    assert!(app.draft.is_empty());
}
