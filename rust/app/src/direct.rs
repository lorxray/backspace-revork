use reqwest::Method;
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::api::{Api, ApiError, ChatMessage, HISTORY_LIMIT, Session, User, read_json};
use crate::federation::{person_identity, scoped_id, scoped_parts};
use crate::{App, ChatKind, Update as AppUpdate};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DirectChannel {
    pub(crate) icon: Option<String>,
    pub(crate) id: String,
    pub(crate) name: Option<String>,
    pub(crate) owner_id: Option<String>,
    pub(crate) members: Vec<User>,
    pub(crate) created_at: i64,
    pub(crate) federated_id: Option<String>,
    /// Both a compact REST preview and the full WebSocket message decode here.
    pub(crate) last_message: Option<DirectMessage>,
}

impl DirectChannel {
    pub(crate) fn scoped(mut self, origin: Option<&Url>) -> Self {
        if let Some(origin) = origin {
            self.id = scoped_id(origin, &self.id);
            if let Some(message) = &mut self.last_message {
                message.dm_channel_id = scoped_id(origin, &message.dm_channel_id);
            }
        }
        self
    }

    pub(crate) fn recency(&self) -> i64 {
        self.last_message
            .as_ref()
            .map_or(self.created_at, |message| message.created_at)
    }

    pub(crate) fn title(&self, viewer: &str) -> String {
        if let Some(name) = self.name.as_deref().filter(|name| !name.trim().is_empty()) {
            return name.to_owned();
        }
        let members = self
            .members
            .iter()
            .filter(|member| member.id != viewer)
            .map(|member| member.display_name.as_deref().unwrap_or(&member.username))
            .collect::<Vec<_>>();
        if members.is_empty() {
            "Личный диалог".into()
        } else {
            members.join(", ")
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DirectMessage {
    pub(crate) id: String,
    pub(crate) dm_channel_id: String,
    pub(crate) user_id: String,
    pub(crate) user: Option<User>,
    pub(crate) created_at: i64,
    edited_at: Option<i64>,
    reply_to_id: Option<String>,
    reply_to: Option<crate::message_actions::ReplyPreview>,
    #[serde(default)]
    reactions: Vec<crate::message_actions::Reaction>,
    #[serde(default)]
    attachments: Vec<crate::api::Attachment>,
    #[serde(default)]
    embeds: Vec<crate::chat_embeds::Embed>,
    content: Option<String>,
    #[serde(default, rename = "type")]
    kind: crate::message_actions::MessageKind,
}

use crate::message_actions::MessageKind as DirectMessageKind;

impl DirectMessage {
    fn order_key(&self) -> (i64, usize, &str) {
        (self.created_at, self.id.len(), &self.id)
    }

    pub(crate) fn display_content(&self) -> &str {
        match self.kind {
            DirectMessageKind::User => self.content.as_deref().unwrap_or("Вложение"),
            DirectMessageKind::System => "Системное сообщение",
            DirectMessageKind::Other => "Сообщение неизвестного типа",
        }
    }
}

impl From<DirectMessage> for ChatMessage {
    fn from(message: DirectMessage) -> Self {
        let content = if matches!(message.kind, DirectMessageKind::User) {
            message.content.clone().unwrap_or_default()
        } else {
            message.display_content().to_owned()
        };
        Self {
            id: message.id,
            channel_id: message.dm_channel_id,
            content,
            user_id: message.user_id,
            user: message.user,
            created_at: message.created_at,
            kind: message.kind,
            edited_at: message.edited_at,
            reply_to_id: message.reply_to_id,
            reply_to: message.reply_to,
            reactions: message.reactions,
            attachments: message.attachments,
            embeds: message.embeds,
            mention_everyone: false,
            mention_role_ids: Vec::new(),
        }
    }
}

/// DM events arrive on the authenticated socket without a channel subscription.
/// An unopened conversation arrives as ChannelCreated before MessageCreated.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub(crate) enum DirectEvent {
    #[serde(rename = "dm_channel_created")]
    ChannelCreated { dm_channel: DirectChannel },
    #[serde(rename = "dm_channel_closed")]
    ChannelClosed { dm_channel_id: String },
    #[serde(
        rename = "dm_channel_updated",
        alias = "dm_member_added",
        alias = "dm_member_removed",
        alias = "dm_owner_updated"
    )]
    ChannelChanged { dm_channel_id: String },
    #[serde(rename = "dm_message_created")]
    MessageCreated { message: DirectMessage },
    #[serde(rename = "dm_message_updated")]
    MessageUpdated { message: DirectMessage },
    #[serde(rename = "dm_message_deleted")]
    MessageDeleted {
        dm_channel_id: String,
        message_id: String,
    },
}

