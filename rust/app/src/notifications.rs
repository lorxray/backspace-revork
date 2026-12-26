use crate::i18n::t;
use std::{collections::HashMap, time::Duration};

use eframe::egui::{RichText, Ui};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    App, Update,
    api::{ApiError, read_json},
    ui::{DANGER, SECONDARY, semibold},
};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Level {
    All,
    Mentions,
    Nothing,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Self::All => "Все сообщения",
            Self::Mentions => "Только упоминания",
            Self::Nothing => "Ничего",
        }
    }

    fn wire(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Mentions => "mentions",
            Self::Nothing => "nothing",
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Setting {
    space_id: String,
    channel_id: Option<String>,
    level: Option<Level>,
    muted: bool,
    muted_until: Option<i64>,
    #[serde(default)]
    suppress_everyone: bool,
    #[serde(default)]
    suppress_roles: bool,
    updated_at: i64,
}

impl Setting {
    pub(crate) fn scoped(mut self, origin: Option<&url::Url>) -> Self {
        if let Some(origin) = origin {
            self.space_id = crate::federation::scoped_id(origin, &self.space_id);
            self.channel_id = self
                .channel_id
                .map(|id| crate::federation::scoped_id(origin, &id));
        }
        self
    }

    fn target(&self) -> Target {
        match &self.channel_id {
            Some(id) => Target::Channel(id.clone()),
            None => Target::Space(self.space_id.clone()),
        }
    }

    fn muted_at(&self, now: i64) -> bool {
        self.muted && self.muted_until.is_none_or(|expires| expires > now)
    }
}

#[derive(Deserialize)]
pub(crate) struct List {
    pub(crate) settings: Vec<Setting>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum Target {
    Space(String),
    Channel(String),
}

pub(crate) struct Change {
    target: Target,
    payload: Value,
}

#[derive(Default)]
pub(crate) struct State {
    settings: HashMap<Target, Setting>,
    during_load: Option<(u64, HashMap<Target, Setting>)>,
    revision: u64,
    editing: Option<Target>,
    error: Option<(Target, String)>,
}

#[derive(Default)]
pub(crate) struct Mentions {
    pub(crate) direct: bool,
    pub(crate) everyone: bool,
    pub(crate) role: bool,
}

fn merge(settings: &mut HashMap<Target, Setting>, incoming: Setting) {
    use std::collections::hash_map::Entry;
    match settings.entry(incoming.target()) {
        Entry::Vacant(entry) => {
            entry.insert(incoming);
        }
        Entry::Occupied(mut entry) if incoming.updated_at >= entry.get().updated_at => {
            entry.insert(incoming);
        }
        Entry::Occupied(_) => {}
    }
}

impl State {
    pub(crate) fn drop_origin(&mut self, origin: &url::Url) {
        self.settings.retain(|_, setting| {
            crate::federation::scoped_parts(&setting.space_id)
                .is_none_or(|(source, _)| source != origin.as_str())
        });
    }

    fn setting(&self, target: &Target) -> Option<&Setting> {
        self.settings.get(target)
    }

    pub(crate) fn receive(&mut self, setting: Setting) {
        if let Some((_, pending)) = &mut self.during_load {
            // These will be merged into the snapshot by its server timestamp.
            merge(pending, setting.clone());
        }
        merge(&mut self.settings, setting);
    }

    pub(crate) fn muted(
        &self,
        space: Option<&str>,
        channel: &str,
        ctx: &eframe::egui::Context,
    ) -> bool {
        let now = chrono::Utc::now().timestamp_millis();
        [
            Some(Target::Channel(channel.into())),
            space.map(|s| Target::Space(s.into())),
        ]
        .into_iter()
        .flatten()
        .filter_map(|target| self.setting(&target))
        .any(|setting| {
            if !setting.muted_at(now) {
                return false;
            }
            if let Some(end) = setting.muted_until {
                ctx.request_repaint_after(Duration::from_millis((end - now) as u64));
            }
            true
        })
    }

    pub(crate) fn play_channel_sound(
        &self,
        space: Option<&str>,
        channel: &str,
        now: i64,
        all_messages: bool,
        mentions: Mentions,
    ) -> bool {
        let space = space.and_then(|id| self.setting(&Target::Space(id.to_owned())));
        let channel = self.setting(&Target::Channel(channel.to_owned()));
        if space.is_some_and(|setting| setting.muted_at(now))
            || channel.is_some_and(|setting| setting.muted_at(now))
        {
            return false;
        }
        match channel
            .and_then(|setting| setting.level)
            .or_else(|| space.and_then(|setting| setting.level))
            .unwrap_or(Level::Mentions)
        {
            Level::All => true,
            Level::Nothing => false,
            Level::Mentions => {
                all_messages
                    || mentions.direct
                    || (mentions.everyone
                        && !space.is_some_and(|setting| setting.suppress_everyone))
                    || (mentions.role && !space.is_some_and(|setting| setting.suppress_roles))
            }
        }
    }
}

impl App {
    pub(crate) fn load_notifications(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let api = self.api.clone();
        self.notifications.revision = self.notifications.revision.wrapping_add(1);
        let revision = self.notifications.revision;
        self.notifications.during_load = Some((revision, HashMap::new()));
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
            Update::NotificationList { revision, result }
        });
    }

    pub(crate) fn apply_notification_list(
        &mut self,
        revision: u64,
        result: Result<List, ApiError>,
    ) {
        if self
            .notifications
            .during_load
            .as_ref()
            .is_none_or(|(current, _)| *current != revision)
        {
            return;
        }
        let (_, pending) = self.notifications.during_load.take().unwrap();
        if let Ok(list) = result {
            self.notifications
                .settings
                .retain(|_, setting| crate::federation::scoped_parts(&setting.space_id).is_some());
            self.notifications.settings.extend(
                list.settings
                    .into_iter()
                    .map(|setting| (setting.target(), setting)),
            );
        }
        for setting in pending.into_values() {
            merge(&mut self.notifications.settings, setting);
        }
    }

    pub(crate) fn change_notification(&mut self, change: Change) {
        if self.notifications.editing.is_some() {
            return;
        }
        let id = match &change.target {
            Target::Space(id) | Target::Channel(id) => id,
        };
        let Some(session) = self.session_for_space(id).cloned() else {
            return;
        };
        let peer = crate::federation::scoped_parts(id).is_some();
        let api = self.api.clone();
        self.notifications.editing = Some(change.target.clone());
        self.notifications.error = None;
        self.launch(async move {
            let result = async {
                let (scope, id) = match &change.target {
                    Target::Space(id) => ("spaces", id.as_str()),
                    Target::Channel(id) => ("channels", id.as_str()),
                };
                let request = api.authorized(
                    &session,
                    Method::PATCH,
                    ["api", scope, id, "notification-settings"],
                )?;
                read_json::<Setting>(request.json(&change.payload))
                    .await
                    .map(|setting| setting.scoped(peer.then_some(&session.origin)))
            }
            .await;
            Update::NotificationSaved {
                target: change.target,
                result,
            }
        });
    }

    pub(crate) fn apply_notification_save(
        &mut self,
        target: Target,
        result: Result<Setting, ApiError>,
    ) {
        self.notifications.editing = None;
        match result {
            Ok(setting) => self.notifications.receive(setting),
            Err(error) => self.notifications.error = Some((target, error.to_string())),
        }
    }
}

