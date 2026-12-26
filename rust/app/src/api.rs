use std::time::Duration;

use reqwest::{Client, Method, RequestBuilder, Response, redirect::Policy};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::json;
use url::Url;

pub(crate) const HISTORY_LIMIT: u32 = 50;
const INSTANCE_INFO_LIMIT: usize = 64 * 1024;

#[derive(Clone)]
pub struct Api {
    discovery: Client,
    requests: Client,
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Укажите адрес сервера Backspace в формате HTTP или HTTPS")]
    InvalidAddress,
    #[error("Сервер не вернул информацию об экземпляре Backspace")]
    InvalidInstance,
    #[error("Сервер перенаправил запрос на другой адрес")]
    UnexpectedRedirect,
    #[error("Запрос относится к другому серверу Backspace")]
    WrongOrigin,
    #[error("Для подключения войдите на домашнем сервере {0}")]
    FederationHomeRequired(String),
    #[error("Домашний сервер отклонил пароль")]
    InvalidHomePassword,
    #[error("Сервер не принял выданный пароль для {0}. Используйте пароль этого сервера.")]
    RemotePasswordRequired(String),
    #[error("Ответ сервера превысил допустимый размер")]
    ResponseTooLarge,
    #[error("Сервер вернул некорректный адрес голосовой связи LiveKit")]
    InvalidVoiceEndpoint,
    #[error("Сервер вернул пустой голосовой токен")]
    EmptyVoiceToken,
    #[error("Ошибка соединения с сервером: {0}")]
    Network(#[from] reqwest::Error),
    #[error("Ошибка Backspace (HTTP {status}, {code})")]
    Rejected { status: u16, code: String },
}

// Authentication tokens are never formatted for logs.
#[derive(Clone)]
pub struct Session {
    pub origin: Url,
    pub token: String,
    pub user: User,
}

pub struct VoiceToken {
    pub url: Url,
    pub token: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub avatar: Option<String>,
    pub banner: Option<String>,
    pub accent_color: Option<String>,
    pub discoverable: Option<bool>,
    pub show_activity: Option<bool>,
    pub avatar_color: Option<String>,
    pub home_instance: Option<String>,
    pub home_user_id: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) bio: Option<String>,
    pub(crate) custom_status: Option<String>,
    #[serde(default)]
    pub(crate) mutual_friend_count: usize,
    #[serde(default)]
    pub(crate) mutual_space_count: usize,
    #[serde(default)]
    pub(crate) is_admin: bool,
    #[serde(default)]
    pub(crate) federation_home_orphaned: bool,
    #[serde(skip)]
    pub(crate) delivered_by: Option<Url>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Space {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub banner: Option<String>,
    #[serde(default)]
    pub directory_listed: bool,
    pub avatar_color: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub category_id: Option<String>,
    pub topic: Option<String>,
    pub my_permissions: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub channel_id: String,
    #[serde(default, deserialize_with = "nullable_content")]
    pub content: String,
    pub user_id: String,
    pub user: Option<User>,
    pub created_at: i64,
    #[serde(default, rename = "type")]
    pub(crate) kind: crate::message_actions::MessageKind,
    pub(crate) edited_at: Option<i64>,
    pub(crate) reply_to_id: Option<String>,
    pub(crate) reply_to: Option<crate::message_actions::ReplyPreview>,
    #[serde(default)]
    pub(crate) reactions: Vec<crate::message_actions::Reaction>,
    #[serde(default)]
    pub(crate) attachments: Vec<Attachment>,
    #[serde(default)]
    pub(crate) embeds: Vec<crate::chat_embeds::Embed>,
    #[serde(default)]
    pub(crate) mention_everyone: bool,
    #[serde(default)]
    pub(crate) mention_role_ids: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Attachment {
    pub(crate) filename: Option<String>,
    pub(crate) mimetype: Option<String>,
    pub(crate) original_name: Option<String>,
    pub(crate) size: Option<u64>,
    pub(crate) thumbnail_filename: Option<String>,
}

fn nullable_content<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Option::<String>::deserialize(deserializer).map(Option::unwrap_or_default)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InstanceInfo {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) source_code_url: Option<String>,
    #[serde(default)]
    pub(crate) support_card_enabled: bool,
}

#[derive(Deserialize)]
struct LoginResponse {
    token: String,
    user: User,
}

#[derive(Deserialize)]
struct VoiceTokenResponse {
    url: String,
    token: String,
}

#[derive(Deserialize)]
struct ErrorResponse {
    code: String,
}

impl Api {
    pub(crate) async fn media_bytes(&self, url: Url) -> Result<Vec<u8>, ApiError> {
        let response = checked_response(self.requests.get(url)).await?;
        limited_body(response, 16 * 1024 * 1024).await
    }