impl DirectEvent {
    pub(crate) fn scoped(self, origin: Option<&Url>) -> Self {
        let Some(origin) = origin else {
            return self;
        };
        match self {
            Self::ChannelCreated { dm_channel } => Self::ChannelCreated {
                dm_channel: dm_channel.scoped(Some(origin)),
            },
            Self::ChannelClosed { dm_channel_id } => Self::ChannelClosed {
                dm_channel_id: scoped_id(origin, &dm_channel_id),
            },
            Self::ChannelChanged { dm_channel_id } => Self::ChannelChanged {
                dm_channel_id: scoped_id(origin, &dm_channel_id),
            },
            Self::MessageCreated { mut message } => {
                message.dm_channel_id = scoped_id(origin, &message.dm_channel_id);
                Self::MessageCreated { message }
            }
            Self::MessageUpdated { mut message } => {
                message.dm_channel_id = scoped_id(origin, &message.dm_channel_id);
                Self::MessageUpdated { message }
            }
            Self::MessageDeleted {
                dm_channel_id,
                message_id,
            } => Self::MessageDeleted {
                dm_channel_id: scoped_id(origin, &dm_channel_id),
                message_id,
            },
        }
    }
}

#[derive(Default)]
pub(crate) struct Directory {
    pub(crate) groups: crate::group_dm::State,
    pub(crate) search_open: bool,
    pub(crate) focus_search: bool,
    pub(crate) search_at: Option<std::time::Instant>,
    pub(crate) social: crate::social::Social,
    pub(crate) channels: Vec<DirectChannel>,
    pub(crate) query: String,
    pub(crate) results: Vec<User>,
    pub(crate) error: Option<String>,
    pub(crate) loading: bool,
    pub(crate) searching: bool,
    pub(crate) searched: bool,
    pub(crate) opening: bool,
    loaded: bool,
    refresh_again: bool,
    search_revision: u64,
}

impl Directory {
    pub(crate) fn remove_origin(&mut self, origin: &Url) {
        self.channels.retain(|channel| {
            !scoped_parts(&channel.id).is_some_and(|(source, _)| source == origin.as_str())
        });
    }

    pub(crate) fn visible(&self, channel: &DirectChannel, selected: Option<&str>) -> bool {
        let Some(federated) = channel.federated_id.as_ref() else {
            return true;
        };
        self.channels
            .iter()
            .filter(|other| other.federated_id.as_ref() == Some(federated))
            .min_by_key(|other| {
                (
                    selected != Some(other.id.as_str()),
                    scoped_parts(&other.id).is_some(),
                    &other.id,
                )
            })
            .is_none_or(|other| other.id == channel.id)
    }

    pub(crate) fn has_loaded(&self) -> bool {
        self.loaded
    }

    fn sort(&mut self) {
        self.channels.sort_unstable_by(|left, right| {
            right
                .recency()
                .cmp(&left.recency())
                .then_with(|| left.id.cmp(&right.id))
        });
    }

    fn upsert(&mut self, mut channel: DirectChannel) {
        if let Some(existing) = self
            .channels
            .iter_mut()
            .find(|existing| existing.id == channel.id)
        {
            if let Some(preview) = existing.last_message.take()
                && channel
                    .last_message
                    .as_ref()
                    .is_none_or(|incoming| incoming.order_key() <= preview.order_key())
            {
                channel.last_message = Some(preview);
            }
            *existing = channel;
        } else {
            self.channels.push(channel);
        }
        self.refresh_again |= self.loading;
        self.sort();
    }

    pub(crate) fn start_search(&mut self) {
        self.search_open = true;
        self.focus_search = true;
        self.query.clear();
        self.query_changed();
    }

