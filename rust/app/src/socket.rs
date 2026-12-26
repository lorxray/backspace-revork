use std::{collections::HashMap, future::Future, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::{
    net::TcpStream,
    sync::{mpsc, watch},
    time::{interval, sleep, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Error, Message},
};
use url::Url;

use crate::api::{Channel, ChatMessage, Session, User};
use crate::direct::DirectEvent;
use crate::dm_call;
use crate::ui_roster::{Member, Presence};
use crate::voice_roster::{self, Snapshot};

pub(crate) enum Event {
    Layout(crate::space_layout::Layout),
    NotificationSetting(crate::notifications::Setting),
    Ready {
        layout: crate::space_layout::Layout,
        commands: mpsc::Sender<dm_call::Command>,
        reads: mpsc::Sender<ChatCommand>,
        unread: HashMap<String, u32>,
        voice: Snapshot,
        activities: crate::ui_roster::Activities,
        spaces: Vec<voice_roster::SpaceChannels>,
    },
    Reconnecting,
    Unread(HashMap<String, u32>),
    Typing {
        channel: String,
        user: String,
        name: Option<String>,
    },
    AuthenticationFailed,
    Changed(ChatMessage),
    Received(ChatMessage),
    Deleted {
        channel_id: String,
        message_id: String,
    },
    Reaction(crate::message_actions::ReactionChange),
    EmbedsResolved {
        direct: bool,
        channel_id: String,
        message_id: String,
        embeds: Vec<crate::chat_embeds::Embed>,
    },
    Direct(DirectEvent),
    SocialChanged,
    DirectCall(dm_call::Event),
    Presence {
        user_id: String,
        status: Presence,
        activities: Option<Vec<crate::ui_roster::Activity>>,
    },
    UserUpdated(User),
    SpaceUpdated(crate::api::Space),
    JoinAccepted(crate::api::Space),
    JoinDeclined(String),
    Banned(String),
    ChannelUpdated {
        space: String,
        channel: Channel,
    },
    ChannelDeleted {
        space: String,
        channel: String,
    },
    SpaceAccessChanged {
        space: String,
    },
    MemberChanged {
        space: String,
        member: Member,
    },
    MemberLeft {
        space: String,
        user: String,
    },
    VoiceOccupant {
        channel: String,
        user: String,
        action: voice_roster::Action,
        elapsed: Option<u64>,
    },
    VoiceStatus {
        user: String,
        status: voice_roster::Status,
    },
    SpaceVoice {
        space: String,
        voice: Snapshot,
    },
    VoiceDisconnected {
        channel: String,
        reason: String,
    },
    VoiceRestriction {
        space: String,
        restriction: Restriction,
        active: bool,
    },
}

pub(crate) enum ChatCommand {
    Ack {
        channel: String,
        message: String,
    },
    Reaction {
        message_id: String,
        emoji: String,
        remove: bool,
    },
    Typing {
        channel: String,
        direct: bool,
    },
}

impl ChatCommand {
    fn frame(self) -> serde_json::Value {
        match self {
            Self::Typing {
                channel,
                direct: true,
            } => {
                json!({"type": "dm_typing_start", "dmChannelId": crate::federation::wire_id(&channel)})
            }
            Self::Typing {
                channel,
                direct: false,
            } => json!({"type": "typing_start", "channelId": crate::federation::wire_id(&channel)}),
            Self::Ack { channel, message } => {
                json!({"type": "channel_ack", "channelId": crate::federation::wire_id(&channel), "messageId": message})
            }
            Self::Reaction {
                message_id,
                emoji,
                remove,
            } => {
                let kind = if remove {
                    "reaction_remove"
                } else {
                    "reaction_add"
                };
                json!({"type": kind, "messageId": message_id, "emoji": emoji})
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Restriction {
    Mute,
    Deafen,
    SpeakPermission,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VoicePresence {
    pub(crate) channel: String,
    pub(crate) direct: bool,
    pub(crate) muted: bool,
    pub(crate) deafened: bool,
    pub(crate) sharing: bool,
    pub(crate) camera: bool,
}

#[derive(Clone, Default)]
pub(crate) struct Control {
    pub(crate) voice: Option<VoicePresence>,
    pub(crate) close: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Frame {
    SpaceLayoutUpdated {
        #[serde(flatten)]
        layout: crate::space_layout::Layout,
    },
    NotificationSettingsUpdated {
        setting: crate::notifications::Setting,
    },
    Ready {
        #[serde(flatten)]
        layout: crate::space_layout::Layout,
        #[serde(flatten)]
        voice: Snapshot,
        #[serde(rename = "userActivities", default)]
        activities: crate::ui_roster::Activities,
        #[serde(default)]
        spaces: Vec<voice_roster::SpaceChannels>,
        #[serde(rename = "unreadCounts", default)]
        unread: HashMap<String, u32>,
    },
    ChannelUnreadCount {
        counts: HashMap<String, u32>,
    },
    #[serde(alias = "dm_typing", alias = "dm_typing_stop")]
    Typing {
        #[serde(rename = "channelId", alias = "dmChannelId")]
        channel: String,
        #[serde(rename = "userId")]
        user: String,
        #[serde(rename = "username")]
        name: Option<String>,
    },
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
    #[serde(rename_all = "camelCase")]
    EmbedsResolved {
        channel_id: String,
        message_id: String,
        embeds: Vec<crate::chat_embeds::Embed>,
    },
    #[serde(rename_all = "camelCase")]
    DmEmbedsResolved {
        dm_channel_id: String,
        message_id: String,
        embeds: Vec<crate::chat_embeds::Embed>,
    },
    #[serde(rename_all = "camelCase")]
    ReactionAdded {
        message_id: String,
        reaction: crate::message_actions::Reaction,
    },
    #[serde(rename_all = "camelCase")]
    ReactionRemoved {
        message_id: String,
        user_id: String,
        emoji: String,
    },
    #[serde(rename_all = "camelCase")]
    PresenceUpdate {
        user_id: String,
        status: Presence,
        activities: Option<Vec<crate::ui_roster::Activity>>,
    },
    UserUpdated {
        user: User,
    },
    #[serde(
        rename = "friend_request_received",
        alias = "friend_request_sent",
        alias = "friend_request_accepted",
        alias = "friend_request_declined",
        alias = "friend_request_cancelled",
        alias = "friend_removed"
    )]
    SocialChanged,
    SpaceUpdated {
        space: crate::api::Space,
    },
    JoinRequestAccepted {
        space: crate::api::Space,
    },
    JoinRequestDeclined {
        request: crate::explore::Request,
    },
    #[serde(rename_all = "camelCase")]
    MemberBanned {
        space_id: String,
    },
    #[serde(alias = "channel_created", rename_all = "camelCase")]
    ChannelUpdated {
        space_id: String,
        channel: Channel,
    },
    #[serde(rename_all = "camelCase")]
    ChannelDeleted {
        space_id: String,
        channel_id: String,
    },
    #[serde(
        alias = "category_created",
        alias = "category_updated",
        alias = "category_deleted",
        alias = "channel_layout_updated",
        rename_all = "camelCase"
    )]
    SpaceAccessChanged {
        space_id: String,
    },
    #[serde(
        rename = "member_joined",
        alias = "member_updated",
        rename_all = "camelCase"
    )]
    MemberChanged {
        space_id: String,
        member: Member,
    },
    #[serde(rename_all = "camelCase")]
    MemberLeft {
        space_id: String,
        user_id: String,
    },
    #[serde(rename_all = "camelCase")]
    VoiceStateUpdate {
        channel_id: String,
        user_id: String,
        action: voice_roster::Action,
        channel_elapsed_seconds: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    VoiceStatusUpdate {
        user_id: String,
        #[serde(flatten)]
        status: voice_roster::Status,
    },
    #[serde(rename_all = "camelCase")]
    SpaceVoiceState {
        space_id: String,
        #[serde(flatten)]
        voice: Snapshot,
    },
    #[serde(rename_all = "camelCase")]
    VoiceDisconnected {
        channel_id: String,
        user_id: String,
        reason: String,
    },
    #[serde(rename_all = "camelCase")]
    VoiceSpaceMuted {
        space_id: String,
        user_id: String,
        muted: bool,
    },
    #[serde(rename_all = "camelCase")]
    VoiceSpaceDeafened {
        space_id: String,
        user_id: String,
        deafened: bool,
    },
    #[serde(rename_all = "camelCase")]
    VoicePermissionMuted {
        space_id: String,
        user_id: String,
        muted: bool,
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

type Connection = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn send_frame(socket: &mut Connection, frame: serde_json::Value) -> Result<(), Error> {
    socket.send(Message::Text(frame.to_string().into())).await
}

async fn update_presence(
    socket: &mut Connection,
    previous: &mut Option<VoicePresence>,
    next: Option<VoicePresence>,
) -> Result<(), Error> {
    if *previous == next {
        return Ok(());
    }
    let channel_changed = previous
        .as_ref()
        .map(|state| (&state.channel, state.direct))
        != next.as_ref().map(|state| (&state.channel, state.direct));
    if channel_changed && previous.as_ref().is_some_and(|state| !state.direct) {
        send_frame(socket, json!({ "type": "voice_leave" })).await?;
    }
    if let Some(next) = &next {
        if channel_changed && !next.direct {
            send_frame(
                socket,
                json!({ "type": "voice_join", "channelId": crate::federation::wire_id(&next.channel) }),
            )
            .await?;
        }
        send_frame(
            socket,
            json!({
                "type": "voice_status",
                "isMuted": next.muted,
                "isDeafened": next.deafened,
                "isCameraOn": next.camera,
                "isScreenSharing": next.sharing,
            }),
        )
        .await?;
    }
    *previous = next;
    Ok(())
}

async fn watch<F, Response>(
    url: &Url,
    session: &Session,
    control: &mut watch::Receiver<Control>,
    notify: &mut F,
) -> Outcome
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
    let auth = json!({ "type": "auth", "token": session.token, "client": "desktop" });
    if socket
        .send(Message::Text(auth.to_string().into()))
        .await
        .is_err()
    {
        return retry(false);
    }

    let mut ready = false;
    let mut presence = None;
    let (commands, mut pending_commands) = mpsc::channel::<dm_call::Command>(16);
    let (reads, mut pending_reads) = mpsc::channel::<ChatCommand>(32);
    let mut heartbeat = interval(Duration::from_secs(20));
    heartbeat.tick().await;
    let ready_deadline = sleep(Duration::from_secs(12));
    tokio::pin!(ready_deadline);
    loop {
        let item = tokio::select! {
            item = socket.next() => item,
            Some(command) = pending_reads.recv(), if ready => {
                if send_frame(&mut socket, command.frame()).await.is_err() {
                    return retry(true);
                }
                continue;
            }
            Some(command) = pending_commands.recv(), if ready => {
                // Flush a pending channel leave before a DM command binds this socket
                // to a different room. Commands remain scoped to this connection.
                let state = control.borrow_and_update().clone();
                if state.close {
                    let _ = update_presence(&mut socket, &mut presence, None).await;
                    let _ = socket.close(None).await;
                    return Outcome::Done;
                }
                if update_presence(&mut socket, &mut presence, state.voice).await.is_err() {
                    return retry(true);
                }
                if let Ok(json) = serde_json::to_value(command)
                    && send_frame(&mut socket, json).await.is_err()
                {
                    return retry(true);
                }
                continue;
            }
            changed = control.changed() => {
                if changed.is_err() {
                    let _ = update_presence(&mut socket, &mut presence, None).await;
                    let _ = socket.close(None).await;
                    return Outcome::Done;
                }
                let state = control.borrow_and_update().clone();
                if state.close {
                    if ready {
                        let _ = update_presence(&mut socket, &mut presence, None).await;
                    }
                    let _ = socket.close(None).await;
                    return Outcome::Done;
                }
                if ready && update_presence(&mut socket, &mut presence, state.voice).await.is_err() {
                    return retry(true);
                }
                continue;
            }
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
                Ok(Frame::SpaceLayoutUpdated { layout }) if ready => Event::Layout(layout),
                Ok(Frame::Ready {
                    layout,
                    voice,
                    spaces,
                    activities,
                    unread,
                }) if !ready => {
                    ready = true;
                    let state = control.borrow_and_update().clone();
                    if state.close {
                        let _ = socket.close(None).await;
                        return Outcome::Done;
                    }
                    if update_presence(&mut socket, &mut presence, state.voice)
                        .await
                        .is_err()
                    {
                        return retry(true);
                    }
                    Event::Ready {
                        layout,
                        commands: commands.clone(),
                        reads: reads.clone(),
                        unread,
                        voice,
                        activities,
                        spaces,
                    }
                }
                Ok(Frame::Error) if !ready => {
                    notify(Event::AuthenticationFailed).await;
                    return Outcome::Done;
                }
                Ok(Frame::MessageCreated { message }) if ready => Event::Received(message),
                Ok(Frame::NotificationSettingsUpdated { setting }) if ready => {
                    Event::NotificationSetting(setting)
                }
                Ok(Frame::ChannelUnreadCount { counts }) if ready => Event::Unread(counts),
                Ok(Frame::Typing {
                    channel,
                    user,
                    name,
                }) if ready => Event::Typing {
                    channel,
                    user,
                    name,
                },
                Ok(Frame::MessageUpdated { message }) if ready => Event::Changed(message),
                Ok(Frame::EmbedsResolved {
                    channel_id,
                    message_id,
                    embeds,
                }) if ready => Event::EmbedsResolved {
                    direct: false,
                    channel_id,
                    message_id,
                    embeds,
                },
                Ok(Frame::DmEmbedsResolved {
                    dm_channel_id,
                    message_id,
                    embeds,
                }) if ready => Event::EmbedsResolved {
                    direct: true,
                    channel_id: dm_channel_id,
                    message_id,
                    embeds,
                },
                Ok(Frame::MessageDeleted {
                    channel_id,
                    message_id,
                }) if ready => Event::Deleted {
                    channel_id,
                    message_id,
                },
                Ok(Frame::ReactionAdded {
                    message_id,
                    reaction,
                }) if ready => Event::Reaction(crate::message_actions::ReactionChange {
                    message_id,
                    reaction,
                    remove: false,
                }),
                Ok(Frame::ReactionRemoved {
                    message_id,
                    user_id,
                    emoji,
                }) if ready => Event::Reaction(crate::message_actions::ReactionChange {
                    message_id,
                    reaction: crate::message_actions::Reaction { user_id, emoji },
                    remove: true,
                }),
                Ok(Frame::PresenceUpdate {
                    user_id,
                    status,
                    activities,
                }) if ready => Event::Presence {
                    user_id,
                    status,
                    activities,
                },
                Ok(Frame::UserUpdated { user }) if ready => Event::UserUpdated(user),
                Ok(Frame::SocialChanged) if ready => Event::SocialChanged,
                Ok(Frame::SpaceUpdated { space }) if ready => Event::SpaceUpdated(space),
                Ok(Frame::JoinRequestAccepted { space }) if ready => Event::JoinAccepted(space),
                Ok(Frame::JoinRequestDeclined { request }) if ready => {
                    Event::JoinDeclined(request.space_id)
                }
                Ok(Frame::MemberBanned { space_id }) if ready => Event::Banned(space_id),
                Ok(Frame::ChannelUpdated { space_id, channel }) if ready => Event::ChannelUpdated {
                    space: space_id,
                    channel,
                },
                Ok(Frame::ChannelDeleted {
                    space_id,
                    channel_id,
                }) if ready => Event::ChannelDeleted {
                    space: space_id,
                    channel: channel_id,
                },
                Ok(Frame::SpaceAccessChanged { space_id }) if ready => {
                    Event::SpaceAccessChanged { space: space_id }
                }
                Ok(Frame::MemberChanged { space_id, member }) if ready => Event::MemberChanged {
                    space: space_id,
                    member,
                },
                Ok(Frame::MemberLeft { space_id, user_id }) if ready => Event::MemberLeft {
                    space: space_id,
                    user: user_id,
                },
                Ok(Frame::VoiceStateUpdate {
                    channel_id,
                    user_id,
                    action,
                    channel_elapsed_seconds,
                }) if ready => Event::VoiceOccupant {
                    channel: channel_id,
                    user: user_id,
                    action,
                    elapsed: channel_elapsed_seconds,
                },
                Ok(Frame::VoiceStatusUpdate { user_id, status }) if ready => Event::VoiceStatus {
                    user: user_id,
                    status,
                },
                Ok(Frame::SpaceVoiceState { space_id, voice }) if ready => Event::SpaceVoice {
                    space: space_id,
                    voice,
                },
                Ok(Frame::VoiceDisconnected {
                    channel_id,
                    user_id,
                    reason,
                }) if ready && user_id == session.user.id => {
                    if presence
                        .as_ref()
                        .is_some_and(|active| active.channel == channel_id)
                    {
                        presence = None;
                    }
                    Event::VoiceDisconnected {
                        channel: channel_id,
                        reason,
                    }
                }
                Ok(Frame::VoiceSpaceMuted {
                    space_id,
                    user_id,
                    muted,
                }) if ready && user_id == session.user.id => Event::VoiceRestriction {
                    space: space_id,
                    restriction: Restriction::Mute,
                    active: muted,
                },
                Ok(Frame::VoiceSpaceDeafened {
                    space_id,
                    user_id,
                    deafened,
                }) if ready && user_id == session.user.id => Event::VoiceRestriction {
                    space: space_id,
                    restriction: Restriction::Deafen,
                    active: deafened,
                },
                Ok(Frame::VoicePermissionMuted {
                    space_id,
                    user_id,
                    muted,
                }) if ready && user_id == session.user.id => Event::VoiceRestriction {
                    space: space_id,
                    restriction: Restriction::SpeakPermission,
                    active: muted,
                },
                Ok(Frame::Other | Frame::Error) if ready => {
                    if let Some(event) = dm_call::Event::decode(&text) {
                        Event::DirectCall(event)
                    } else if let Ok(event) = serde_json::from_str::<DirectEvent>(&text) {
                        Event::Direct(event)
                    } else {
                        continue;
                    }
                }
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

pub(crate) async fn run<F, Response>(
    session: Session,
    mut control: watch::Receiver<Control>,
    mut notify: F,
) where
    F: FnMut(Event) -> Response + Send,
    Response: Future<Output = bool> + Send,
{
    let Some(url) = socket_url(&session.origin) else {
        return;
    };
    let mut delay = Duration::from_secs(1);
    loop {
        if control.borrow().close {
            break;
        }
        match watch(&url, &session, &mut control, &mut notify).await {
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
