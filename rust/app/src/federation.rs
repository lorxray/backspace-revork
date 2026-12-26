use crate::i18n::t;
use std::{collections::BTreeMap, sync::Arc};

use eframe::egui;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, mpsc, watch},
    task::JoinHandle,
};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    App, ChatKind, Envelope, Update as AppUpdate,
    api::{Api, ApiError, Session, Space, User, normalize_address, read_json},
    dm_call, profile, socket,
};

const SEPARATOR: char = '\u{1f}';

pub(crate) fn scoped_id(origin: &Url, wire: &str) -> String {
    format!("{origin}{SEPARATOR}{wire}")
}

pub(crate) fn scoped_parts(id: &str) -> Option<(&str, &str)> {
    id.split_once(SEPARATOR)
}

pub(crate) fn wire_id(id: &str) -> &str {
    scoped_parts(id).map_or(id, |(_, wire)| wire)
}

pub(crate) fn check_route<'a>(origin: &Url, id: &'a str) -> Result<&'a str, ApiError> {
    match scoped_parts(id) {
        Some((source, wire)) if source == origin.as_str() => Ok(wire),
        Some(_) => Err(ApiError::WrongOrigin),
        None => Ok(id),
    }
}

fn host(origin: &Url) -> String {
    let hostname = origin.host_str().unwrap_or_default();
    origin
        .port()
        .map_or_else(|| hostname.to_owned(), |port| format!("{hostname}:{port}"))
}

pub(crate) fn person_identity(user: &User, origin: &Url) -> (String, String) {
    if !user.federation_home_orphaned
        && let (Some(address), Some(id)) =
            (user.home_instance.as_deref(), user.home_user_id.as_ref())
        && let Ok(home) = normalize_address(address)
    {
        return (home.host_str().unwrap_or_default().to_owned(), id.clone());
    }
    (
        origin.host_str().unwrap_or_default().to_owned(),
        user.id.clone(),
    )
}

fn home_name(user: &User) -> &str {
    if user.federation_home_orphaned || user.home_instance.is_some() {
        user.username.split('@').next().unwrap_or(&user.username)
    } else {
        &user.username
    }
}

fn is_home_at(user: &User, primary: &Url, candidate: &Url) -> bool {
    user.home_instance
        .as_deref()
        .filter(|_| !user.federation_home_orphaned)
        .map_or(candidate == primary, |address| {
            normalize_address(address).is_ok_and(|origin| origin.host() == candidate.host())
        })
}

fn same_federated_account(home: &Session, remote: &Session) -> bool {
    remote
        .user
        .home_instance
        .as_deref()
        .and_then(|value| normalize_address(value).ok())
        .is_some_and(|origin| origin.host() == home.origin.host())
        && remote.user.home_user_id.as_deref() == Some(&home.user.id)
        && !remote.user.federation_home_orphaned
}

#[derive(Deserialize)]
struct Credential {
    origin: String,
    secret: String,
    provisioned: bool,
}

impl Drop for Credential {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

impl Api {
    async fn federation_credential(
        &self,
        home: &Session,
        origin: &Url,
        mark_provisioned: bool,
    ) -> Result<Credential, ApiError> {
        let credential: Credential = read_json(
            self.authorized(
                home,
                Method::POST,
                ["api", "users", "@me", "federation-credential"],
            )?
            .json(&json!({
                "origin": origin.origin().ascii_serialization(),
                "markProvisioned": mark_provisioned,
            })),
        )
        .await?;
        if normalize_address(&credential.origin)? != *origin || credential.secret.is_empty() {
            return Err(ApiError::WrongOrigin);
        }
        Ok(credential)
    }

    async fn federated_login(
        &self,
        primary: &Session,
        home: Option<&Session>,
        origin: Url,
        password: &str,
    ) -> Result<Session, ApiError> {
        if primary
            .user
            .home_instance
            .as_deref()
            .and_then(|value| normalize_address(value).ok())
            .as_ref()
            == Some(&origin)
            && !primary.user.federation_home_orphaned
        {
            return self
                .authenticate_at(
                    origin,
                    "login",
                    json!({ "username": home_name(&primary.user), "password": password }),
                )
                .await;
        }
        let home = home.ok_or_else(|| {
            ApiError::FederationHomeRequired(
                primary
                    .user
                    .home_instance
                    .clone()
                    .unwrap_or_else(|| host(&primary.origin)),
            )
        })?;
        #[derive(Deserialize)]
        struct Verification {
            valid: bool,
        }
        let verified: Verification = read_json(
            self.authorized(
                home,
                Method::POST,
                ["api", "users", "@me", "verify-password"],
            )?
            .json(&json!({ "password": password })),
        )
        .await?;
        if !verified.valid {
            return Err(ApiError::InvalidHomePassword);
        }
        let credential = self.federation_credential(home, &origin, false).await?;
        let home_host = home.origin.host_str().ok_or(ApiError::InvalidAddress)?;
        let username = format!("{}@{}", home_name(&home.user), home_host);
        let mut registration = json!({
            "username": username,
            "password": credential.secret.as_str(),
            "homeInstance": home_host,
            "homeUserId": home.user.id,
        });
        if let Some(name) = home.user.display_name.as_ref() {
            registration["displayName"] = json!(name);
        }
        let remote = match self
            .authenticate_at(origin.clone(), "register", registration)
            .await
        {
            Ok(remote) => remote,
            Err(ApiError::Rejected {
                status: 409 | 403,
                code,
            }) if matches!(
                code.as_str(),
                "username_taken"
                    | "registration_closed"
                    | "federated_registration_closed"
                    | "invite_required"
                    | "request_failed"
            ) =>
            {
                match self
                    .authenticate_at(
                        origin.clone(),
                        "login",
                        json!({ "username": username, "password": credential.secret.as_str() }),
                    )
                    .await
                {
                    Err(ApiError::Rejected {
                        status: 400 | 401 | 403,
                        ..
                    }) => {
                        return Err(ApiError::RemotePasswordRequired(username));
                    }
                    result => result?,
                }
            }
            Err(error) => return Err(error),
        };
        if !same_federated_account(home, &remote) {
            return Err(ApiError::WrongOrigin);
        }
        if !credential.provisioned {
            let _ = self.federation_credential(home, &origin, true).await;
        }
        Ok(remote)
    }