pub(crate) fn menu(ui: &mut Ui, app: &App, target: Target) -> Option<Change> {
    ui.set_min_width(212.0);
    ui.label(RichText::new("Уведомления").font(semibold(14.0)));
    let rule = app.notifications.setting(&target);
    let mut choice = None;
    let show = |ui: &mut Ui| {
        ui.label(RichText::new("Звук сообщений").color(SECONDARY));
        let inherited = if matches!(target, Target::Space(_)) {
            t("common.states.default")
        } else {
            "Как в пространстве"
        };
        for level in [
            None,
            Some(Level::All),
            Some(Level::Mentions),
            Some(Level::Nothing),
        ] {
            if ui
                .selectable_label(
                    rule.and_then(|setting| setting.level) == level,
                    level.map_or(inherited, Level::label),
                )
                .clicked()
            {
                choice = Some(json!({ "level": level.map(Level::wire) }));
            }
        }
        ui.separator();
        let now = chrono::Utc::now().timestamp_millis();
        let muted = rule.is_some_and(|setting| setting.muted_at(now));
        if muted {
            if let Some(expires) = rule.and_then(|setting| setting.muted_until) {
                let millis = (expires - now).max(0) as u64;
                ui.ctx()
                    .request_repaint_after(Duration::from_millis(millis));
                let minutes = millis.div_ceil(60_000);
                ui.label(
                    RichText::new(format!("Звук выключен ещё {minutes} мин")).color(SECONDARY),
                );
            } else {
                ui.label(RichText::new("Звук выключен бессрочно").color(SECONDARY));
            }
            if ui.button(t("spaces.sidebar.userArea.undeafen")).clicked() {
                choice = Some(json!({ "mute": null }));
            }
        }
        ui.menu_button("Выключить звук…", |ui| {
            for (label, duration) in [
                (t("spaces.notifications.mute.oneHour"), "1h"),
                (t("spaces.notifications.mute.eightHours"), "8h"),
                (t("spaces.notifications.mute.oneDay"), "24h"),
                ("Бессрочно", "indefinite"),
            ] {
                if ui.button(label).clicked() {
                    choice = Some(json!({ "mute": duration }));
                    ui.close();
                }
            }
        });
        if matches!(target, Target::Space(_)) {
            ui.separator();
            let mut everyone = rule.is_some_and(|setting| setting.suppress_everyone);
            let mut roles = rule.is_some_and(|setting| setting.suppress_roles);
            if ui.checkbox(&mut everyone, "Без @все и @здесь").changed() {
                choice = Some(json!({ "suppressEveryone": everyone }));
            }
            if ui.checkbox(&mut roles, "Без упоминаний ролей").changed() {
                choice = Some(json!({ "suppressRoles": roles }));
            }
        }
    };
    ui.add_enabled_ui(
        app.socket_ready_for(match &target {
            Target::Space(id) | Target::Channel(id) => id,
        }) && app.notifications.editing.is_none(),
        show,
    );
    if app.notifications.editing.as_ref() == Some(&target) {
        ui.spinner();
    }
    if let Some((_, error)) = app
        .notifications
        .error
        .as_ref()
        .filter(|(failed, _)| *failed == target)
    {
        ui.label(RichText::new(error).color(DANGER));
    }
    choice.map(|payload| Change { target, payload })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(channel: Option<&str>, level: Option<Level>, updated_at: i64) -> Setting {
        Setting {
            space_id: "space".into(),
            channel_id: channel.map(str::to_owned),
            level,
            muted: false,
            muted_until: None,
            suppress_everyone: false,
            suppress_roles: false,
            updated_at,
        }
    }

    #[test]
    fn notification_policy_inherits_expires_and_honors_overrides() {
        let mut state = State::default();
        let play = |state: &State, now, all, mentions| {
            state.play_channel_sound(Some("space"), "channel", now, all, mentions)
        };
        assert!(!play(&state, 0, false, Mentions::default()));
        state.receive(setting(None, Some(Level::All), 1));
        assert!(play(&state, 0, false, Mentions::default()));
        state.receive(setting(Some("channel"), Some(Level::Nothing), 2));
        assert!(!play(
            &state,
            0,
            true,
            Mentions {
                direct: true,
                ..Default::default()
            }
        ));

        state.receive(setting(Some("channel"), None, 3));
        let mut timed = setting(None, Some(Level::All), 4);
        timed.muted = true;
        timed.muted_until = Some(10_000);
        state.receive(timed);
        assert!(!play(&state, 9_999, true, Mentions::default()));
        assert!(play(&state, 10_000, false, Mentions::default()));

        let mut suppressed = setting(None, Some(Level::Mentions), 5);
        suppressed.suppress_everyone = true;
        suppressed.suppress_roles = true;
        state.receive(suppressed);
        assert!(!play(
            &state,
            10_000,
            false,
            Mentions {
                everyone: true,
                role: true,
                ..Default::default()
            }
        ));
        assert!(play(
            &state,
            10_000,
            false,
            Mentions {
                direct: true,
                ..Default::default()
            }
        ));
    }

    #[test]
    fn older_notification_settings_do_not_override_live_updates() {
        let mut state = State::default();
        state.receive(setting(Some("channel"), Some(Level::All), 10));
        state.receive(setting(Some("channel"), Some(Level::Nothing), 9));
        assert!(state.play_channel_sound(None, "channel", 10, false, Mentions::default()));
    }
}
