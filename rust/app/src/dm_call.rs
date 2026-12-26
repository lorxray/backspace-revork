use serde::{Deserialize, Serialize};
use serde_json::json;
use url::Url;

use crate::{
    App, ChatKind,
    api::{Api, ApiError, Session, VoiceToken},
    federation::{person_identity, scoped_id, scoped_parts, wire_id},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub(crate) enum Command {
    #[serde(rename = "dm_call_start")]
    Start { dm_channel_id: String },
    #[serde(rename = "dm_call_accept")]
    Accept { dm_channel_id: String },
    #[serde(rename = "dm_call_reject")]
    Reject { dm_channel_id: String },
    #[serde(rename = "dm_call_end")]
    End { dm_channel_id: String },
    #[serde(rename = "dm_call_accept")]
    RelayAccept {
        dm_channel_id: Option<String>,
        federated_call_id: String,
    },
    #[serde(rename = "dm_call_reject")]
    RelayReject {
        dm_channel_id: Option<String>,
        federated_call_id: String,
    },
    #[serde(rename = "dm_call_end")]
    RelayEnd {
        dm_channel_id: Option<String>,
        federated_call_id: String,
    },
}

#[derive(Clone, Copy)]
enum Followup {
    Accept,
    Reject,
    End,
}

pub(crate) struct Relay {
    call_id: String,
    grant: Option<VoiceToken>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct MediaGrant {
    url: Url,
    token: String,
}

impl std::fmt::Debug for MediaGrant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("MediaGrant").finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum State {
    #[default]
    Idle,
    Incoming {
        dm_channel_id: String,
        caller_id: String,
        caller_name: String,
    },
    Outgoing {
        dm_channel_id: String,
    },
    Connecting {
        dm_channel_id: String,
    },
    Active {
        dm_channel_id: String,
    },
}

impl State {
    pub(crate) fn dm_channel_id(&self) -> Option<&str> {
        match self {
            Self::Idle => None,
            Self::Incoming { dm_channel_id, .. }
            | Self::Outgoing { dm_channel_id }
            | Self::Connecting { dm_channel_id }
            | Self::Active { dm_channel_id } => Some(dm_channel_id),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Identity {
    pub(crate) home_user_id: String,
    pub(crate) home_instance: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub(crate) enum Refusal {
    #[serde(rename = "dm_call_in_progress")]
    InProgress,
    #[serde(rename = "dm_call_not_found")]
    NotFound,
    #[serde(rename = "not_dm_member")]
    NotMember,
    #[serde(rename = "validation_failed")]
    Invalid,
}

impl Refusal {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::InProgress => "В этом диалоге уже идёт звонок.",
            Self::NotFound => "Этот звонок уже завершился.",
            Self::NotMember => "У вас больше нет доступа к этому диалогу.",
            Self::Invalid => "Сервер не принял запрос на звонок.",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Event {
    Incoming {
        dm_channel_id: String,
        caller_id: String,
        caller_name: String,
    },
    IncomingRelay {
        dm_channel_id: String,
        caller_id: String,
        caller_name: String,
        federated_call_id: String,
        media: MediaGrant,
    },
    Accepted {
        dm_channel_id: String,
        answered_by: Option<Identity>,
    },
    Rejected {
        dm_channel_id: String,
    },
    Ended {
        dm_channel_id: String,
    },
    Refused {
        dm_channel_id: String,
        code: Refusal,
    },
    Undeliverable {
        dm_channel_id: String,
        terminal: bool,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
enum WireEvent {
    #[serde(rename = "dm_call_incoming")]
    Incoming {
        dm_channel_id: Option<String>,
        federated_call_id: Option<String>,
        caller_id: String,
        caller_name: String,
        livekit_url: Option<String>,
        livekit_token: Option<String>,
    },
    #[serde(rename = "dm_call_accepted")]
    Accepted {
        dm_channel_id: Option<String>,
        federated_call_id: Option<String>,
        answered_by: Option<Identity>,
    },
    #[serde(rename = "dm_call_rejected")]
    Rejected {
        dm_channel_id: Option<String>,
        federated_call_id: Option<String>,
    },
    #[serde(rename = "dm_call_ended")]
    Ended {
        dm_channel_id: Option<String>,
        federated_call_id: Option<String>,
    },
    #[serde(rename = "dm_call_undeliverable")]
    Undeliverable {
        dm_channel_id: Option<String>,
        federated_call_id: Option<String>,
        terminal: bool,
    },
    #[serde(rename = "error")]
    Error {
        dm_channel_id: Option<String>,
        code: Refusal,
    },
}

fn local_channel(id: Option<String>) -> Option<String> {
    id.filter(|id| !id.trim().is_empty())
}

fn call_key(channel: Option<String>, relay: Option<String>) -> Option<String> {
    local_channel(channel).or_else(|| local_channel(relay).map(|id| format!("!{id}")))
}

impl Event {
    pub(crate) fn decode(text: &str) -> Option<Self> {
        let event = match serde_json::from_str(text).ok()? {
            WireEvent::Incoming {
                dm_channel_id,
                caller_id,
                caller_name,
                livekit_url: None,
                livekit_token: None,
                ..
            } => Self::Incoming {
                dm_channel_id: local_channel(dm_channel_id)?,
                caller_id,
                caller_name,
            },
            WireEvent::Incoming {
                dm_channel_id,
                federated_call_id,
                caller_id,
                caller_name,
                livekit_url: Some(url),
                livekit_token: Some(token),
            } if !token.trim().is_empty() => {
                let call = local_channel(federated_call_id)?;
                Self::IncomingRelay {
                    dm_channel_id: call_key(dm_channel_id, Some(call.clone()))?,
                    caller_id,
                    caller_name,
                    federated_call_id: call,
                    media: MediaGrant {
                        url: crate::api::voice_endpoint(&url).ok()?,
                        token,
                    },
                }
            }
            WireEvent::Incoming { .. } => return None,
            WireEvent::Accepted {
                dm_channel_id,
                federated_call_id,
                answered_by,
            } => Self::Accepted {
                dm_channel_id: call_key(dm_channel_id, federated_call_id)?,
                answered_by,
            },
            WireEvent::Rejected {
                dm_channel_id,
                federated_call_id,
            } => Self::Rejected {
                dm_channel_id: call_key(dm_channel_id, federated_call_id)?,
            },
            WireEvent::Ended {
                dm_channel_id,
                federated_call_id,
            } => Self::Ended {
                dm_channel_id: call_key(dm_channel_id, federated_call_id)?,
            },
            WireEvent::Undeliverable {
                dm_channel_id,
                federated_call_id,
                terminal,
            } => Self::Undeliverable {
                dm_channel_id: call_key(dm_channel_id, federated_call_id)?,
                terminal,
            },
            WireEvent::Error {
                dm_channel_id,
                code,
            } => Self::Refused {
                dm_channel_id: local_channel(dm_channel_id)?,
                code,
            },
        };
        Some(event)
    }

    pub(crate) fn scoped(mut self, origin: Option<&Url>) -> Self {
        if let Some(origin) = origin {
            let channel = match &mut self {
                Self::Incoming { dm_channel_id, .. }
                | Self::IncomingRelay { dm_channel_id, .. }
                | Self::Accepted { dm_channel_id, .. }
                | Self::Rejected { dm_channel_id }
                | Self::Ended { dm_channel_id }
                | Self::Refused { dm_channel_id, .. }
                | Self::Undeliverable { dm_channel_id, .. } => dm_channel_id,
            };
            *channel = scoped_id(origin, channel);
        }
        self
    }
}

impl Api {
    pub(crate) async fn dm_voice_token(
        &self,
        session: &Session,
        dm_channel_id: &str,
    ) -> Result<VoiceToken, ApiError> {
        self.request_voice_token(session, json!({ "dmChannelId": dm_channel_id }))
            .await
    }
}

impl App {
    pub(crate) fn can_start_dm_call(&self) -> bool {
        self.dm_call == State::Idle
            && self.chat_kind == ChatKind::Direct
            && self.selected_channel.as_ref().is_some_and(|id| {
                self.call_socket(id).is_some()
                    && self.session_for_space(id).is_some()
                    && self.direct.channels.iter().any(|channel| channel.id == *id)
            })
    }

    fn try_dm_command(&self, id: &str, command: Command) -> bool {
        self.call_socket(id)
            .is_some_and(|commands| commands.try_send(command).is_ok())
    }

    fn request_dm_call(&mut self, id: &str, command: Command) -> bool {
        let Some(permit) = self
            .call_socket(id)
            .cloned()
            .and_then(|commands| commands.try_reserve_owned().ok())
        else {
            return false;
        };
        // The old voice leave and the new call request share the same socket.
        self.stop_voice_media();
        permit.send(command);
        true
    }

    pub(crate) fn start_video_call(&mut self) {
        if !self.can_start_dm_call() {
            return;
        }
        self.start_dm_call();
        if let State::Outgoing { dm_channel_id } = &self.dm_call {
            // The camera is published only after the user picks a device.
            self.video_call = Some(dm_channel_id.clone());
        }
    }

    pub(crate) fn start_dm_call(&mut self) {
        if !self.can_start_dm_call() {
            return;
        }
        let Some(id) = self.selected_channel.clone() else {
            return;
        };
        self.video_call = None;
        if self.request_dm_call(
            &id,
            Command::Start {
                dm_channel_id: wire_id(&id).to_owned(),
            },
        ) {
            self.dm_call = State::Outgoing { dm_channel_id: id };
            self.dm_call_deadline =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(45));
        } else {
            self.voice_status =
                Some("Не удалось отправить запрос на звонок. Проверьте соединение.".into());
        }
    }

    pub(crate) fn accept_dm_call(&mut self) {
        let State::Incoming { dm_channel_id, .. } = &self.dm_call else {
            return;
        };
        let id = dm_channel_id.clone();
        let command = self.dm_followup(&id, Followup::Accept);
        if self.request_dm_call(&id, command) {
            self.dm_call = State::Connecting { dm_channel_id: id };
            self.dm_call_deadline =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(15));
        } else {
            self.voice_status = Some("Не удалось ответить на звонок. Проверьте соединение.".into());
        }
    }

    pub(crate) fn decline_dm_call(&mut self) {
        let State::Incoming { dm_channel_id, .. } = &self.dm_call else {
            return;
        };
        let id = dm_channel_id.clone();
        let _ = self.try_dm_command(&id, self.dm_followup(&id, Followup::Reject));
        self.dm_call = State::Idle;
        self.dm_call_deadline = None;
        self.dm_relay = None;
    }

    pub(crate) fn hang_up_dm(&mut self) {
        if matches!(
            self.dm_call,
            State::Outgoing { .. } | State::Connecting { .. } | State::Active { .. }
        ) && let Some(id) = self.dm_call.dm_channel_id()
        {
            let _ = self.try_dm_command(id, self.dm_followup(id, Followup::End));
            self.dm_call = State::Idle;
            self.dm_call_deadline = None;
            self.dm_relay = None;
        }
    }

    pub(crate) fn drop_dm_call(&mut self) {
        if self.dm_call != State::Idle {
            let owns_media = self.voice_space.is_none()
                && self.voice_channel.as_deref() == self.dm_call.dm_channel_id();
            self.dm_call = State::Idle;
            self.dm_call_deadline = None;
            self.dm_relay = None;
            if owns_media {
                self.stop_voice_media();
            }
        }
    }

    pub(crate) fn dm_title(&self, channel: &str) -> String {
        self.session_for_space(channel)
            .and_then(|session| {
                self.direct
                    .channels
                    .iter()
                    .find(|item| item.id == channel)
                    .map(|item| item.title(&session.user.id))
            })
            .unwrap_or_else(|| "Личный звонок".into())
    }

    fn dm_followup(&self, id: &str, followup: Followup) -> Command {
        let channel = wire_id(id);
        if let Some(relay) = &self.dm_relay {
            let dm_channel_id = (!channel.starts_with('!')).then(|| channel.to_owned());
            let federated_call_id = relay.call_id.clone();
            return match followup {
                Followup::Accept => Command::RelayAccept {
                    dm_channel_id,
                    federated_call_id,
                },
                Followup::Reject => Command::RelayReject {
                    dm_channel_id,
                    federated_call_id,
                },
                Followup::End => Command::RelayEnd {
                    dm_channel_id,
                    federated_call_id,
                },
            };
        }
        let dm_channel_id = channel.to_owned();
        match followup {
            Followup::Accept => Command::Accept { dm_channel_id },
            Followup::Reject => Command::Reject { dm_channel_id },
            Followup::End => Command::End { dm_channel_id },
        }
    }

    fn dm_event_matches(&self, incoming: &str) -> bool {
        let Some(current) = self.dm_call.dm_channel_id() else {
            return false;
        };
        if incoming == current {
            return true;
        }
        if scoped_parts(incoming).map(|(origin, _)| origin)
            != scoped_parts(current).map(|(origin, _)| origin)
        {
            return false;
        }
        let federated = self
            .dm_relay
            .as_ref()
            .map(|relay| relay.call_id.as_str())
            .or_else(|| {
                self.direct
                    .channels
                    .iter()
                    .find(|channel| channel.id == current)
                    .and_then(|channel| channel.federated_id.as_deref())
            });
        let incoming_federated = wire_id(incoming)
            .strip_prefix('!')
            .or_else(|| {
                self.direct
                    .channels
                    .iter()
                    .find(|channel| channel.id == incoming)
                    .and_then(|channel| channel.federated_id.as_deref())
            })
            .or_else(|| Some(wire_id(incoming)));
        federated.is_some() && federated == incoming_federated
    }

    fn start_ring(
        &mut self,
        dm_channel_id: String,
        caller_id: String,
        caller_name: String,
        relay: Option<Relay>,
    ) {
        if self.dm_call == State::Idle
            && self
                .session_for_space(&dm_channel_id)
                .is_some_and(|session| session.user.id != caller_id)
        {
            self.dm_call = State::Incoming {
                dm_channel_id,
                caller_id,
                caller_name,
            };
            self.dm_relay = relay;
            self.dm_call_deadline =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(45));
        }
    }

    pub(crate) fn poll_dm_call(&mut self, ctx: &eframe::egui::Context) {
        let Some(deadline) = self.dm_call_deadline else {
            return;
        };
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            if matches!(self.dm_call, State::Incoming { .. }) {
                self.decline_dm_call();
                return;
            }
            self.leave_voice();
            self.voice_status = Some("Не удалось дождаться ответа на звонок.".into());
        } else {
            ctx.request_repaint_after(remaining);
        }
    }

    pub(crate) fn apply_dm_call(&mut self, event: Event) {
        match event {
            Event::Incoming {
                dm_channel_id,
                caller_id,
                caller_name,
            } => self.start_ring(dm_channel_id, caller_id, caller_name, None),
            Event::IncomingRelay {
                dm_channel_id,
                caller_id,
                caller_name,
                federated_call_id,
                media,
            } => self.start_ring(
                dm_channel_id,
                caller_id,
                caller_name,
                Some(Relay {
                    call_id: federated_call_id,
                    grant: Some(VoiceToken {
                        url: media.url,
                        token: media.token,
                    }),
                }),
            ),
            Event::Accepted {
                dm_channel_id,
                answered_by,
            } if self.dm_event_matches(&dm_channel_id) => {
                let is_ours = answered_by.as_ref().is_none_or(|actor| {
                    self.session_for_space(&dm_channel_id)
                        .is_some_and(|session| {
                            let (origin, id) = person_identity(&session.user, &session.origin);
                            let supplied = crate::api::normalize_address(&actor.home_instance);
                            let expected = crate::api::normalize_address(&origin);
                            id == actor.home_user_id
                                && supplied.ok().zip(expected.ok()).is_some_and(
                                    |(supplied, expected)| supplied.host() == expected.host(),
                                )
                        })
                });
                match self.dm_call {
                    State::Outgoing { .. } => {}
                    State::Connecting { .. } if is_ours && self.voice_channel.is_none() => {}
                    State::Incoming { .. } if answered_by.is_some() && is_ours => {
                        self.drop_dm_call();
                        return;
                    }
                    _ => return,
                }
                let Some(current) = self.dm_call.dm_channel_id().map(str::to_owned) else {
                    return;
                };
                self.dm_call = State::Connecting {
                    dm_channel_id: current.clone(),
                };
                self.dm_call_deadline = None;
                let grant = self.dm_relay.as_mut().and_then(|relay| relay.grant.take());
                self.begin_voice_with_grant(current, None, grant);
            }
            Event::Rejected { dm_channel_id }
                if self.dm_event_matches(&dm_channel_id)
                    && !matches!(self.dm_call, State::Active { .. }) =>
            {
                self.drop_dm_call();
                self.voice_status = Some("Собеседник отклонил звонок.".into());
            }
            Event::Ended { dm_channel_id } if self.dm_event_matches(&dm_channel_id) => {
                self.drop_dm_call();
            }
            Event::Refused {
                dm_channel_id,
                code,
            } if self.dm_event_matches(&dm_channel_id)
                && matches!(
                    self.dm_call,
                    State::Outgoing { .. } | State::Connecting { .. }
                ) =>
            {
                self.drop_dm_call();
                self.voice_status = Some(code.message().into());
            }
            Event::Undeliverable {
                dm_channel_id,
                terminal,
            } if self.dm_event_matches(&dm_channel_id) => {
                if terminal {
                    self.drop_dm_call();
                }
                self.voice_status = Some("Связанный сервер не смог доставить звонок.".into());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_commands_use_the_server_dm_identifier() {
        let dm_channel_id = String::from("9027");
        let commands = [
            (
                Command::Start {
                    dm_channel_id: dm_channel_id.clone(),
                },
                "dm_call_start",
            ),
            (
                Command::Accept {
                    dm_channel_id: dm_channel_id.clone(),
                },
                "dm_call_accept",
            ),
            (
                Command::Reject {
                    dm_channel_id: dm_channel_id.clone(),
                },
                "dm_call_reject",
            ),
            (Command::End { dm_channel_id }, "dm_call_end"),
        ];
        for (command, kind) in commands {
            assert_eq!(
                serde_json::to_value(command).expect("serialize a DM command"),
                json!({ "type": kind, "dmChannelId": "9027" }),
            );
        }
    }

    #[test]
    fn receives_local_and_federated_rings_and_addressed_refusals() {
        assert_eq!(
            Event::decode(
                r#"{"type":"dm_call_incoming","dmChannelId":"9027","callerId":"9040","callerName":"Alice"}"#
            ),
            Some(Event::Incoming {
                dm_channel_id: "9027".into(),
                caller_id: "9040".into(),
                caller_name: "Alice".into(),
            }),
        );
        assert_eq!(
            Event::decode(
                r#"{"type":"dm_call_accepted","dmChannelId":"9027","federatedCallId":"local-group","answeredBy":{"homeUserId":"9040","homeInstance":"https://server.example"}}"#
            ),
            Some(Event::Accepted {
                dm_channel_id: "9027".into(),
                answered_by: Some(Identity {
                    home_user_id: "9040".into(),
                    home_instance: "https://server.example".into(),
                }),
            }),
        );
        assert_eq!(
            Event::decode(
                r#"{"type":"error","dmChannelId":"9027","code":"dm_call_not_found","message":"Call not found"}"#
            ),
            Some(Event::Refused {
                dm_channel_id: "9027".into(),
                code: Refusal::NotFound,
            }),
        );
        for ignored in [
            r#"{"type":"dm_call_incoming","dmChannelId":"9027","callerId":"9040","callerName":"Alice","livekitUrl":"wss://remote.example","livekitToken":"foreign"}"#,
            r#"{"type":"error","code":"validation_failed"}"#,
            r#"{"type":"error","dmChannelId":"9027","code":"unknown"}"#,
        ] {
            assert_eq!(Event::decode(ignored), None);
        }
        assert!(matches!(
            Event::decode(r#"{"type":"dm_call_incoming","dmChannelId":null,"federatedCallId":"remote","callerId":"9040","callerName":"Alice","livekitUrl":"wss://remote.example","livekitToken":"test-grant"}"#),
            Some(Event::IncomingRelay { dm_channel_id, .. }) if dm_channel_id == "!remote"
        ));
        assert_eq!(
            Event::decode(
                r#"{"type":"dm_call_ended","dmChannelId":null,"federatedCallId":"remote"}"#
            ),
            Some(Event::Ended {
                dm_channel_id: "!remote".into()
            })
        );
    }
}
