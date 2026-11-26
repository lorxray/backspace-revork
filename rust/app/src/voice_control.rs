use std::{future::Future, sync::Arc, time::Duration};

use livekit::prelude::{RemoteVideoTrack, Room};
use tokio::{sync::watch, time::timeout};

use crate::{
    api::{Api, Session},
    voice::{self, CallEvent, ScreenOffer},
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
    Connected(Arc<Room>),
    Reconnecting,
    Reconnected,
    Applied {
        requested: Preferences,
        preferences: Preferences,
        problem: Option<String>,
    },
    Screens {
        offers: Vec<ScreenOffer>,
        current: Option<(String, RemoteVideoTrack)>,
    },
    PublishPermissionsChanged,
    Ended(Option<String>),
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
    channel: String,
    mut control: watch::Receiver<Option<Preferences>>,
    mut screens: watch::Receiver<Option<String>>,
    mut notify: F,
) where
    F: FnMut(Event) -> Response + Send,
    Response: Future<Output = bool> + Send,
{
    if control.borrow().is_none() {
        return;
    }
    let connect = async {
        let grant = api
            .voice_token(&session, &channel)
            .await
            .map_err(|error| error.to_string())?;
        voice::connect(grant.url.as_str(), &grant.token).await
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
    if !notify(Event::Connected(call.room())).await
        || !notify(Event::Screens {
            offers: call.screen_offers(),
            current: None,
        })
        .await
    {
        let _ = call.close().await;
        return;
    }
    let ended = loop {
        tokio::select! {
            changed = screens.changed() => {
                if changed.is_err() {
                    break None;
                }
                let selected = screens.borrow_and_update().clone();
                call.watch_screen(selected).await;
                if !notify(Event::Screens {
                    offers: call.screen_offers(),
                    current: call.current_screen(),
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
                let mut problem = None;
                if desired.muted && !applied.muted {
                    if let Err(error) = call.set_muted(true).await {
                        break Some(error);
                    }
                    applied.muted = true;
                }
                if desired.deafened != applied.deafened {
                    if let Err(error) = call.set_deafened(desired.deafened).await {
                        problem = Some(error);
                    } else {
                        applied.deafened = desired.deafened;
                    }
                }
                if !desired.muted && applied.muted {
                    if let Err(error) = call.set_muted(false).await {
                        problem = Some(error);
                    } else {
                        applied.muted = false;
                    }
                }
                if !notify(Event::Applied { requested: desired, preferences: applied, problem }).await {
                    break None;
                }
            },
            event = call.next_event() => {
                let event = match event {
                    Some(CallEvent::Reconnecting) => Event::Reconnecting,
                    Some(CallEvent::Reconnected) => Event::Reconnected,
                    Some(CallEvent::ScreensChanged) => Event::Screens {
                        offers: call.screen_offers(),
                        current: call.current_screen(),
                    },
                    Some(CallEvent::PublishPermissionsChanged) => Event::PublishPermissionsChanged,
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