    pub(crate) fn finish_search(&mut self) {
        self.search_open = false;
        self.focus_search = false;
        self.query.clear();
        self.query_changed();
    }

    pub(crate) fn query_changed(&mut self) {
        self.search_at = None;
        self.search_revision += 1;
        self.results.clear();
        self.error = None;
        self.searching = false;
        self.searched = false;
    }
}

pub(crate) enum Update {
    Channels(Vec<ChannelBatch>),
    Search {
        revision: u64,
        result: Result<Vec<User>, ApiError>,
    },
    Open {
        selection: u64,
        dialog_revision: Option<u64>,
        result: Result<Box<DirectChannel>, ApiError>,
    },
}

pub(crate) struct ChannelBatch {
    origin: Option<Url>,
    viewer: String,
    result: Result<Vec<DirectChannel>, ApiError>,
}

impl App {
    pub(crate) fn show_direct(&mut self) {
        self.show_text_view();
        if self.chat_kind != ChatKind::Direct {
            self.switch_channel(None, ChatKind::Direct);
            self.status = None;
            self.load_direct_channels();
            self.load_social();
        }
    }

    pub(crate) fn load_direct_channels(&mut self) {
        if self.session.is_none() {
            return;
        }
        if self.direct.loading {
            self.direct.refresh_again = true;
            return;
        }
        self.direct.loading = true;
        let sessions: Vec<_> = self
            .connected_origins()
            .enumerate()
            .filter_map(|(index, origin)| {
                self.session_for_origin(origin)
                    .cloned()
                    .map(|session| (index > 0, session))
            })
            .collect();
        let api = self.api.clone();
        self.launch(async move {
            let results =
                futures_util::future::join_all(sessions.into_iter().map(|(remote, session)| {
                    let api = api.clone();
                    async move {
                        let result = api.direct_channels(&session).await;
                        ChannelBatch {
                            origin: remote.then_some(session.origin),
                            viewer: session.user.id,
                            result,
                        }
                    }
                }))
                .await;
            AppUpdate::Direct(Update::Channels(results))
        });
    }

    pub(crate) fn search_direct(&mut self) {
        if self.session.is_none() {
            return;
        }
        let query = self.direct.query.trim().to_owned();
        if query.is_empty() || self.direct.searching {
            return;
        }
        self.direct.query_changed();
        self.direct.searching = true;
        let revision = self.direct.search_revision;
        let sessions: Vec<_> = self
            .connected_origins()
            .filter_map(|origin| self.session_for_origin(origin).cloned())
            .collect();
        let api = self.api.clone();
        self.launch(async move {
            let results = futures_util::future::join_all(sessions.into_iter().map(|session| {
                let api = api.clone();
                let query = query.clone();
                async move {
                    api.search_direct_users(&session, &query)
                        .await
                        .map(|users| {
                            users
                                .into_iter()
                                .filter(|user| user.id != session.user.id)
                                .map(|mut user| {
                                    user.delivered_by = Some(session.origin.clone());
                                    user
                                })
                                .collect::<Vec<_>>()
                        })
                }
            }))
            .await;
            let mut merged = std::collections::BTreeMap::new();
            let mut last_error = None;
            let mut any_success = false;
            for result in results {
                match result {
                    Ok(users) => {
                        any_success = true;
                        for user in users {
                            let Some(origin) = user.delivered_by.as_ref() else {
                                continue;
                            };
                            let identity = person_identity(&user, origin);
                            merged
                                .entry(identity)
                                .and_modify(|previous| {
                                    if user.home_instance.is_none() && user.delivered_by.is_some() {
                                        *previous = user.clone();
                                    }
                                })
                                .or_insert(user);
                        }
                    }
                    Err(error) => last_error = Some(error),
                }
            }
            let result = if !any_success && let Some(error) = last_error {
                Err(error)
            } else {
                Ok(merged.into_values().collect())
            };
            AppUpdate::Direct(Update::Search { revision, result })
        });
    }

    pub(crate) fn open_direct_chat(&mut self, user_id: String) {
        let Some(session) = self.social_session().cloned() else {
            return;
        };
        self.request_open_direct(session, json!({ "userId": user_id }));
    }

