use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

use crate::{
    App, Update,
    api::{Api, ApiError, Session, User, read_json},
    ui_roster::Presence,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Online,
    All,
    Pending,
    Add,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Request {
    pub(crate) id: String,
    pub(crate) from_id: String,
    pub(crate) user: Option<User>,
}

#[derive(Default)]
pub(crate) struct List {
    pub(crate) friends: Vec<User>,
    pub(crate) requests: Vec<Request>,
}

#[derive(Default)]
pub(crate) struct Social {
    pub(crate) list: List,
    pub(crate) tab: Tab,
    pub(crate) username: String,
    pub(crate) people: crate::people::State,
    pub(crate) pending_removal: Option<String>,
    pub(crate) loading: bool,
    pub(crate) busy: bool,
    pub(crate) error: Option<String>,
    pub(crate) notice: Option<&'static str>,
    refresh: bool,
}

pub(crate) enum Change {
    Send(String),
    SendIdentity {
        username: String,
        host: String,
        id: String,
    },
    Respond {
        id: String,
        accept: bool,
    },
    Cancel(String),
    Remove(String),
}

pub(crate) fn presence(account: &User) -> Presence {
    match account.status.as_deref() {
        Some("online") => Presence::Online,
        Some("idle") => Presence::Idle,
        Some("dnd") => Presence::Dnd,
        _ => Presence::Offline,
    }
}

impl Social {
    pub(crate) fn set_presence(&mut self, user: &str, presence: Presence) {
        if let Some(friend) = self
            .list
            .friends
            .iter_mut()
            .find(|friend| friend.id == user)
        {
            friend.status = Some(
                match presence {
                    Presence::Online => "online",
                    Presence::Idle => "idle",
                    Presence::Dnd => "dnd",
                    Presence::Offline => "offline",
                }
                .into(),
            );
        }
    }
}

impl Api {
    async fn social_list(&self, session: &Session) -> Result<List, ApiError> {
        let friends = self.authorized(session, Method::GET, ["api", "social", "friends"])?;
        let requests = self.authorized(session, Method::GET, ["api", "social", "requests"])?;
        let (friends, requests) = tokio::try_join!(read_json(friends), read_json(requests))?;
        Ok(List { friends, requests })
    }

    async fn social_change(&self, session: &Session, change: Change) -> Result<(), ApiError> {
        let request = match change {
            Change::Send(username) => self
                .authorized(session, Method::POST, ["api", "social", "requests"])?
                .json(&json!({"username": username})),
            Change::SendIdentity { username, host, id } => self
                .authorized(session, Method::POST, ["api", "social", "requests"])?
                .json(&json!({"username": username,"homeInstance":host,"homeUserId":id})),
            Change::Respond { ref id, accept } => self
                .authorized(session, Method::PATCH, ["api", "social", "requests", id])?
                .json(&json!({"status": if accept { "accepted" } else { "declined" }})),
            Change::Cancel(ref id) => {
                self.authorized(session, Method::DELETE, ["api", "social", "requests", id])?
            }
            Change::Remove(ref id) => {
                self.authorized(session, Method::DELETE, ["api", "social", "friends", id])?
            }
        };
        read_json::<serde_json::Value>(request).await?;
        Ok(())
    }
}

impl App {
    pub(crate) fn show_friends(&mut self) {
        let already_direct = self.chat_kind == crate::ChatKind::Direct;
        self.show_direct();
        if self.selected_channel.is_some() {
            self.switch_channel(None, crate::ChatKind::Direct);
        }
        if already_direct {
            self.load_social();
        }
    }

    pub(crate) fn load_social(&mut self) {
        if self.direct.social.loading {
            self.direct.social.refresh = true;
            return;
        }
        let Some(session) = self.social_session().cloned() else {
            self.direct.social.error =
                Some("Подключитесь к домашнему серверу, чтобы увидеть друзей.".into());
            return;
        };
        self.direct.social.loading = true;
        let api = self.api.clone();
        self.launch(async move { Update::Social(api.social_list(&session).await) });
    }

    pub(crate) fn change_social(&mut self, change: Change) {
        if self.direct.social.busy {
            return;
        }
        let Some(session) = self.social_session().cloned() else {
            self.direct.social.error =
                Some("Подключитесь к домашнему серверу, чтобы управлять друзьями.".into());
            return;
        };
        self.direct.social.busy = true;
        self.direct.social.notice = None;
        self.direct.social.error = None;
        let sent = matches!(change, Change::Send(_) | Change::SendIdentity { .. });
        let api = self.api.clone();
        self.launch(async move {
            Update::SocialChanged {
                sent,
                result: api.social_change(&session, change).await,
            }
        });
    }

    pub(crate) fn apply_social(&mut self, result: Result<List, ApiError>) {
        let social = &mut self.direct.social;
        social.loading = false;
        match result {
            Ok(mut list) => {
                list.friends
                    .sort_by_cached_key(|account| crate::ui::display_name(account).to_lowercase());
                social.list = list;
            }
            Err(error) => social.error = Some(error.to_string()),
        }
        if std::mem::take(&mut social.refresh) {
            self.load_social();
        }
    }

    pub(crate) fn apply_social_change(&mut self, sent: bool, result: Result<(), ApiError>) {
        let social = &mut self.direct.social;
        social.busy = false;
        match result {
            Ok(()) => {
                if sent {
                    social.username.clear();
                    social.people.invalidate();
                    social.notice = Some("Запрос отправлен");
                }
                self.load_social();
            }
            Err(error) => social.error = Some(error.to_string()),
        }
    }
}
