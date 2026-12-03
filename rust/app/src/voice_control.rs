use std::{future::Future, sync::Arc, time::Duration};

use livekit::prelude::{RemoteVideoTrack, Room};
use tokio::{sync::watch, time::timeout};

use crate::{
    api::{Api, Session},
    audio_devices::Selection,
    voice::{self, CallEvent, VideoOffer, VideoRequest, VideoTarget},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Preferences {
    pub(crate) muted: bool,
    pub(crate) deafened: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            muted: true,
            deafened: false,
        }
    }
}

pub(crate) enum Event {
    Connected {
        room: Arc<Room>,
        input_level: Arc<std::sync::atomic::AtomicU16>,
    },
    Reconnecting,
    Reconnected,
    Applied {
        requested: Preferences,
        preferences: Preferences,
        problem: Option<String>,
    },
    Videos {
        offers: Vec<VideoOffer>,
        current: Option<(VideoTarget, RemoteVideoTrack)>,
    },
    PublishPermissionsChanged,
    SpeakersChanged,
    AudioProblem(Option<String>),
    StreamWatcher {
        identity: String,
        watching: bool,
    },
    StreamEnded(String),
    Ended(Option<String>),
}

pub(crate) enum Target {
    Space(String),
    Direct(String),
    Granted(crate::api::VoiceToken),
}

async fn cancelled(control: &mut watch::Receiver<Option<Preferences>>) {
    while control.borrow_and_update().is_some() {
        if control.changed().await.is_err() {
            break;
        }
    }
}

pub(crate) async fn run<F, Response>(
    api: Api,
    session: Session,
    target: Target,
    mut control: watch::Receiver<Option<Preferences>>,
    mut videos: watch::Receiver<Option<VideoRequest>>,
    mut devices: watch::Receiver<Selection>,
    mut notify: F,
) where
    F: FnMut(Event) -> Response + Send,
    Response: Future<Output = bool> + Send,
{
    if control.borrow().is_none() {
        return;
    }
    let initial_devices = devices.borrow_and_update().clone();
    let connect = async {
        let grant = match target {
            Target::Space(channel) => api.voice_token(&session, &channel).await,
            Target::Direct(channel) => api.dm_voice_token(&session, &channel).await,
            Target::Granted(grant) => Ok(grant),
        }
        .map_err(|error| match error {
            crate::api::ApiError::Rejected { code, .. } if code == "voice_disabled" => {
                "Голосовые звонки выключены на этом сервере.".into()
            }
            crate::api::ApiError::Rejected { code, .. } if code == "voice_connect_forbidden" => {
                "У вас нет права подключаться к этому голосовому каналу.".into()
            }
            _ => error.to_string(),
        })?;
        voice::connect(grant.url.as_str(), &grant.token, initial_devices).await
    };
    let mut call = match tokio::select! {
        result = timeout(Duration::from_secs(25), connect) => result,
        _ = cancelled(&mut control) => return,
    } {
        Ok(Ok(call)) => call,
        Ok(Err(error)) => {
            notify(Event::Ended(Some(error))).await;
            return;
        }
        Err(_) => {
            notify(Event::Ended(Some(
                "Голосовой сервер не ответил вовремя.".into(),
            )))
            .await;
            return;
        }
    };
    let mut applied = Preferences::default();
    if !notify(Event::Connected {
        room: call.room(),
        input_level: call.input_level(),
    })
    .await
        || !notify(Event::Videos {
            offers: call.video_offers(),
            current: None,
        })
        .await
    {
        let _ = call.close().await;
        return;
    }
    if let Some(error) = call.playback_problem.clone()
        && !notify(Event::AudioProblem(Some(error))).await
    {
        let _ = call.close().await;
        return;
    }
    let ended = loop {
        tokio::select! {
            changed = devices.changed() => {
                if changed.is_err() {
                    break None;
                }
                let requested = devices.borrow_and_update().clone();
                call.select_devices(requested).await;
                if !notify(Event::AudioProblem(call.audio_problem())).await {
                    break None;
                }
            }
            changed = videos.changed() => {
                if changed.is_err() {
                    break None;
                }
                let selected = videos.borrow_and_update().clone();
                call.request_video(selected).await;
                if !notify(Event::Videos {
                    offers: call.video_offers(),
                    current: call.current_video(),
                }).await {
                    break None;
                }
            }
            changed = control.changed() => {
                let desired = *control.borrow_and_update();
                if changed.is_err() || desired.is_none() {
                    break None;
                }
                let Some(desired) = desired else { break None };
                let wants_microphone = || control.borrow().is_some_and(|latest| !latest.muted && !latest.deafened);
                let mut problem = None;
                if desired.muted && !applied.muted {
                    if let Err(error) = call.set_muted(true, wants_microphone).await {
                        break Some(error);
                    }
                    applied.muted = true;
                }
                if desired.deafened != applied.deafened {
                    if let Err(error) = call.set_deafened(desired.deafened, wants_microphone).await {
                        problem = Some(error);
                    } else {
                        applied.deafened = desired.deafened;
                    }
                }
                if !desired.muted && applied.muted {
                    if let Err(error) = call.set_muted(false, wants_microphone).await {
                        problem = Some(error);
                    } else {
                        applied.muted = false;
                    }
                }
                if !notify(Event::Applied { requested: desired, preferences: applied, problem }).await {
                    break None;
                }
                if !notify(Event::AudioProblem(call.audio_problem())).await {
                    break None;
                }
            },
            event = call.next_event() => {
                let event = match event {
                    Some(CallEvent::Reconnecting) => Event::Reconnecting,
                    Some(CallEvent::Reconnected) => {
                        if !notify(Event::Reconnected).await {
                            break None;
                        }
                        Event::Videos { offers: call.video_offers(), current: call.current_video() }
                    }
                    Some(CallEvent::RemoteVideoChanged) => Event::Videos {
                        offers: call.video_offers(),
                        current: call.current_video(),
                    },
                    Some(CallEvent::PublishPermissionsChanged) => Event::PublishPermissionsChanged,
                    Some(CallEvent::SpeakersChanged) => Event::SpeakersChanged,
                    Some(CallEvent::MicrophoneProcessingChanged) => Event::AudioProblem(call.audio_problem()),
                    Some(CallEvent::StreamWatcher { identity, watching }) => Event::StreamWatcher { identity, watching },
                    Some(CallEvent::StreamEnded(identity)) => Event::StreamEnded(identity),
                    Some(CallEvent::MicrophoneFailed(problem)) => {
                        let requested = applied;
                        let _ = call.set_muted(true, || false).await;
                        applied.muted = true;
                        Event::Applied { requested, preferences: applied, problem: Some(problem) }
                    }
                    Some(CallEvent::Disconnected) | None => break Some("Соединение с голосовым каналом завершилось.".into()),
                };
                if !notify(event).await {
                    break None;
                }
            }
        }
    };
    let _ = call.close().await;
    notify(Event::Ended(ended)).await;
}