    pub(crate) fn open_direct_person(&mut self, user: User, delivered_by: Url) {
        let Some(session) = self
            .social_session()
            .or_else(|| self.session_for_origin(&delivered_by))
            .cloned()
        else {
            return;
        };
        let body = if session.origin == delivered_by {
            json!({ "userId": user.id })
        } else {
            let (home, id) = person_identity(&user, &delivered_by);
            json!({ "homeUserId": id, "homeInstance": home })
        };
        self.request_open_direct(session, body);
    }

    fn request_open_direct(&mut self, session: Session, body: serde_json::Value) {
        if self.direct.opening || self.chat_kind != ChatKind::Direct {
            return;
        }
        self.direct.opening = true;
        self.direct.error = None;
        let selection = self.channel_selection;
        let dialog_revision = self
            .direct
            .search_open
            .then_some(self.direct.search_revision);
        let remote = self
            .session
            .as_ref()
            .is_some_and(|primary| primary.origin != session.origin);
        let api = self.api.clone();
        self.launch(async move {
            AppUpdate::Direct(Update::Open {
                selection,
                dialog_revision,
                result: api
                    .open_direct_request(&session, body)
                    .await
                    .map(|channel| Box::new(channel.scoped(remote.then_some(&session.origin)))),
            })
        });
    }

    pub(crate) fn select_direct(&mut self, channel: String) {
        self.show_text_view();
        self.select_chat(channel, ChatKind::Direct);
    }

    pub(crate) fn apply_direct_update(&mut self, update: Update) {
        match update {
            Update::Channels(results) => {
                self.direct.loading = false;
                if std::mem::take(&mut self.direct.refresh_again) {
                    self.load_direct_channels();
                    return;
                }
                for ChannelBatch {
                    origin,
                    viewer,
                    result,
                } in results
                {
                    let current = match &origin {
                        Some(origin) => self.session_for_origin(origin),
                        None => self.session.as_ref(),
                    };
                    if current.is_none_or(|session| session.user.id != viewer) {
                        continue;
                    }
                    match result {
                        Ok(channels) => {
                            self.direct.channels.retain(|channel| {
                                scoped_parts(&channel.id).map(|(source, _)| source)
                                    != origin.as_ref().map(Url::as_str)
                            });
                            self.direct.channels.extend(
                                channels
                                    .into_iter()
                                    .map(|channel| channel.scoped(origin.as_ref())),
                            );
                            self.direct.loaded = true;
                        }
                        Err(error) if origin.is_none() => {
                            self.direct.error = Some(error.to_string())
                        }
                        Err(_) => {}
                    }
                }
                if self.chat_kind == ChatKind::Direct
                    && let Some(id) = self.selected_channel.as_deref()
                    && !self.direct.channels.iter().any(|channel| channel.id == id)
                {
                    self.switch_channel(None, ChatKind::Direct);
                }
                self.direct.sort();
            }
            Update::Search { revision, result } if revision == self.direct.search_revision => {
                self.direct.searching = false;
                match result {
                    Ok(users) => {
                        self.direct.results = users;
                        self.direct.searched = true;
                    }
                    Err(error) => self.direct.error = Some(error.to_string()),
                }
            }
            Update::Search { .. } => {}
            Update::Open {
                selection,
                dialog_revision,
                result,
            } => {
                self.direct.opening = false;
                if dialog_revision.is_some_and(|revision| revision != self.direct.search_revision) {
                    if let Ok(channel) = result {
                        self.direct.upsert(*channel);
                    }
                    return;
                }
                match result {
                    Ok(channel) => {
                        let id = channel.id.clone();
                        self.direct.upsert(*channel);
                        if self.chat_kind == ChatKind::Direct && selection == self.channel_selection
                        {
                            self.direct.finish_search();
                            self.select_direct(id);
                        }
                    }
                    Err(error) => self.direct.error = Some(error.to_string()),
                }
            }
        }
    }