    pub(crate) async fn gif_search(
        &self,
        session: &Session,
        query: &str,
        position: &str,
        limit: u16,
    ) -> Result<crate::gifs::Page, ApiError> {
        let route = if query.is_empty() {
            "trending"
        } else {
            "search"
        };
        let limit = limit.to_string();
        read_json(
            self.authorized(session, Method::GET, ["api", "gif", route])?
                .query(&[("q", query), ("pos", position), ("limit", limit.as_str())]),
        )
        .await
    }

    pub(crate) async fn gif_enabled(&self, session: &Session) -> Result<bool, ApiError> {
        #[derive(Deserialize)]
        struct Availability {
            enabled: bool,
        }
        let availability: Availability =
            read_json(self.authorized(session, Method::GET, ["api", "gif", "enabled"])?).await?;
        Ok(availability.enabled)
    }

    pub(crate) async fn update_topic(
        &self,
        session: &Session,
        channel: &str,
        topic: Option<&str>,
    ) -> Result<Channel, ApiError> {
        read_json(
            self.authorized(session, Method::PATCH, ["api", "channels", channel])?
                .json(&json!({ "topic": topic })),
        )
        .await
    }

    pub(crate) async fn profile_image(&self, url: Url) -> Result<Vec<u8>, ApiError> {
        let response = checked_response(self.requests.get(url)).await?;
        limited_body(response, 4 * 1024 * 1024).await
    }

    pub fn new() -> Result<Self, ApiError> {
        let client = || {
            Client::builder()
                .connect_timeout(Duration::from_secs(8))
                .timeout(Duration::from_secs(20))
                .user_agent(concat!("Backspace-Native/", env!("CARGO_PKG_VERSION")))
        };
        let discovery = client()
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() < 5
                    && attempt
                        .previous()
                        .last()
                        .is_some_and(|from| allows_discovery_redirect(from, attempt.url()))
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()?;
        let requests = client().redirect(Policy::none()).build()?;
        Ok(Self {
            discovery,
            requests,
        })
    }

    pub(crate) async fn instance_info(&self, origin: &Url) -> Result<InstanceInfo, ApiError> {
        let url = endpoint(origin, ["api", "instance", "info"])?;
        let response = checked_response(self.requests.get(url)).await?;
        let body = limited_body(response, INSTANCE_INFO_LIMIT).await?;
        serde_json::from_slice(&body).map_err(|_| ApiError::InvalidInstance)
    }

    pub(crate) async fn verify_instance(&self, address: &str) -> Result<Url, ApiError> {
        let origin = normalize_address(address)?;
        let url = endpoint(&origin, ["api", "instance", "info"])?;
        let response = checked_response(self.discovery.get(url)).await?;
        let origin = origin_only(response.url())?;
        let body = limited_body(response, INSTANCE_INFO_LIMIT).await?;
        let info: InstanceInfo =
            serde_json::from_slice(&body).map_err(|_| ApiError::InvalidInstance)?;
        if info.name.trim().is_empty() || info.version.trim().is_empty() {
            return Err(ApiError::InvalidInstance);
        }
        Ok(origin)
    }

    pub async fn login(
        &self,
        address: &str,
        username: &str,
        password: &str,
    ) -> Result<Session, ApiError> {
        self.authenticate(
            address,
            "login",
            json!({ "username": username, "password": password }),
        )
        .await
    }

    pub(crate) async fn register(
        &self,
        address: &str,
        username: &str,
        password: &str,
        invite: Option<&str>,
    ) -> Result<Session, ApiError> {
        let mut body = json!({ "username": username, "password": password });
        if let Some(invite) = invite {
            body["inviteToken"] = json!(invite);
        }
        self.authenticate(address, "register", body).await
    }

    async fn authenticate(
        &self,
        address: &str,
        method: &str,
        body: serde_json::Value,
    ) -> Result<Session, ApiError> {
        let origin = self.verify_instance(address).await?;
        self.authenticate_at(origin, method, body).await
    }