    async fn prepare_federation(
        &self,
        home: &Session,
        mut remote: Session,
        reconcile: bool,
    ) -> Session {
        if home.origin == remote.origin {
            return remote;
        }
        if same_federated_account(home, &remote)
            && let Ok(credential) = self
                .federation_credential(home, &remote.origin, false)
                .await
            && (reconcile || !credential.provisioned)
        {
            #[derive(Deserialize)]
            struct PasswordChanged {
                token: String,
            }
            let rotated = async {
                read_json::<PasswordChanged>(
                    self.authorized(
                        &remote,
                        Method::POST,
                        ["api", "users", "@me", "change-password"],
                    )?
                    .json(&json!({ "newPassword": credential.secret.as_str() })),
                )
                .await
            };
            if let Ok(value) = rotated.await
                && !value.token.is_empty()
            {
                remote.token.zeroize();
                remote.token = value.token;
                let _ = self.federation_credential(home, &remote.origin, true).await;
            }
        }
        if let Ok(request) =
            self.authorized(home, Method::POST, ["api", "federation", "peer", "ensure"])
        {
            let _ = crate::api::checked_response(request.json(&json!({
                "remoteOrigin": remote.origin.origin().ascii_serialization(),
                "reason": "instance_connect",
            })))
            .await;
        }
        remote
    }

    async fn known_instances(&self, primary: &Session) -> Result<Vec<KnownInstance>, ApiError> {
        #[derive(Default, Deserialize)]
        struct Registry {
            registry: Vec<KnownInstance>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Topology {
            #[serde(default)]
            replicated_instances: Option<Vec<KnownInstance>>,
        }
        let (registry, topology) = tokio::join!(
            read_json::<Registry>(self.authorized(
                primary,
                Method::GET,
                ["api", "users", "@me", "federation-registry"]
            )?),
            read_json::<Topology>(self.authorized(
                primary,
                Method::GET,
                ["api", "users", "@me"]
            )?),
        );
        let mut by_origin = BTreeMap::new();
        for mut entry in registry.unwrap_or_default().registry.into_iter().chain(
            topology
                .ok()
                .and_then(|value| value.replicated_instances)
                .unwrap_or_default(),
        ) {
            let address = if entry.origin.is_empty() {
                &entry.domain
            } else {
                &entry.origin
            };
            if let Ok(origin) = normalize_address(address)
                && origin != primary.origin
            {
                entry.origin = origin.to_string();
                by_origin.entry(entry.origin.clone()).or_insert(entry);
            }
        }
        Ok(by_origin.into_values().collect())
    }

    async fn save_registry_entry(
        &self,
        book: &Session,
        entry: &RegistryEntry,
    ) -> Result<(), ApiError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Registry {
            registry: Vec<Value>,
            updated_at: i64,
        }
        let endpoint = ["api", "users", "@me", "federation-registry"];
        let mut registry: Registry =
            read_json(self.authorized(book, Method::GET, endpoint)?).await?;
        let current = chrono::Utc::now().timestamp_millis();
        let timestamp = current.max(registry.updated_at.saturating_add(1));
        let existing = registry.registry.iter().position(|row| {
            row["origin"]
                .as_str()
                .and_then(|origin| normalize_address(origin).ok())
                .as_ref()
                == Some(&entry.origin)
        });
        let status = if entry.connected {
            "connected"
        } else {
            "disconnected"
        };
        let current_row = match existing {
            Some(index) => {
                let row = &mut registry.registry[index];
                row["status"] = json!(status);
                row["username"] = json!(entry.username);
                row["label"] = json!(entry.label);
                row["errorMessage"] = Value::Null;
                row
            }
            None if registry.registry.len() < 100 => {
                registry.registry.push(json!({
                    "origin": entry.origin.origin().ascii_serialization(),
                    "label": entry.label,
                    "username": entry.username,
                    "status": status,
                    "addedAt": current,
                }));
                registry
                    .registry
                    .last_mut()
                    .expect("registry entry was just inserted")
            }
            None => return Ok(()),
        };
        if entry.connected {
            current_row["lastConnectedAt"] = json!(current);
            current_row["disconnectedAt"] = Value::Null;
            current_row["remoteUserId"] = json!(entry.user_id);
        } else {
            current_row["disconnectedAt"] = json!(current);
        }
        crate::api::checked_response(self.authorized(book, Method::PUT, endpoint)?.json(&json!({
            "registry": registry.registry,
            "updatedAt": timestamp,
        })))
        .await?;
        Ok(())
    }

    async fn remember_topology(&self, home: &Session, remote: &Session) -> Result<(), ApiError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Topology {
            replicated_instances: Option<Vec<Value>>,
        }
        let endpoint = ["api", "users", "@me"];
        let current: Topology = read_json(self.authorized(home, Method::GET, endpoint)?).await?;
        let mut remotes = current.replicated_instances.unwrap_or_default();
        let remote_origin = remote.origin.origin().ascii_serialization();
        if !remotes.iter().any(|entry| {
            entry["origin"]
                .as_str()
                .or_else(|| entry["domain"].as_str())
                .and_then(|origin| normalize_address(origin).ok())
                .as_ref()
                == Some(&remote.origin)
        }) && remotes.len() < 20
        {
            remotes.push(json!({"origin": remote_origin, "username": remote.user.username}));
            crate::api::checked_response(
                self.authorized(home, Method::PATCH, endpoint)?
                    .json(&json!({ "replicatedInstances": remotes })),
            )
            .await?;
        }
        let mut others = vec![json!({
            "origin": home.origin.origin().ascii_serialization(),
            "username": home.user.username,
        })];
        others.extend(
            remotes
                .into_iter()
                .filter(|entry| {
                    entry["origin"]
                        .as_str()
                        .or_else(|| entry["domain"].as_str())
                        .and_then(|origin| normalize_address(origin).ok())
                        .as_ref()
                        != Some(&remote.origin)
                })
                .take(19),
        );
        crate::api::checked_response(
            self.authorized(remote, Method::PATCH, endpoint)?
                .json(&json!({ "replicatedInstances": others })),
        )
        .await?;
        Ok(())
    }
}

