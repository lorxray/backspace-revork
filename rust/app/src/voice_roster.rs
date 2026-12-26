use std::{borrow::Cow, collections::HashMap, time::Instant};

use serde::Deserialize;
use url::Url;

use crate::federation::{scoped_id, scoped_parts};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Snapshot {
    pub(crate) voice_states: HashMap<String, Vec<String>>,
    pub(crate) voice_user_states: HashMap<String, Status>,
    pub(crate) voice_channel_elapsed_seconds: HashMap<String, u64>,
}

#[derive(Deserialize)]
pub(crate) struct SpaceChannels {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) channels: Vec<ChannelId>,
}

#[derive(Deserialize)]
pub(crate) struct ChannelId {
    pub(crate) id: String,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Status {
    pub(crate) is_muted: bool,
    pub(crate) is_deafened: bool,
    pub(crate) is_camera_on: bool,
    pub(crate) is_screen_sharing: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    Join,
    Leave,
}

#[derive(Default)]
pub(crate) struct VoiceRoster {
    channels: HashMap<String, Vec<String>>,
    statuses: HashMap<String, Status>,
    channel_spaces: HashMap<String, String>,
    elapsed: HashMap<String, (u64, Instant)>,
}

impl VoiceRoster {
    pub(crate) fn remove_origin(&mut self, origin: Option<&Url>) {
        let keep = |id: &str| !same_origin(id, origin);
        self.channels.retain(|channel, _| keep(channel));
        self.statuses.retain(|user, _| keep(user));
        self.channel_spaces.retain(|channel, _| keep(channel));
        self.elapsed.retain(|channel, _| keep(channel));
    }

    pub(crate) fn replace_origin(
        &mut self,
        origin: Option<&Url>,
        snapshot: Snapshot,
        spaces: Vec<SpaceChannels>,
    ) {
        self.remove_origin(origin);
        let snapshot = snapshot.scoped(origin);
        self.channels.extend(snapshot.voice_states);
        self.statuses.extend(snapshot.voice_user_states);
        self.elapsed
            .extend(observations(snapshot.voice_channel_elapsed_seconds));
        for mut space in spaces {
            if let Some(origin) = origin {
                space.id = scoped_id(origin, &space.id);
                for channel in &mut space.channels {
                    channel.id = scoped_id(origin, &channel.id);
                }
            }
            self.remember_space(&space.id, space.channels.iter().map(|channel| &channel.id));
        }
    }

    pub(crate) fn remember_space<'a>(
        &mut self,
        space: &str,
        channel_ids: impl IntoIterator<Item = &'a String>,
    ) {
        for channel in channel_ids {
            self.channel_spaces
                .insert(channel.clone(), space.to_owned());
        }
    }

    pub(crate) fn forget_space(&mut self, space: &str) {
        self.replace_space(space, Snapshot::default());
        self.channel_spaces.retain(|_, id| id != space);
    }

    pub(crate) fn replace_space(&mut self, space: &str, snapshot: Snapshot) {
        self.channels.retain(|channel, _| {
            self.channel_spaces
                .get(channel)
                .is_none_or(|id| id != space)
        });
        self.remember_space(space, snapshot.voice_states.keys());
        self.channels.extend(snapshot.voice_states);
        self.elapsed
            .retain(|channel, _| self.channels.contains_key(channel));
        self.elapsed
            .extend(observations(snapshot.voice_channel_elapsed_seconds));
        self.statuses.extend(snapshot.voice_user_states);
        self.statuses.retain(|user, _| {
            self.channels.iter().any(|(channel, users)| {
                users
                    .iter()
                    .any(|occupant| status_key(channel, occupant) == user.as_str())
            })
        });
    }

    pub(crate) fn update(
        &mut self,
        channel: String,
        user: String,
        action: Action,
        elapsed: Option<u64>,
    ) {
        match action {
            Action::Join => {
                if let Some(seconds) = elapsed {
                    self.elapsed
                        .insert(channel.clone(), (seconds, Instant::now()));
                }
                let users = self.channels.entry(channel).or_default();
                if !users.contains(&user) {
                    users.push(user);
                }
            }
            Action::Leave => {
                if let Some(users) = self.channels.get_mut(&channel) {
                    users.retain(|item| item != &user);
                    if users.is_empty() {
                        self.channels.remove(&channel);
                        self.elapsed.remove(&channel);
                    }
                }
                let key = status_key(&channel, &user);
                if !self.channels.iter().any(|(other, users)| {
                    scoped_parts(other).map(|(origin, _)| origin)
                        == scoped_parts(&channel).map(|(origin, _)| origin)
                        && users.contains(&user)
                }) {
                    self.statuses.remove(key.as_ref());
                }
            }
        }
    }

    pub(crate) fn set_status(&mut self, user: String, status: Status) {
        self.statuses.insert(user, status);
    }

    pub(crate) fn occupants(&self, channel: &str) -> &[String] {
        self.channels.get(channel).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn space_for_channel(&self, channel: &str) -> Option<&str> {
        self.channel_spaces.get(channel).map(String::as_str)
    }

    pub(crate) fn status_for(&self, channel: &str, user: &str) -> Status {
        self.statuses
            .get(status_key(channel, user).as_ref())
            .copied()
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn status(&self, user: &str) -> Status {
        self.status_for("", user)
    }

    pub(crate) fn elapsed_seconds(&self, channel: &str) -> Option<u64> {
        let &(seconds, since) = self.elapsed.get(channel)?;
        Some(seconds.saturating_add(since.elapsed().as_secs()))
    }
}

impl Snapshot {
    pub(crate) fn scoped(self, origin: Option<&Url>) -> Self {
        let Some(origin) = origin else { return self };
        Self {
            voice_states: self
                .voice_states
                .into_iter()
                .map(|(id, users)| (scoped_id(origin, &id), users))
                .collect(),
            voice_user_states: self
                .voice_user_states
                .into_iter()
                .map(|(id, status)| (scoped_id(origin, &id), status))
                .collect(),
            voice_channel_elapsed_seconds: self
                .voice_channel_elapsed_seconds
                .into_iter()
                .map(|(id, seconds)| (scoped_id(origin, &id), seconds))
                .collect(),
        }
    }
}

fn same_origin(id: &str, origin: Option<&Url>) -> bool {
    scoped_parts(id).map(|(source, _)| source) == origin.map(Url::as_str)
}

fn status_key<'a>(channel: &str, user: &'a str) -> Cow<'a, str> {
    if let Some((origin, _)) = scoped_parts(channel) {
        Cow::Owned(format!("{origin}\u{1f}{user}"))
    } else {
        Cow::Borrowed(user)
    }
}

fn observations(elapsed: HashMap<String, u64>) -> HashMap<String, (u64, Instant)> {
    let now = Instant::now();
    elapsed
        .into_iter()
        .map(|(channel, seconds)| (channel, (seconds, now)))
        .collect()
}