    pub(crate) async fn authenticate_at(
        &self,
        origin: Url,
        method: &str,
        body: serde_json::Value,
    ) -> Result<Session, ApiError> {
        let mut response: LoginResponse = read_json(
            self.requests
                .post(endpoint(&origin, ["api", "auth", method])?)
                .json(&body),
        )
        .await?;
        response.user.delivered_by = Some(origin.clone());
        Ok(Session {
            origin,
            token: response.token,
            user: response.user,
        })
    }

    pub async fn spaces(&self, session: &Session) -> Result<Vec<Space>, ApiError> {
        read_json(self.authorized(session, Method::GET, ["api", "spaces"])?).await
    }

    pub(crate) async fn restore_session(
        &self,
        saved: crate::profile::SavedSession,
    ) -> Result<Session, ApiError> {
        let origin = normalize_address(&saved.origin)?;
        if origin.as_str() != saved.origin || saved.token.is_empty() {
            return Err(ApiError::InvalidAddress);
        }
        let mut user: User = read_json(
            self.requests
                .get(endpoint(&origin, ["api", "users", "@me"])?)
                .bearer_auth(&saved.token),
        )
        .await?;
        user.delivered_by = Some(origin.clone());
        Ok(Session {
            origin,
            user,
            token: saved.token.clone(),
        })
    }

    pub async fn channels(
        &self,
        session: &Session,
        space_id: &str,
    ) -> Result<Vec<Channel>, ApiError> {
        read_json(self.authorized(
            session,
            Method::GET,
            ["api", "spaces", space_id, "channels"],
        )?)
        .await
    }

    pub async fn messages(
        &self,
        session: &Session,
        channel_id: &str,
        before: Option<&str>,
    ) -> Result<Vec<ChatMessage>, ApiError> {
        let mut request = self
            .authorized(
                session,
                Method::GET,
                ["api", "channels", channel_id, "messages"],
            )?
            .query(&[("limit", HISTORY_LIMIT)]);
        if let Some(cursor) = before.filter(|cursor| !cursor.is_empty()) {
            request = request.query(&[("before", cursor)]);
        }
        read_json(request).await
    }

    pub async fn send(
        &self,
        session: &Session,
        channel_id: &str,
        outgoing: crate::message_actions::Outgoing<'_>,
    ) -> Result<ChatMessage, ApiError> {
        read_json(
            self.authorized(
                session,
                Method::POST,
                ["api", "channels", channel_id, "messages"],
            )?
            .json(&outgoing),
        )
        .await
    }

    pub async fn voice_token(
        &self,
        session: &Session,
        channel_id: &str,
    ) -> Result<VoiceToken, ApiError> {
        self.request_voice_token(
            session,
            json!({ "channelId": crate::federation::check_route(&session.origin, channel_id)? }),
        )
        .await
    }

    pub(crate) async fn request_voice_token(
        &self,
        session: &Session,
        request: serde_json::Value,
    ) -> Result<VoiceToken, ApiError> {
        let grant: VoiceTokenResponse = read_json(
            self.authorized(session, Method::POST, ["api", "livekit", "token"])?
                .json(&request),
        )
        .await?;
        if grant.token.trim().is_empty() {
            return Err(ApiError::EmptyVoiceToken);
        }
        Ok(VoiceToken {
            url: voice_endpoint(&grant.url)?,
            token: grant.token,
        })
    }

    pub(crate) fn authorized<'a>(
        &self,
        session: &Session,
        method: Method,
        segments: impl IntoIterator<Item = &'a str>,
    ) -> Result<RequestBuilder, ApiError> {
        let segments = segments
            .into_iter()
            .map(|segment| crate::federation::check_route(&session.origin, segment))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self
            .requests
            .request(method, endpoint(&session.origin, segments)?)
            .bearer_auth(&session.token))
    }
}

pub(crate) fn normalize_address(address: &str) -> Result<Url, ApiError> {
    let address = address.trim();
    let url = if address.contains("://") {
        Url::parse(address)
    } else {
        Url::parse(&format!("https://{address}"))
    }
    .map_err(|_| ApiError::InvalidAddress)?;
    origin_only(&url)
}

fn valid_address(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

pub(crate) fn voice_endpoint(address: &str) -> Result<Url, ApiError> {
    let mut url = Url::parse(address.trim()).map_err(|_| ApiError::InvalidVoiceEndpoint)?;
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(ApiError::InvalidVoiceEndpoint);
    }
    // Backspace installations also use HTTP(S) locators for the LiveKit proxy.
    let scheme = match url.scheme() {
        "ws" | "http" => "ws",
        "wss" | "https" => "wss",
        _ => return Err(ApiError::InvalidVoiceEndpoint),
    };
    url.set_scheme(scheme)
        .map_err(|()| ApiError::InvalidVoiceEndpoint)?;
    Ok(url)
}

