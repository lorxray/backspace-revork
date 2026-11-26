use std::{future::Future, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::time::{interval, sleep, timeout};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use url::Url;

use crate::api::{ChatMessage, Session};

pub(crate) enum Event {
    Ready,
    Reconnecting,
    AuthenticationFailed,
    Changed(ChatMessage),
    Deleted {
        channel_id: String,
        message_id: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Frame {
    Ready,
    Error,
    MessageCreated {
        message: ChatMessage,
    },
    MessageUpdated {
        message: ChatMessage,
    },
    MessageDeleted {
        #[serde(rename = "channelId")]
        channel_id: String,
        #[serde(rename = "messageId")]
        message_id: String,
    },
    #[serde(other)]
    Other,
}

fn socket_url(origin: &Url) -> Option<Url> {
    let scheme = match origin.scheme() {
        "http" => "ws",
        "https" => "wss",
        _ => return None,
    };
    let mut url = origin.join("/ws").ok()?;
    url.set_scheme(scheme).ok()?;
    Some(url)
}

enum Outcome {
    Retry { was_ready: bool },
    Done,
}

async fn watch<F, Response>(url: &Url, token: &str, notify: &mut F) -> Outcome
where
    F: FnMut(Event) -> Response + Send,
    Response: Future<Output = bool> + Send,
{
    let retry = |was_ready| Outcome::Retry { was_ready };
    let Ok(Ok((mut socket, _))) =
        timeout(Duration::from_secs(12), connect_async(url.as_str())).await
    else {
        return retry(false);
    };
    let auth = json!({ "type": "auth", "token": token, "client": "desktop" });
    if socket
        .send(Message::Text(auth.to_string().into()))
        .await
        .is_err()
    {
        return retry(false);
    }

    let mut ready = false;
    let mut heartbeat = interval(Duration::from_secs(20));
    heartbeat.tick().await;
    let ready_deadline = sleep(Duration::from_secs(12));
    tokio::pin!(ready_deadline);
    loop {
        let item = tokio::select! {
            item = socket.next() => item,
            _ = &mut ready_deadline, if !ready => return retry(false),
            _ = heartbeat.tick(), if ready => {
                if socket.send(Message::Text(r#"{"type":"ping"}"#.into())).await.is_err() {
                    return retry(true);
                }
                continue;
            }
        };
        let Some(Ok(item)) = item else {
            return retry(ready);
        };
        let event = match item {
            Message::Text(text) => match serde_json::from_str::<Frame>(&text) {
                Ok(Frame::Ready) if !ready => {
                    ready = true;
                    Event::Ready
                }
                Ok(Frame::Error) if !ready => {
                    notify(Event::AuthenticationFailed).await;
                    return Outcome::Done;
                }
                Ok(Frame::MessageCreated { message } | Frame::MessageUpdated { message })
                    if ready =>
                {
                    Event::Changed(message)
                }
                Ok(Frame::MessageDeleted {
                    channel_id,
                    message_id,
                }) if ready => Event::Deleted {
                    channel_id,
                    message_id,
                },
                _ => continue,
            },
            Message::Ping(_) => {
                if socket.flush().await.is_err() {
                    return retry(ready);
                }
                continue;
            }
            Message::Close(_) => return retry(ready),
            _ => continue,
        };
        if !notify(event).await {
            return Outcome::Done;
        }
    }
}

pub(crate) async fn run<F, Response>(session: Session, mut notify: F)
where
    F: FnMut(Event) -> Response + Send,
    Response: Future<Output = bool> + Send,
{
    let Some(url) = socket_url(&session.origin) else {
        return;
    };
    let mut delay = Duration::from_secs(1);
    loop {
        match watch(&url, &session.token, &mut notify).await {
            Outcome::Done => break,
            Outcome::Retry { was_ready } => {
                if !notify(Event::Reconnecting).await {
                    break;
                }
                if was_ready {
                    delay = Duration::from_secs(1);
                }
                sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(30));
            }
        }
    }
}