#[derive(Deserialize)]
pub(crate) struct KnownInstance {
    #[serde(default)]
    origin: String,
    #[serde(default)]
    domain: String,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    label: Option<String>,
}

struct RegistryEntry {
    origin: Url,
    username: String,
    label: String,
    user_id: String,
    connected: bool,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct SavedRemote {
    origin: String,
    label: String,
    username: String,
    token: Option<String>,
    enabled: bool,
}

impl Drop for SavedRemote {
    fn drop(&mut self) {
        if let Some(token) = self.token.as_mut() {
            token.zeroize();
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Cache {
    owner_origin: String,
    owner_id: String,
    peers: Vec<SavedRemote>,
}

#[derive(Default)]
struct Peer {
    label: String,
    username: String,
    token: Option<Zeroizing<String>>,
    session: Option<Session>,
    socket: Option<JoinHandle<()>>,
    control: Option<watch::Sender<socket::Control>>,
    reads: Option<mpsc::Sender<socket::ChatCommand>>,
    calls: Option<mpsc::Sender<dm_call::Command>>,
    generation: u64,
    enabled: bool,
    error: Option<String>,
}

impl Peer {
    fn close(&mut self) {
        if let Some(control) = self.control.take() {
            control.send_modify(|current| current.close = true);
        }
        self.socket.take();
        if let Some(mut session) = self.session.take() {
            session.token.zeroize();
        }
        self.reads.take();
        self.calls.take();
        self.generation = self.generation.wrapping_add(1);
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) open: bool,
    address: String,
    username: String,
    password: String,
    explicit_login: bool,
    pending: bool,
    error: Option<String>,
    peers: BTreeMap<String, Peer>,
    registry_writer: Arc<Mutex<()>>,
}

pub(crate) enum Update {
    Known(Result<Vec<KnownInstance>, ApiError>),
    Connected(Result<Session, ApiError>),
    Resumed {
        origin: String,
        generation: u64,
        result: Result<Session, ApiError>,
    },
    Spaces {
        origin: Url,
        generation: u64,
        result: Result<Vec<Space>, ApiError>,
    },
    NotificationSettings {
        origin: Url,
        generation: u64,
        result: Result<crate::notifications::List, ApiError>,
    },
    Socket {
        origin: Url,
        generation: u64,
        event: Box<socket::Event>,
    },
    RegistrySynced,
}

impl App {
    pub(crate) fn session_for_origin(&self, origin: &Url) -> Option<&Session> {
        self.session
            .as_ref()
            .filter(|home| home.origin == *origin)
            .or_else(|| self.federation.peers.get(origin.as_str())?.session.as_ref())
    }

    pub(crate) fn connected_origins(&self) -> impl Iterator<Item = &Url> {
        self.session.iter().map(|session| &session.origin).chain(
            self.federation
                .peers
                .values()
                .filter_map(|peer| peer.session.as_ref())
                .map(|session| &session.origin),
        )
    }

    pub(crate) fn space_key(&self, origin: &Url, id: &str) -> String {
        if self
            .session
            .as_ref()
            .is_some_and(|primary| primary.origin == *origin)
        {
            id.to_owned()
        } else {
            scoped_id(origin, id)
        }
    }

    pub(crate) fn channel_key(&self, origin: &Url, id: &str) -> String {
        self.space_key(origin, id)
    }

    pub(crate) fn session_for_space(&self, id: &str) -> Option<&Session> {
        match scoped_parts(id) {
            Some((origin, _)) => self.federation.peers.get(origin)?.session.as_ref(),
            None => self.session.as_ref(),
        }
    }

    pub(crate) fn space_session(&self) -> Option<&Session> {
        match self.selected_space.as_deref() {
            Some(id) => self.session_for_space(id),
            None => self.session.as_ref(),
        }
    }

    pub(crate) fn chat_session(&self) -> Option<&Session> {
        match self.selected_channel.as_deref() {
            Some(id) => self.session_for_space(id),
            None if self.chat_kind == ChatKind::Direct => self.social_session(),
            None => self.space_session(),
        }
    }

    pub(crate) fn social_session(&self) -> Option<&Session> {
        let primary = self.session.as_ref()?;
        if primary.user.home_instance.is_none() || primary.user.federation_home_orphaned {
            return Some(primary);
        }
        self.federation.peers.values().find_map(|peer| {
            let home = peer.session.as_ref()?;
            (is_home_at(&primary.user, &primary.origin, &home.origin)
                && (home.user.home_instance.is_none() || home.user.federation_home_orphaned)
                && primary.user.home_user_id.as_deref() == Some(home.user.id.as_str()))
            .then_some(home)
        })
    }

    pub(crate) fn chat_socket(&self) -> Option<&mpsc::Sender<socket::ChatCommand>> {
        self.chat_socket_for(self.selected_channel.as_deref()?)
    }

    pub(crate) fn chat_socket_for(&self, id: &str) -> Option<&mpsc::Sender<socket::ChatCommand>> {
        match scoped_parts(id) {
            Some((origin, _)) => self.federation.peers.get(origin)?.reads.as_ref(),
            None => self.chat_commands.as_ref(),
        }
    }

    pub(crate) fn socket_ready_for(&self, id: &str) -> bool {
        if scoped_parts(id).is_some() {
            self.chat_socket_for(id).is_some()
        } else {
            self.socket_ready
        }
    }

    pub(crate) fn chat_socket_ready(&self) -> bool {
        self.selected_channel.as_deref().map_or_else(
            || {
                self.selected_space
                    .as_deref()
                    .map_or(self.socket_ready, |id| self.socket_ready_for(id))
            },
            |id| self.socket_ready_for(id),
        )
    }

    pub(crate) fn voice_socket_ready(&self) -> bool {
        self.voice_channel
            .as_deref()
            .map_or(self.socket_ready, |id| self.socket_ready_for(id))
    }

    pub(crate) fn call_socket(&self, id: &str) -> Option<&mpsc::Sender<dm_call::Command>> {
        match scoped_parts(id) {
            Some((origin, _)) => self.federation.peers.get(origin)?.calls.as_ref(),
            None => self.dm_commands.as_ref(),
        }
    }

    pub(crate) fn sync_remote_voice(&self, presence: Option<&socket::VoicePresence>) {
        for (origin, peer) in &self.federation.peers {
            if let Some(control) = &peer.control {
                let voice = presence
                    .filter(|value| {
                        scoped_parts(&value.channel).is_some_and(|(source, _)| source == origin)
                    })
                    .cloned();
                control.send_if_modified(|current| {
                    if current.voice == voice {
                        return false;
                    }
                    current.voice = voice;
                    true
                });
            }
        }
    }

    pub(crate) fn restore_federation(&mut self) {
        let Some(primary) = self.session.clone() else {
            return;
        };
        if self.preferences.remember
            && let Ok(Some(cache)) = self.profile.federation()
            && cache.owner_origin == primary.origin.as_str()
            && cache.owner_id == primary.user.id
        {
            let mut resume = Vec::new();
            for entry in cache.peers.iter().take(20) {
                let Ok(origin) = normalize_address(&entry.origin) else {
                    continue;
                };
                if origin == primary.origin || origin.as_str() != entry.origin {
                    continue;
                }
                let mut peer = Peer::default();
                peer.label.clone_from(&entry.label);
                peer.username.clone_from(&entry.username);
                peer.token = entry
                    .token
                    .as_ref()
                    .map(|value| Zeroizing::new(value.clone()));
                peer.enabled = entry.enabled;
                self.federation.peers.insert(entry.origin.clone(), peer);
                if entry.enabled && entry.token.is_some() {
                    resume.push(entry.origin.clone());
                }
            }
            for origin in resume {
                self.resume_remote(&origin);
            }
        }
        let api = self.api.clone();
        self.launch(async move {
            AppUpdate::Federation(Update::Known(api.known_instances(&primary).await))
        });
    }

    pub(crate) fn save_federation(&self) {
        let Some(primary) = self.session.as_ref() else {
            return;
        };
        if !self.preferences.remember {
            let _ = self.profile.forget_federation();
            return;
        }
        let cache = Cache {
            owner_origin: primary.origin.to_string(),
            owner_id: primary.user.id.clone(),
            peers: self
                .federation
                .peers
                .iter()
                .map(|(origin, peer)| SavedRemote {
                    origin: origin.clone(),
                    label: peer.label.clone(),
                    username: peer.username.clone(),
                    token: peer.token.as_ref().map(|token| token.to_string()),
                    enabled: peer.enabled,
                })
                .collect(),
        };
        let _ = self.profile.save_federation(&cache);
    }

    pub(crate) fn connect_remote(&mut self) {
        let state = &self.federation;
        if state.pending || state.address.trim().is_empty() || state.password.is_empty() {
            return;
        }
        let Some(primary) = self.session.clone() else {
            return;
        };
        let home = self.social_session().cloned();
        let address = state.address.trim().to_owned();
        let username = state.username.trim().to_owned();
        let explicit = state.explicit_login;
        if explicit && username.is_empty() {
            return;
        }
        self.federation.pending = true;
        self.federation.error = None;
        let password = Zeroizing::new(std::mem::take(&mut self.federation.password));
        let api = self.api.clone();
        self.launch(async move {
            let result = async {
                let origin = api.verify_instance(&address).await?;
                if origin == primary.origin {
                    return Err(ApiError::WrongOrigin);
                }
                let session = if explicit {
                    api.authenticate_at(
                        origin,
                        "login",
                        json!({ "username": username, "password": password.as_str() }),
                    )
                    .await?
                } else {
                    api.federated_login(&primary, home.as_ref(), origin, &password)
                        .await?
                };
                Ok(match home {
                    Some(home) => api.prepare_federation(&home, session, explicit).await,
                    None => session,
                })
            }
            .await;
            AppUpdate::Federation(Update::Connected(result))
        });
    }

    fn resume_remote(&mut self, origin: &str) {
        let home = self.social_session().cloned();
        let Some(peer) = self.federation.peers.get_mut(origin) else {
            return;
        };
        let Some(token) = &peer.token else {
            self.remote_form(origin);
            return;
        };
        let origin = origin.to_owned();
        let saved = profile::SavedSession {
            origin: origin.clone(),
            token: token.to_string(),
        };
        peer.generation = peer.generation.wrapping_add(1);
        peer.enabled = true;
        peer.error = None;
        let generation = peer.generation;
        let api = self.api.clone();
        self.launch(async move {
            let result = match api.restore_session(saved).await {
                Ok(session) => Ok(match home {
                    Some(home) => api.prepare_federation(&home, session, false).await,
                    None => session,
                }),
                Err(error) => Err(error),
            };
            AppUpdate::Federation(Update::Resumed {
                origin,
                generation,
                result,
            })
        });
    }

    pub(crate) fn remote_form(&mut self, origin: &str) {
        self.federation.address = origin.to_owned();
        self.federation.username = self
            .federation
            .peers
            .get(origin)
            .map_or_else(String::new, |peer| peer.username.clone());
        self.federation.password.zeroize();
        self.federation.explicit_login = false;
        self.federation.error = None;
        self.federation.open = true;
    }

    fn attach_remote(&mut self, session: Session) {
        let origin = session.origin.clone();
        // A reauthenticated connection can use a different local row on the
        // same peer. Discard its old views before installing the new identity.
        self.drop_remote_views(&origin);
        let peer = self.federation.peers.entry(origin.to_string()).or_default();
        peer.close();
        if peer.label.is_empty() {
            peer.label = host(&origin);
        }
        peer.username = session.user.username.clone();
        peer.token = Some(Zeroizing::new(session.token.clone()));
        peer.session = Some(session.clone());
        peer.enabled = true;
        peer.error = None;
        let (control, settings) = watch::channel(socket::Control::default());
        peer.control = Some(control);
        let generation = peer.generation;
        let tx = self.tx.clone();
        let repaint = self.repaint.clone();
        let session_id = self.session_id;
        let socket_origin = origin.clone();
        let socket_session = session.clone();
        peer.socket = Some(self.runtime.spawn(async move {
            socket::run(socket_session, settings, move |event| {
                let tx = tx.clone();
                let repaint = repaint.clone();
                let origin = socket_origin.clone();
                async move {
                    let sent = tx
                        .send(Envelope {
                            session: session_id,
                            update: AppUpdate::Federation(Update::Socket {
                                origin,
                                generation,
                                event: Box::new(event),
                            }),
                        })
                        .await
                        .is_ok();
                    if sent {
                        repaint.request_repaint();
                    }
                    sent
                }
            })
            .await;
        }));
        self.load_remote_spaces(session, generation);
        self.save_federation();
        self.record_peer(&origin, true);
    }

    fn record_peer(&self, origin: &Url, connected: bool) {
        let (Some(primary), Some(peer)) = (
            self.session.clone(),
            self.federation.peers.get(origin.as_str()),
        ) else {
            return;
        };
        let remote = peer.session.clone();
        let real_home = self.social_session().cloned();
        let entry = RegistryEntry {
            origin: origin.clone(),
            username: peer.username.clone(),
            label: peer.label.clone(),
            user_id: remote
                .as_ref()
                .map_or_else(String::new, |session| session.user.id.clone()),
            connected,
        };
        let writer = Arc::clone(&self.federation.registry_writer);
        let api = self.api.clone();
        self.launch(async move {
            let _guard = writer.lock().await;
            let _ = api.save_registry_entry(&primary, &entry).await;
            if connected
                && let (Some(home), Some(remote)) = (real_home, remote)
                && same_federated_account(&home, &remote)
            {
                let _ = api.remember_topology(&home, &remote).await;
            }
            AppUpdate::Federation(Update::RegistrySynced)
        });
    }

    fn load_remote_spaces(&self, session: Session, generation: u64) {
        let api = self.api.clone();
        self.launch(async move {
            let result = api.spaces(&session).await;
            AppUpdate::Federation(Update::Spaces {
                origin: session.origin,
                generation,
                result,
            })
        });
    }

    fn drop_remote_views(&mut self, origin: &Url) {
        let owns = |id: &str| scoped_parts(id).is_some_and(|(source, _)| source == origin.as_str());
        if self.voice_channel.as_deref().is_some_and(owns)
            || self.dm_call.dm_channel_id().is_some_and(owns)
        {
            self.leave_voice();
            self.drop_dm_call();
        }
        self.spaces.retain(|space| !owns(&space.id));
        self.voice_roster.remove_origin(Some(origin));
        self.unread_counts.retain(|channel, _| !owns(channel));
        self.requested_reads.retain(|channel, _| !owns(channel));
        self.updated_profiles.retain(|user, _| !owns(user));
        self.activities
            .retain(|key, _| scoped_parts(key).is_none_or(|(server, _)| server != origin.as_str()));
        self.notifications.drop_origin(origin);
        self.direct.remove_origin(origin);
        if self.selected_space.as_deref().is_some_and(owns) {
            self.selected_space = None;
            self.channels.clear();
            self.space_details = None;
            self.loading_channels = false;
            self.loading_space_details = false;
            self.space_selection += 1;
            if self.chat_kind == ChatKind::Channel {
                self.switch_channel(None, ChatKind::Channel);
            }
        }
        if self.selected_channel.as_deref().is_some_and(owns) {
            self.switch_channel(None, self.chat_kind);
        }
    }

    fn disconnect_remote(&mut self, address: &str) {
        let Ok(origin) = normalize_address(address) else {
            return;
        };
        self.drop_remote_views(&origin);
        if let Some(peer) = self.federation.peers.get_mut(address) {
            peer.close();
            peer.enabled = false;
            peer.error = None;
        }
        self.record_peer(&origin, false);
        self.save_federation();
    }

    pub(crate) fn apply_federation(&mut self, update: Update) {
        match update {
            Update::Known(Ok(instances)) => {
                for entry in instances {
                    let peer = self
                        .federation
                        .peers
                        .entry(entry.origin.clone())
                        .or_default();
                    if peer.label.is_empty() {
                        peer.label = entry.label.unwrap_or(entry.origin);
                    }
                    if peer.username.is_empty() {
                        peer.username = entry.username.unwrap_or_default();
                    }
                }
            }
            Update::Known(Err(_)) => {}
            Update::Connected(result) => {
                self.federation.pending = false;
                match result {
                    Ok(session) => {
                        self.federation.address.clear();
                        self.federation.username.clear();
                        self.federation.explicit_login = false;
                        self.attach_remote(session);
                    }
                    Err(error) => {
                        if let ApiError::RemotePasswordRequired(username) = &error {
                            self.federation.explicit_login = true;
                            self.federation.username.clone_from(username);
                        }
                        self.federation.error = Some(error.to_string());
                    }
                }
            }
            Update::Resumed {
                origin,
                generation,
                result,
            } => {
                let Some(peer) = self
                    .federation
                    .peers
                    .get_mut(&origin)
                    .filter(|peer| peer.generation == generation && peer.enabled)
                else {
                    return;
                };
                match result {
                    Ok(session) => self.attach_remote(session),
                    Err(error) => {
                        if matches!(
                            error,
                            ApiError::Rejected {
                                status: 401 | 403,
                                ..
                            }
                        ) {
                            peer.token = None;
                        }
                        peer.error = Some(error.to_string());
                        self.save_federation();
                    }
                }
            }
            Update::Spaces {
                origin,
                generation,
                result,
            } => self.apply_remote_spaces(&origin, generation, result),
            Update::NotificationSettings {
                origin,
                generation,
                result,
            } => {
                if self.remote_current(&origin, generation)
                    && let Ok(list) = result
                {
                    for setting in list.settings {
                        self.notifications.receive(setting.scoped(Some(&origin)));
                    }
                }
            }
            Update::Socket {
                origin,
                generation,
                event,
            } => self.apply_remote_socket(&origin, generation, *event),
            Update::RegistrySynced => {}
        }
    }

    fn apply_remote_spaces(
        &mut self,
        origin: &Url,
        generation: u64,
        result: Result<Vec<Space>, ApiError>,
    ) {
        if !self.remote_current(origin, generation) {
            return;
        }
        if let Ok(spaces) = result {
            self.spaces.retain(|space| {
                !scoped_parts(&space.id).is_some_and(|(source, _)| source == origin.as_str())
            });
            self.spaces.extend(spaces.into_iter().map(|mut space| {
                space.id = scoped_id(origin, &space.id);
                space
            }));
            if self.selected_space.is_none()
                && self.chat_kind == ChatKind::Channel
                && let Some(space) = self.spaces.first()
            {
                self.load_channels(space.id.clone());
            }
        }
    }

    fn remote_current(&self, origin: &Url, generation: u64) -> bool {
        self.federation
            .peers
            .get(origin.as_str())
            .is_some_and(|peer| peer.session.is_some() && peer.generation == generation)
    }

    fn apply_remote_socket(&mut self, origin: &Url, generation: u64, event: socket::Event) {
        if !self.remote_current(origin, generation) {
            return;
        }
        let peer = self
            .federation
            .peers
            .get_mut(origin.as_str())
            .expect("validated remote peer");
        match event {
            socket::Event::Ready {
                layout: _,
                commands,
                reads,
                unread,
                activities,
                voice,
                spaces,
            } => {
                peer.calls = Some(commands);
                peer.reads = Some(reads);
                peer.error = None;
                if let Some(session) = peer.session.clone() {
                    self.load_remote_spaces(session.clone(), generation);
                    let api = self.api.clone();
                    self.launch(async move {
                        let result = async {
                            read_json(api.authorized(
                                &session,
                                Method::GET,
                                ["api", "users", "@me", "notification-settings"],
                            )?)
                            .await
                        }
                        .await;
                        AppUpdate::Federation(Update::NotificationSettings {
                            origin: session.origin,
                            generation,
                            result,
                        })
                    });
                }
                self.merge_socket_ready(Some(origin), unread, voice, spaces, activities);
                if self.chat_kind == ChatKind::Direct || self.direct.has_loaded() {
                    self.load_direct_channels();
                }
                if self.chat_kind == ChatKind::Direct {
                    self.load_social();
                }
                self.sync_voice();
            }
            socket::Event::Reconnecting => {
                peer.calls = None;
                peer.reads = None;
                self.voice_roster.remove_origin(Some(origin));
                if self
                    .dm_call
                    .dm_channel_id()
                    .and_then(scoped_parts)
                    .is_some_and(|(source, _)| source == origin.as_str())
                {
                    self.drop_dm_call();
                }
                if self
                    .voice_channel
                    .as_deref()
                    .and_then(scoped_parts)
                    .is_some_and(|(source, _)| source == origin.as_str())
                {
                    self.stop_screen_share();
                    self.camera.stop();
                    self.sync_voice();
                }
            }
            socket::Event::AuthenticationFailed => {
                peer.token = None;
                peer.close();
                peer.error = Some("Сессия истекла. Войдите снова.".into());
                self.drop_remote_views(origin);
                self.save_federation();
            }
            event => self.apply_scoped_event(Some(origin), event),
        }
    }
}

pub(crate) fn show(ctx: &egui::Context, app: &mut App) {
    if !app.federation.open {
        return;
    }
    let mut open = true;
    egui::Window::new(t("federation.connections.title"))
        .open(&mut open)
        .resizable(true)
        .default_width(430.0)
        .show(ctx, |ui| {
            connections(ui, app);
        });
    app.federation.open = open;
    if !open {
        app.federation.password.zeroize();
    }
}

pub(crate) fn clear_password(app: &mut App) {
    app.federation.password.zeroize();
}

pub(crate) fn connections(ui: &mut egui::Ui, app: &mut App) {
    if let Some(session) = &app.session {
        ui.label(egui::RichText::new(t("federation.connections.home.title")).strong());
        ui.label(session.origin.as_str());
        ui.separator();
    }
    enum Action {
        Connect,
        Resume(String),
        Disconnect(String),
        Form(String),
    }
    let mut action = None;
    let state = &mut app.federation;
    egui::ScrollArea::vertical()
        .max_height(240.0)
        .show(ui, |ui| {
            for (origin, peer) in &state.peers {
                ui.group(|ui| {
                    ui.label(egui::RichText::new(&peer.label).strong())
                        .on_hover_text(origin);
                    if !peer.username.is_empty() {
                        ui.label(&peer.username);
                    }
                    if let Some(error) = &peer.error {
                        ui.colored_label(crate::ui::DANGER, error);
                    }
                    ui.horizontal(|ui| {
                        if peer.session.is_some() {
                            ui.label(if peer.reads.is_some() {
                                "Подключён"
                            } else {
                                "Соединение…"
                            });
                            if ui.button(t("voice.moderation.disconnect")).clicked() {
                                action = Some(Action::Disconnect(origin.clone()));
                            }
                        } else if peer.token.is_some() && ui.button("Подключить").clicked()
                        {
                            action = Some(Action::Resume(origin.clone()));
                        }
                        if peer.session.is_none()
                            && ui
                                .button(t("federation.connections.row.reauthenticate"))
                                .clicked()
                        {
                            action = Some(Action::Form(origin.clone()));
                        }
                    });
                });
            }
        });
    ui.separator();
    ui.add_enabled_ui(!state.pending, |ui| {
        ui.add(egui::TextEdit::singleline(&mut state.address).hint_text("Адрес сервера Backspace"));
        if ui
            .checkbox(
                &mut state.explicit_login,
                "Войти с учётной записью этого сервера",
            )
            .changed()
        {
            state.password.zeroize();
        }
        if state.explicit_login {
            ui.add(
                egui::TextEdit::singleline(&mut state.username)
                    .hint_text(t("common.labels.username")),
            );
        }
        ui.add(
            egui::TextEdit::singleline(&mut state.password)
                .password(true)
                .hint_text(if state.explicit_login {
                    "Пароль этого сервера"
                } else {
                    "Пароль домашнего сервера"
                }),
        );
        let valid = !state.address.trim().is_empty()
            && !state.password.is_empty()
            && (!state.explicit_login || !state.username.trim().is_empty());
        if ui
            .add_enabled(valid, egui::Button::new("Подключить сервер"))
            .clicked()
        {
            action = Some(Action::Connect);
        }
    });
    if state.pending {
        ui.spinner();
    }
    if let Some(error) = &state.error {
        ui.colored_label(crate::ui::DANGER, error);
    }
    match action {
        Some(Action::Connect) => app.connect_remote(),
        Some(Action::Resume(origin)) => app.resume_remote(&origin),
        Some(Action::Disconnect(origin)) => app.disconnect_remote(&origin),
        Some(Action::Form(origin)) => app.remote_form(&origin),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_ids_are_unique_per_origin_and_cannot_cross_the_credential_boundary() {
        let home = normalize_address("https://home.example").unwrap();
        let remote = normalize_address("https://remote.example").unwrap();
        let home_id = scoped_id(&home, "1234");
        let remote_id = scoped_id(&remote, "1234");
        assert_ne!(home_id, remote_id);
        assert_eq!(check_route(&remote, &remote_id).unwrap(), "1234");
        assert!(matches!(
            check_route(&home, &remote_id),
            Err(ApiError::WrongOrigin)
        ));
        assert_eq!(check_route(&home, "1234").unwrap(), "1234");
    }

    #[test]
    fn identity_uses_bare_server_hostname_but_entity_routes_use_full_origin() {
        let local: User = serde_json::from_value(json!({"id":"1","username":"Alice"})).unwrap();
        let replica: User = serde_json::from_value(json!({
            "id":"99","username":"Alice@home.example","homeInstance":"home.example","homeUserId":"1"
        }))
        .unwrap();
        let home = normalize_address("https://home.example:8443").unwrap();
        let remote = normalize_address("https://other.example").unwrap();
        assert_eq!(
            person_identity(&local, &home),
            person_identity(&replica, &remote)
        );
        assert_ne!(scoped_id(&home, "1"), scoped_id(&remote, "1"));
    }

    fn fixture_login(prefix: &str) -> App {
        use crate::server_smoke::{required_env, wait_for};
        let mut app = App::new(&egui::Context::default()).unwrap();
        let server_prefix = if prefix == "REMOTE_" { prefix } else { "" };
        app.server = required_env(&format!("BACKSPACE_NATIVE_TEST_{server_prefix}ORIGIN"));
        let origin = normalize_address(&app.server).unwrap();
        assert_eq!(origin.scheme(), "http");
        assert!(matches!(origin.host_str(), Some("127.0.0.1" | "localhost")));
        app.username = required_env(&format!("BACKSPACE_NATIVE_TEST_{prefix}USERNAME"));
        app.password = required_env(&format!("BACKSPACE_NATIVE_TEST_{prefix}PASSWORD"));
        app.login();
        wait_for(
            &mut app,
            &mut Default::default(),
            "fixture login",
            |app, _| app.socket_ready,
        );
        app
    }

    #[test]
    #[ignore = "requires two isolated Backspace fixtures; pass --federation"]
    fn isolated_server_native_federation_round_trip() {
        use crate::server_smoke::{required_env, wait_for};
        let mut home = fixture_login("");
        let mut remote = fixture_login("REMOTE_");
        let target = remote.session.as_ref().unwrap().origin.clone();
        let peer_space = required_env("BACKSPACE_NATIVE_TEST_REMOTE_SPACE");
        let peer_chat = required_env("BACKSPACE_NATIVE_TEST_REMOTE_CHANNEL");
        let invite = required_env("BACKSPACE_NATIVE_TEST_REMOTE_INVITE");
        let scoped_space = home.space_key(&target, &peer_space);
        let scoped_chat = home.channel_key(&target, &peer_chat);
        let mut home_events = Default::default();
        let mut remote_events = Default::default();
        home.federation.address = target.to_string();
        home.federation.password = required_env("BACKSPACE_NATIVE_TEST_PASSWORD");
        home.connect_remote();
        wait_for(
            &mut home,
            &mut home_events,
            "authenticated peer",
            |app, _| app.chat_socket_for(&scoped_chat).is_some() || app.federation.error.is_some(),
        );
        assert!(
            home.federation.error.is_none(),
            "{:?}",
            home.federation.error
        );
        let home_actor = home.session.as_ref().unwrap().clone();
        let peer = home.session_for_origin(&target).unwrap().clone();
        assert_eq!(
            peer.user.home_user_id.as_deref(),
            Some(home_actor.user.id.as_str())
        );
        assert_ne!(peer.token, home_actor.token);
        crate::people::check_discovery(&mut home, remote.session.as_ref().unwrap());
        let issued = home
            .runtime
            .block_on(home.api.federation_credential(&home_actor, &target, false))
            .unwrap();
        assert!(issued.provisioned);
        assert_ne!(
            issued.secret,
            required_env("BACKSPACE_NATIVE_TEST_PASSWORD")
        );
        home.runtime
            .block_on(crate::api::checked_response(
                home.api
                    .authorized(&peer, Method::POST, ["api", "spaces", "join"])
                    .unwrap()
                    .json(&json!({"inviteCode": invite})),
            ))
            .unwrap();
        let generation = home
            .federation
            .peers
            .get(target.as_str())
            .unwrap()
            .generation;
        home.load_remote_spaces(peer, generation);
        wait_for(&mut home, &mut home_events, "peer spaces", |app, _| {
            app.spaces.iter().any(|space| space.id == scoped_space)
        });
        home.select_space(scoped_space.clone());
        wait_for(
            &mut home,
            &mut home_events,
            "peer space history",
            |app, _| app.selected_channel.as_deref() == Some(&scoped_chat) && !app.loading_messages,
        );
        remote.select_space(peer_space);
        wait_for(
            &mut remote,
            &mut remote_events,
            "peer actor ready",
            |app, _| app.selected_channel.as_deref() == Some(&peer_chat) && !app.loading_messages,
        );
        remote.send_chat_text("Сообщение на связанном сервере".into(), false);
        wait_for(
            &mut home,
            &mut home_events,
            "live peer message",
            |app, _| {
                app.messages.iter().any(|message| {
                    message.content == "Сообщение на связанном сервере"
                        && message.channel_id == scoped_chat
                })
            },
        );
        home.send_chat_text("Ответ со связанного аккаунта".into(), false);
        wait_for(&mut remote, &mut remote_events, "peer reply", |app, _| {
            app.messages.iter().any(|message| {
                message.content == "Ответ со связанного аккаунта" && message.channel_id == peer_chat
            })
        });
        home.disconnect_remote(target.as_str());
        assert!(home.session_for_origin(&target).is_none());
        assert!(home.spaces.iter().all(|space| space.id != scoped_space));
        assert!(home.socket_ready);

        // These actions work through the existing home-to-home relay even
        // while the extra client connection is disabled.
        let mut relay = fixture_login("PEER_");
        let relay_actor = relay.session.as_ref().unwrap().user.clone();
        let mut relay_events = Default::default();
        relay.show_direct();
        remote.show_direct();
        let recipient = remote.session.as_ref().unwrap().user.clone();
        relay.change_social(crate::social::Change::Send(format!(
            "{}@{}",
            recipient.username,
            target.host_str().expect("peer fixture hostname")
        )));
        wait_for(
            &mut relay,
            &mut relay_events,
            "federated friend request sent",
            |app, _| app.direct.social.notice.is_some() || app.direct.social.error.is_some(),
        );
        assert!(
            relay.direct.social.error.is_none(),
            "{:?}",
            relay.direct.social.error
        );
        wait_for(
            &mut remote,
            &mut remote_events,
            "relayed friend request",
            |app, _| {
                app.direct.social.list.requests.iter().any(|request| {
                    request.user.as_ref().is_some_and(|user| {
                        user.home_user_id.as_deref() == Some(relay_actor.id.as_str())
                    })
                })
            },
        );
        let request = remote
            .direct
            .social
            .list
            .requests
            .iter()
            .find(|request| {
                request
                    .user
                    .as_ref()
                    .and_then(|user| user.home_user_id.as_deref())
                    == Some(relay_actor.id.as_str())
            })
            .expect("relayed friend request");
        remote.change_social(crate::social::Change::Respond {
            id: request.id.clone(),
            accept: true,
        });
        wait_for(
            &mut relay,
            &mut relay_events,
            "federated friend acceptance",
            |app, _| {
                app.direct
                    .social
                    .list
                    .friends
                    .iter()
                    .any(|friend| friend.home_user_id.as_deref() == Some(recipient.id.as_str()))
            },
        );
        let friend_id = relay
            .direct
            .social
            .list
            .friends
            .iter()
            .find(|friend| friend.home_user_id.as_deref() == Some(recipient.id.as_str()))
            .expect("remote friend")
            .id
            .clone();
        relay.open_direct_chat(friend_id);
        wait_for(
            &mut relay,
            &mut relay_events,
            "open federated direct message",
            |app, _| app.selected_channel.is_some() && !app.loading_messages,
        );
        relay.send_chat_text("Федеративное личное сообщение".into(), false);
        wait_for(
            &mut remote,
            &mut remote_events,
            "relayed direct message",
            |app, _| {
                app.direct.channels.iter().any(|channel| {
                    channel.last_message.as_ref().is_some_and(|message| {
                        message.display_content() == "Федеративное личное сообщение"
                    })
                })
            },
        );
        if required_env("BACKSPACE_NATIVE_TEST_REMOTE_AUDIO") == "1" {
            relay.start_dm_call();
            wait_for(
                &mut remote,
                &mut remote_events,
                "relayed incoming call",
                |app, _| matches!(app.dm_call, dm_call::State::Incoming { .. }),
            );
            remote.accept_dm_call();
            let active = |app: &App, _: &std::collections::HashSet<String>| {
                matches!(app.dm_call, dm_call::State::Active { .. })
            };
            wait_for(
                &mut remote,
                &mut remote_events,
                "remote LiveKit connection",
                active,
            );
            wait_for(
                &mut relay,
                &mut relay_events,
                "home LiveKit connection",
                active,
            );
            remote.leave_voice();
            wait_for(&mut relay, &mut relay_events, "relayed hangup", |app, _| {
                app.dm_call == dm_call::State::Idle
            });
        }

        home.resume_remote(target.as_str());
        wait_for(
            &mut home,
            &mut home_events,
            "peer token resume",
            |app, _| app.chat_socket_for(&scoped_chat).is_some(),
        );
    }
}
