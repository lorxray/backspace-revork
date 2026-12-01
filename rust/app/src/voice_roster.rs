use std::{collections::HashMap, time::Instant};

use serde::Deserialize;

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
    pub(crate) fn reset(&mut self, snapshot: Snapshot, spaces: Vec<SpaceChannels>) {
        *self = Self {
            channels: snapshot.voice_states,
            statuses: snapshot.voice_user_states,
            channel_spaces: HashMap::new(),
            elapsed: observations(snapshot.voice_channel_elapsed_seconds),
        };
        for space in spaces {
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
        self.statuses
            .retain(|user, _| self.channels.values().any(|users| users.contains(user)));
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
                if !self.channels.values().any(|users| users.contains(&user)) {
                    self.statuses.remove(&user);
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

    pub(crate) fn status(&self, user: &str) -> Status {
        self.statuses.get(user).copied().unwrap_or_default()
    }

    pub(crate) fn elapsed_seconds(&self, channel: &str) -> Option<u64> {
        let &(seconds, since) = self.elapsed.get(channel)?;
        Some(seconds.saturating_add(since.elapsed().as_secs()))
    }
}

fn observations(elapsed: HashMap<String, u64>) -> HashMap<String, (u64, Instant)> {
    let now = Instant::now();
    elapsed
        .into_iter()
        .map(|(channel, seconds)| (channel, (seconds, now)))
        .collect()
}