    pub(crate) fn apply_direct_event(&mut self, event: DirectEvent) {
        match event {
            DirectEvent::ChannelCreated { dm_channel } => self.direct.upsert(dm_channel),
            DirectEvent::ChannelClosed { dm_channel_id } => {
                self.direct
                    .channels
                    .retain(|channel| channel.id != dm_channel_id);
                self.direct.refresh_again |= self.direct.loading;
                if self.chat_kind == ChatKind::Direct
                    && self.selected_channel.as_deref() == Some(dm_channel_id.as_str())
                {
                    self.switch_channel(None, ChatKind::Direct);
                }
            }
            DirectEvent::ChannelChanged { dm_channel_id } => {
                if self.chat_kind == ChatKind::Direct
                    || self
                        .direct
                        .channels
                        .iter()
                        .any(|item| item.id == dm_channel_id)
                {
                    self.load_direct_channels();
                }
            }
            DirectEvent::MessageCreated { message } => {
                let visible = self
                    .direct
                    .channels
                    .iter()
                    .find(|channel| channel.id == message.dm_channel_id)
                    .is_none_or(|channel| {
                        self.direct
                            .visible(channel, self.selected_channel.as_deref())
                    });
                if visible && matches!(message.kind, DirectMessageKind::User) {
                    self.realtime_message_alert(
                        &message.id,
                        crate::desktop::DesktopMessage {
                            channel: &message.dm_channel_id,
                            direct: true,
                            author: &message.user_id,
                            body: message.display_content(),
                        },
                        false,
                        &[],
                    );
                }
                self.apply_direct_message(message, false);
            }
            DirectEvent::MessageUpdated { message } => self.apply_direct_message(message, true),
            DirectEvent::MessageDeleted {
                dm_channel_id,
                message_id,
            } => {
                let removed_preview = self.direct.channels.iter().any(|channel| {
                    channel.id == dm_channel_id
                        && channel
                            .last_message
                            .as_ref()
                            .is_some_and(|message| message.id == message_id)
                });
                if self.chat_kind == ChatKind::Direct {
                    self.delete_message(&dm_channel_id, message_id);
                }
                if removed_preview {
                    self.load_direct_channels();
                }
            }
        }
    }

    fn apply_direct_message(&mut self, message: DirectMessage, edited: bool) {
        if let Some(channel) = self
            .direct
            .channels
            .iter_mut()
            .find(|channel| channel.id == message.dm_channel_id)
        {
            let replace_preview = if edited {
                channel
                    .last_message
                    .as_ref()
                    .is_some_and(|preview| preview.id == message.id)
            } else {
                channel
                    .last_message
                    .as_ref()
                    .is_none_or(|preview| message.order_key() >= preview.order_key())
            };
            if replace_preview {
                channel.last_message = Some(message.clone());
                self.direct.refresh_again |= self.direct.loading;
                self.direct.sort();
            }
        } else if self.chat_kind == ChatKind::Direct || self.direct.loaded {
            self.load_direct_channels();
        }
        if self.chat_kind == ChatKind::Direct {
            self.upsert_message(message.into());
        }
    }
}

impl Api {
    pub(crate) async fn direct_channels(
        &self,
        session: &Session,
    ) -> Result<Vec<DirectChannel>, ApiError> {
        read_json(self.authorized(session, Method::GET, ["api", "dm"])?).await
    }