fn origin_only(url: &Url) -> Result<Url, ApiError> {
    if !valid_address(url) {
        return Err(ApiError::InvalidAddress);
    }
    Url::parse(&url.origin().ascii_serialization()).map_err(|_| ApiError::InvalidAddress)
}

fn allows_discovery_redirect(from: &Url, to: &Url) -> bool {
    valid_address(to)
        && (from.origin() == to.origin()
            || (from.scheme() == "http"
                && to.scheme() == "https"
                && from.host() == to.host()
                && from.port() == to.port()))
}

fn endpoint<'a>(
    origin: &Url,
    segments: impl IntoIterator<Item = &'a str>,
) -> Result<Url, ApiError> {
    let mut url = origin.clone();
    url.path_segments_mut()
        .map_err(|()| ApiError::InvalidAddress)?
        .clear()
        .extend(segments);
    Ok(url)
}

pub(crate) async fn limited_body(
    mut response: Response,
    limit: usize,
) -> Result<Vec<u8>, ApiError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > limit - bytes.len() {
            return Err(ApiError::ResponseTooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) async fn checked_response(request: RequestBuilder) -> Result<Response, ApiError> {
    let response = request
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if status.is_redirection() {
        return Err(ApiError::UnexpectedRedirect);
    }
    let code = limited_body(response, INSTANCE_INFO_LIMIT)
        .await
        .ok()
        .and_then(|body| serde_json::from_slice::<ErrorResponse>(&body).ok())
        .map(|error| error.code)
        .filter(|code| {
            !code.is_empty()
                && code.len() <= 64
                && code
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
        .unwrap_or_else(|| "request_failed".to_owned());
    Err(ApiError::Rejected {
        status: status.as_u16(),
        code,
    })
}

pub(crate) async fn read_json<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, ApiError> {
    Ok(checked_response(request).await?.json().await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_to_a_credential_free_origin() {
        let url = normalize_address("  example.test/spaces?mode=desktop#main  ").unwrap();
        assert_eq!(url.as_str(), "https://example.test/");
        assert!(normalize_address("https://username:password@example.test").is_err());
        assert!(normalize_address("file:///C:/Backspace").is_err());
    }

    #[test]
    fn discovery_accepts_same_host_https_upgrade_only() {
        let entry = Url::parse("http://example.test/api/instance/info").unwrap();
        let secure = Url::parse("https://example.test/api/instance/info").unwrap();
        let remote = Url::parse("https://other.test/api/instance/info").unwrap();
        let port_mismatch = Url::parse("https://example.test:8443/api/instance/info").unwrap();
        assert!(allows_discovery_redirect(&entry, &secure));
        assert!(!allows_discovery_redirect(&entry, &remote));
        assert!(!allows_discovery_redirect(&secure, &entry));
        assert!(!allows_discovery_redirect(&entry, &port_mismatch));
    }

    #[test]
    fn livekit_keeps_the_configured_signaling_host_and_path() {
        for (input, expected) in [
            ("ws://127.0.0.1:7880", "ws://127.0.0.1:7880/"),
            (
                "wss://voice.example.test/livekit?region=europe",
                "wss://voice.example.test/livekit?region=europe",
            ),
            (
                "https://example.test:8443/livekit",
                "wss://example.test:8443/livekit",
            ),
        ] {
            assert_eq!(voice_endpoint(input).unwrap().as_str(), expected);
        }
    }

    #[test]
    fn livekit_rejects_malformed_signaling_endpoints() {
        for input in [
            "",
            "/livekit",
            "file:///sound",
            "wss://user:password@voice.example.test/",
            "wss://voice.example.test/livekit#invalid",
        ] {
            assert!(matches!(
                voice_endpoint(input),
                Err(ApiError::InvalidVoiceEndpoint)
            ));
        }
    }

    #[test]
    fn channel_history_accepts_attachment_only_rows_and_numeric_timestamps() {
        let message: ChatMessage = serde_json::from_value(json!({
            "id": "936784945869786741",
            "channelId": "936784945869786740",
            "content": null,
            "userId": "936784945869786739",
            "user": { "id": "936784945869786739", "username": "guest", "displayName": null },
            "createdAt": 1784859008791_i64,
        }))
        .unwrap();
        assert_eq!(message.content, "");
        assert_eq!(message.created_at, 1784859008791);
    }
}