    pub(crate) async fn search_direct_users(
        &self,
        session: &Session,
        query: &str,
    ) -> Result<Vec<User>, ApiError> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        read_json(
            self.authorized(session, Method::GET, ["api", "social", "search"])?
                .query(&[("q", query)]),
        )
        .await
    }

    /// The selected user ID belongs to the active session's instance.
    #[cfg(test)]
    pub(crate) async fn open_direct(
        &self,
        session: &Session,
        user_id: &str,
    ) -> Result<DirectChannel, ApiError> {
        self.open_direct_request(session, json!({ "userId": user_id }))
            .await
    }

    async fn open_direct_request(
        &self,
        session: &Session,
        body: serde_json::Value,
    ) -> Result<DirectChannel, ApiError> {
        read_json(
            self.authorized(session, Method::POST, ["api", "dm"])?
                .json(&body),
        )
        .await
    }

    /// The server returns this page oldest first. The cursor is a message ID.
    pub(crate) async fn direct_messages(
        &self,
        session: &Session,
        dm_channel_id: &str,
        before: Option<&str>,
    ) -> Result<Vec<DirectMessage>, ApiError> {
        let mut request = self
            .authorized(
                session,
                Method::GET,
                ["api", "dm", dm_channel_id, "messages"],
            )?
            .query(&[("limit", HISTORY_LIMIT)]);
        if let Some(cursor) = before.filter(|cursor| !cursor.is_empty()) {
            request = request.query(&[("before", cursor)]);
        }
        read_json(request).await
    }

    pub(crate) async fn send_direct(
        &self,
        session: &Session,
        dm_channel_id: &str,
        outgoing: crate::message_actions::Outgoing<'_>,
    ) -> Result<DirectMessage, ApiError> {
        read_json(
            self.authorized(
                session,
                Method::POST,
                ["api", "dm", dm_channel_id, "messages"],
            )?
            .json(&outgoing),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt};
    use tokio::{net::TcpStream, time::timeout};
    use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
    use url::Url;

    use super::*;

    type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

    async fn next_text(socket: &mut Socket) -> String {
        timeout(Duration::from_secs(8), async {
            loop {
                match socket.next().await.expect("fixture WebSocket stays open") {
                    Ok(Message::Text(text)) => return text.to_string(),
                    Ok(Message::Close(_)) | Err(_) => panic!("fixture WebSocket closed"),
                    Ok(_) => {}
                }
            }
        })
        .await
        .expect("fixture WebSocket sends text before the deadline")
    }

    async fn next_direct_event(socket: &mut Socket) -> DirectEvent {
        timeout(Duration::from_secs(8), async {
            loop {
                if let Ok(event) = serde_json::from_str(&next_text(socket).await) {
                    return event;
                }
            }
        })
        .await
        .expect("fixture WebSocket delivers a direct event")
    }

    #[test]
    fn direct_event_distinguishes_dm_identifiers_and_compact_previews() {
        let first: DirectEvent = serde_json::from_value(json!({
            "type": "dm_channel_created",
            "dmChannel": {
                "id": "dm-1",
                "members": [{ "id": "u1", "username": "one" }],
                "createdAt": 100,
                "lastMessage": {
                    "id": "22",
                    "dmChannelId": "dm-1",
                    "userId": "u1",
                    "content": null,
                    "createdAt": 128,
                    "attachments": [{ "type": "image/png", "filename": "pic.png" }]
                }
            }
        }))
        .unwrap();
        let DirectEvent::ChannelCreated { dm_channel } = first else {
            panic!("decode the conversation from the DM event");
        };
        assert_eq!(dm_channel.id, "dm-1");
        assert_eq!(dm_channel.recency(), 128);
        let preview = dm_channel.last_message.unwrap();
        assert!(preview.user.is_none());
        assert_eq!(preview.display_content(), "Вложение");

        let message: DirectEvent = serde_json::from_value(json!({
            "type": "dm_message_created",
            "message": {
                "id": "23",
                "dmChannelId": "dm-1",
                "channelId": "ignored-compatibility-field",
                "userId": "u1",
                "type": "system",
                "content": "{}",
                "createdAt": 129
            }
        }))
        .unwrap();
        let DirectEvent::MessageCreated { message } = message else {
            panic!("decode the live DM message");
        };
        let rendered = ChatMessage::from(message);
        assert_eq!(rendered.channel_id, "dm-1");
        assert_eq!(rendered.content, "Системное сообщение");
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires the isolated Backspace fixture with two local accounts"]
    async fn isolated_server_native_direct_round_trip() {
        let fixture =
            |key| std::env::var(key).expect("set the local Backspace fixture environment");
        let origin = fixture("BACKSPACE_NATIVE_TEST_ORIGIN");
        let url = Url::parse(&origin).expect("parse the fixture URL");
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        assert_eq!(url.scheme(), "http");
        let first_user = fixture("BACKSPACE_NATIVE_TEST_USERNAME");
        let first_password = fixture("BACKSPACE_NATIVE_TEST_PASSWORD");
        let peer_user = fixture("BACKSPACE_NATIVE_TEST_PEER_USERNAME");
        let peer_password = fixture("BACKSPACE_NATIVE_TEST_PEER_PASSWORD");
        let api = Api::new().expect("initialize the native API client");
        let (first, peer) = tokio::try_join!(
            api.login(&origin, &first_user, &first_password),
            api.login(&origin, &peer_user, &peer_password)
        )
        .expect("sign in as two local fixture users");

        let mut socket_url = url.join("/ws").expect("derive the fixture socket URL");
        socket_url.set_scheme("ws").expect("use loopback WS");
        let (mut socket, _) = timeout(Duration::from_secs(5), connect_async(socket_url.as_str()))
            .await
            .expect("open the fixture socket on deadline")
            .expect("connect the recipient's WebSocket");
        let auth = json!({"type": "auth", "token": peer.token, "client": "desktop"});
        socket
            .send(Message::Text(auth.to_string().into()))
            .await
            .expect("authenticate the recipient's socket");
        let ready: serde_json::Value = serde_json::from_str(&next_text(&mut socket).await)
            .expect("read the recipient's ready payload");
        assert_eq!(ready["type"], "ready");

        let found = api
            .search_direct_users(&first, &format!("  {peer_user}  "))
            .await
            .expect("find the local peer through /api/social/search");
        assert!(found.iter().any(|user| user.id == peer.user.id));
        let direct = api
            .open_direct(&first, &peer.user.id)
            .await
            .expect("open a new direct conversation");
        assert_eq!(direct.members.len(), 2);
        assert!(direct.members.iter().any(|user| user.id == peer.user.id));
        let again = api
            .open_direct(&first, &peer.user.id)
            .await
            .expect("reopening resolves to the existing conversation");
        assert_eq!(again.id, direct.id);
        assert!(
            api.direct_channels(&peer)
                .await
                .expect("list the recipient's open conversations")
                .iter()
                .all(|candidate| candidate.id != direct.id)
        );

        let sent = api
            .send_direct(
                &first,
                &direct.id,
                crate::message_actions::Outgoing::plain("  Первое локальное сообщение  "),
            )
            .await
            .expect("send a local DM");
        assert_eq!(sent.display_content(), "Первое локальное сообщение");
        let DirectEvent::ChannelCreated { dm_channel } = next_direct_event(&mut socket).await
        else {
            panic!("the first message opens the conversation for its recipient");
        };
        assert_eq!(dm_channel.id, direct.id);
        assert_eq!(dm_channel.last_message.unwrap().id, sent.id);
        let DirectEvent::MessageCreated { message } = next_direct_event(&mut socket).await else {
            panic!("the recipient receives the message after the conversation opens");
        };
        assert_eq!(message.id, sent.id);
        assert_eq!(message.dm_channel_id, direct.id);
        assert!(
            api.direct_channels(&peer)
                .await
                .expect("refresh the recipient's conversations")
                .iter()
                .any(|candidate| candidate.id == direct.id)
        );

        let reply = api
            .send_direct(
                &peer,
                &direct.id,
                crate::message_actions::Outgoing::plain("Локальный ответ"),
            )
            .await
            .expect("send from the other member");
        let latest = api
            .direct_messages(&first, &direct.id, None)
            .await
            .expect("load current DM history");
        assert_eq!(latest.len(), 2);
        assert_eq!(latest[0].id, sent.id);
        assert_eq!(latest[1].id, reply.id);
        let older = api
            .direct_messages(&first, &direct.id, Some(&reply.id))
            .await
            .expect("load older DM history by message ID");
        assert_eq!(older.len(), 1);
        assert_eq!(older[0].id, sent.id);
    }
}

#[cfg(test)]
#[test]
fn closing_the_picker_ignores_late_results_without_interrupting_history() {
    let mut app = crate::ui_preview::fixture(&eframe::egui::Context::default());
    app.switch_channel(Some("dm".into()), ChatKind::Direct);
    app.loading_messages = true;
    let selection = app.channel_selection;
    app.direct.start_search();
    app.direct.opening = true;
    let revision = app.direct.search_revision;
    app.direct.finish_search();
    let channel = serde_json::from_str(r#"{"id":"new","members":[],"createdAt":0}"#).unwrap();
    app.apply_direct_update(Update::Open {
        selection,
        dialog_revision: Some(revision),
        result: Ok(Box::new(channel)),
    });
    assert_eq!(app.selected_channel.as_deref(), Some("dm"));
    assert_eq!(app.channel_selection, selection);
    assert!(app.loading_messages && !app.direct.opening && !app.direct.search_open);
    assert!(app.direct.channels.iter().any(|c| c.id == "new"));
}
