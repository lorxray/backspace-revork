use crate::i18n::t;
use std::collections::BTreeSet;

use eframe::egui::{self, RichText, ScrollArea, TextEdit, Ui};
use reqwest::Method;
use serde_json::{Value, json};

use crate::{
    App, ChatKind,
    api::{Api, ApiError, Session, User, read_json},
    direct::{DirectChannel, DirectEvent},
    ui::{DANGER, SECONDARY, display_name, semibold},
    ui_style,
};

const MAX_MEMBERS: usize = 10;

enum Dialog {
    Create,
    Manage(String),
}

#[derive(Default)]
pub(crate) struct State {
    dialog: Option<Dialog>,
    selected: BTreeSet<String>,
    filter: String,
    name: String,
    confirmation: Option<(&'static str, Action)>,
    busy: bool,
    error: Option<String>,
}

enum Action {
    Create(Vec<String>),
    Rename { channel: String, name: String },
    Add { channel: String, user: String },
    Kick { channel: String, user: String },
    Transfer { channel: String, user: String },
    Leave(String),
    Close(String),
}

impl Action {
    fn channel(&self) -> Option<&str> {
        match self {
            Self::Create(_) => None,
            Self::Rename { channel, .. }
            | Self::Add { channel, .. }
            | Self::Kick { channel, .. }
            | Self::Transfer { channel, .. }
            | Self::Leave(channel)
            | Self::Close(channel) => Some(channel),
        }
    }
}

enum Effect {
    Open(Box<DirectChannel>),
    Update(Box<DirectChannel>),
    Refresh,
    Close { channel: String, leave: bool },
}

pub(crate) struct Update {
    selection: u64,
    result: Result<Effect, ApiError>,
}

impl App {
    pub(crate) fn new_group_dm(&mut self) {
        if self.direct.groups.busy {
            return;
        }
        self.direct.groups = State {
            dialog: Some(Dialog::Create),
            ..State::default()
        };
        if self.direct.social.list.friends.is_empty() && !self.direct.social.loading {
            self.load_social();
        }
    }

    pub(crate) fn manage_group_dm(&mut self, channel: String) {
        if self.direct.groups.busy {
            return;
        }
        let Some(dialog) = self
            .direct
            .channels
            .iter()
            .find(|dialog| dialog.id == channel && dialog.owner_id.is_some())
        else {
            return;
        };
        self.direct.groups = State {
            dialog: Some(Dialog::Manage(channel)),
            name: dialog.name.clone().unwrap_or_default(),
            ..State::default()
        };
        if self.direct.social.list.friends.is_empty() && !self.direct.social.loading {
            self.load_social();
        }
    }

    pub(crate) fn close_direct(&mut self, channel: String) {
        if self
            .direct
            .channels
            .iter()
            .any(|dialog| dialog.id == channel && dialog.owner_id.is_none())
        {
            self.change_group_dm(Action::Close(channel));
        }
    }

    fn change_group_dm(&mut self, action: Action) {
        if self.direct.groups.busy {
            return;
        }
        let session = match action.channel() {
            Some(channel) => self.session_for_space(channel),
            None => self.social_session(),
        };
        let Some(session) = session.cloned() else {
            return;
        };
        let actor = match &action {
            Action::Add { user, .. } => self
                .social_session()
                .filter(|home| home.origin != session.origin)
                .and_then(|home| {
                    self.direct
                        .social
                        .list
                        .friends
                        .iter()
                        .find(|friend| friend.id == *user)
                        .map(|friend| crate::federation::person_identity(friend, &home.origin))
                }),
            _ => None,
        };
        if matches!(action, Action::Add { .. })
            && self
                .social_session()
                .is_none_or(|home| home.origin != session.origin)
            && actor.is_none()
        {
            self.direct.groups.error =
                Some("Не удалось определить учётную запись друга на другом сервере.".into());
            return;
        }
        self.direct.groups.busy = true;
        self.direct.groups.error = None;
        let api = self.api.clone();
        let selection = self.channel_selection;
        let remote = self
            .session
            .as_ref()
            .is_some_and(|primary| primary.origin != session.origin);
        self.launch(async move {
            let result = api
                .change_group_dm(&session, action, actor)
                .await
                .map(|effect| match effect {
                    Effect::Open(dialog) => {
                        Effect::Open(Box::new(dialog.scoped(remote.then_some(&session.origin))))
                    }
                    Effect::Update(dialog) => {
                        Effect::Update(Box::new(dialog.scoped(remote.then_some(&session.origin))))
                    }
                    effect => effect,
                });
            crate::Update::GroupDm(Update { selection, result })
        });
    }

    pub(crate) fn apply_group_dm(&mut self, update: Update) {
        self.direct.groups.busy = false;
        self.direct.groups.confirmation = None;
        match update.result {
            Ok(Effect::Open(dialog)) => {
                let id = dialog.id.clone();
                self.apply_direct_event(DirectEvent::ChannelCreated {
                    dm_channel: *dialog,
                });
                self.direct.groups.dialog = None;
                if self.chat_kind == ChatKind::Direct && update.selection == self.channel_selection
                {
                    if self.direct.loading {
                        self.load_direct_channels();
                    }
                    self.select_direct(id);
                }
            }
            Ok(Effect::Update(dialog)) => {
                self.apply_direct_event(DirectEvent::ChannelCreated {
                    dm_channel: *dialog,
                });
                if self.direct.loading {
                    self.load_direct_channels();
                }
            }
            Ok(Effect::Refresh) => self.load_direct_channels(),
            Ok(Effect::Close { channel, leave }) => {
                if leave && !self.voice_is_space() && self.voice_channel.as_ref() == Some(&channel)
                {
                    self.leave_voice();
                }
                if matches!(&self.direct.groups.dialog, Some(Dialog::Manage(id)) if id == &channel)
                {
                    self.direct.groups.dialog = None;
                }
                self.apply_direct_event(DirectEvent::ChannelClosed {
                    dm_channel_id: channel,
                });
            }
            Err(error) if self.direct.groups.dialog.is_some() => {
                self.direct.groups.error = Some(error.to_string());
            }
            Err(error) => self.direct.error = Some(error.to_string()),
        }
    }
}

impl Api {
    async fn change_group_dm(
        &self,
        session: &Session,
        action: Action,
        actor: Option<(String, String)>,
    ) -> Result<Effect, ApiError> {
        match action {
            Action::Create(users) => {
                let users = users.iter().map(|id| json!({"id": id})).collect::<Vec<_>>();
                let request = self
                    .authorized(session, Method::POST, ["api", "dm", "group"])?
                    .json(&json!({"users":users}));
                read_json(request).await.map(Effect::Open)
            }
            Action::Rename { channel, name } => {
                let name = (!name.is_empty()).then_some(name);
                let request = self
                    .authorized(session, Method::PATCH, ["api", "dm", &channel])?
                    .json(&json!({"name":name}));
                read_json::<Value>(request).await.map(|_| Effect::Refresh)
            }
            Action::Add { channel, user } => {
                let body = if let Some((origin, id)) = actor {
                    json!({"homeUserId": id, "homeInstance": origin})
                } else {
                    json!({"userId": user})
                };
                let request = self
                    .authorized(session, Method::POST, ["api", "dm", &channel, "members"])?
                    .json(&body);
                read_json(request).await.map(Effect::Update)
            }
            Action::Kick { channel, user } => {
                let request = self.authorized(
                    session,
                    Method::DELETE,
                    ["api", "dm", &channel, "members", &user],
                )?;
                read_json::<Value>(request).await.map(|_| Effect::Refresh)
            }
            Action::Transfer { channel, user } => {
                let request = self
                    .authorized(session, Method::POST, ["api", "dm", &channel, "transfer"])?
                    .json(&json!({"newOwnerId":user}));
                read_json::<Value>(request).await.map(|_| Effect::Refresh)
            }
            Action::Leave(channel) => {
                let request =
                    self.authorized(session, Method::DELETE, ["api", "dm", &channel, "members"])?;
                read_json::<Value>(request).await.map(|_| Effect::Close {
                    channel,
                    leave: true,
                })
            }
            Action::Close(channel) => {
                let request = self.authorized(session, Method::DELETE, ["api", "dm", &channel])?;
                read_json::<Value>(request).await.map(|_| Effect::Close {
                    channel,
                    leave: false,
                })
            }
        }
    }
}

pub(crate) fn render(ctx: &egui::Context, app: &mut App) {
    let Some(mode) = app.direct.groups.dialog.as_ref() else {
        return;
    };
    let dialog = match mode {
        Dialog::Create => None,
        Dialog::Manage(id) => app.direct.channels.iter().find(|dialog| &dialog.id == id),
    };
    let viewer = match mode {
        Dialog::Create => app.social_session(),
        Dialog::Manage(id) => app.session_for_space(id),
    }
    .map(|session| session.user.id.clone())
    .unwrap_or_default();
    let create = matches!(mode, Dialog::Create);
    let friends = &app.direct.social.list.friends;
    let social = &app.direct.social;
    let state = &mut app.direct.groups;
    let mut next = None;
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::new("group-dm"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.0).clamp(210.0, 490.0));
            ui.label(
                RichText::new(if create {
                    t("native.newGroup")
                } else {
                    t("native.manageGroup")
                })
                .font(semibold(18.0)),
            );
            if let Some(error) = &state.error {
                ui.label(RichText::new(error).color(DANGER));
            }
            if state.busy {
                ui.spinner();
                return;
            }
            if let Some((prompt, _)) = &state.confirmation {
                ui.label(*prompt);
                ui.horizontal(|ui| {
                    if ui.button(t("common.navigation.back")).clicked() {
                        state.confirmation = None;
                    }
                    if ui_style::primary(
                        ui,
                        t("common.actions.confirm"),
                        state.confirmation.is_some(),
                    )
                    .clicked()
                    {
                        next = state.confirmation.take().map(|(_, action)| action);
                    }
                });
                return;
            }
            if create {
                ui.label(RichText::new("Выберите от двух до девяти друзей").color(SECONDARY));
                if social.loading {
                    ui.spinner();
                } else if let Some(error) = &social.error {
                    ui.label(RichText::new(error).color(DANGER));
                }
                let _ = friend_picker(ui, ctx, state, friends, &viewer, None);
                if ui_style::primary(ui, "Создать диалог", state.selected.len() >= 2).clicked()
                {
                    next = Some(Action::Create(state.selected.iter().cloned().collect()));
                }
            } else if let Some(dialog) = dialog {
                next = manage(ui, ctx, state, dialog, &viewer, friends);
            } else {
                ui.label("Диалог недоступен.");
            }
            close = ui.button(t("common.actions.close")).clicked();
        });
    if !state.busy && (close || modal.should_close()) {
        state.dialog = None;
        state.confirmation = None;
    } else if let Some(action) = next {
        app.change_group_dm(action);
    }
}

fn manage(
    ui: &mut Ui,
    ctx: &egui::Context,
    state: &mut State,
    dialog: &DirectChannel,
    viewer: &str,
    friends: &[User],
) -> Option<Action> {
    let owner = dialog.owner_id.as_deref() == Some(viewer);
    let mut action = None;
    if owner {
        ui.add(
            TextEdit::singleline(&mut state.name)
                .hint_text(t("dm.groupSettings.nameLabel"))
                .char_limit(64)
                .desired_width(f32::INFINITY),
        );
        let name = state.name.trim();
        if ui
            .add_enabled(
                name != dialog.name.as_deref().unwrap_or_default(),
                egui::Button::new("Сохранить название"),
            )
            .clicked()
        {
            action = Some(Action::Rename {
                channel: dialog.id.clone(),
                name: name.to_owned(),
            });
        }
    }
    ui.label(RichText::new(format!("Участники · {}", dialog.members.len())).font(semibold(14.0)));
    ScrollArea::vertical()
        .id_salt("group-dm-members")
        .max_height((ctx.content_rect().height() * 0.19).min(160.0))
        .show(ui, |ui| {
            for member in &dialog.members {
                ui.push_id(&member.id, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(display_name(member)).truncate());
                        if dialog.owner_id.as_ref() == Some(&member.id) {
                            ui.label(RichText::new(t("dm.roster.owner")).color(SECONDARY));
                        }
                        if owner && member.id != viewer {
                            ui.menu_button("⋯", |ui| {
                                if ui.button(t("dm.memberRow.removeFromGroup")).clicked() {
                                    state.confirmation = Some((
                                        "Удалить участника из группы?",
                                        Action::Kick {
                                            channel: dialog.id.clone(),
                                            user: member.id.clone(),
                                        },
                                    ));
                                    ui.close();
                                }
                                if ui.button(t("dm.memberRow.transferOwnership")).clicked() {
                                    state.confirmation = Some((
                                        "Передать права владельца этому участнику?",
                                        Action::Transfer {
                                            channel: dialog.id.clone(),
                                            user: member.id.clone(),
                                        },
                                    ));
                                    ui.close();
                                }
                            });
                        }
                    });
                });
            }
        });
    if dialog.members.len() < MAX_MEMBERS {
        ui.collapsing("Добавить друга", |ui| {
            if let Some(user) = friend_picker(ui, ctx, state, friends, viewer, Some(dialog)) {
                action = Some(Action::Add {
                    channel: dialog.id.clone(),
                    user,
                });
            }
        });
    }
    if ui
        .button(RichText::new(t("dm.leave.title")).color(DANGER))
        .clicked()
    {
        state.confirmation = Some((
            "Покинуть групповой диалог?",
            Action::Leave(dialog.id.clone()),
        ));
    }
    action
}

fn friend_picker(
    ui: &mut Ui,
    ctx: &egui::Context,
    state: &mut State,
    friends: &[User],
    viewer: &str,
    dialog: Option<&DirectChannel>,
) -> Option<String> {
    ui.add(
        TextEdit::singleline(&mut state.filter)
            .hint_text("Поиск по списку друзей")
            .desired_width(f32::INFINITY),
    );
    let query = state.filter.trim().to_lowercase();
    let mut add = None;
    let mut count = 0;
    ScrollArea::vertical()
        .id_salt("group-dm-friends")
        .max_height(
            (ctx.content_rect().height() * if dialog.is_some() { 0.15 } else { 0.33 }).min(240.0),
        )
        .show(ui, |ui| {
            for user in friends.iter().filter(|user| {
                user.id != viewer
                    && dialog.is_none_or(|dialog| {
                        !dialog.members.iter().any(|member| member.id == user.id)
                    })
                    && (query.is_empty()
                        || user.username.to_lowercase().contains(&query)
                        || display_name(user).to_lowercase().contains(&query))
            }) {
                count += 1;
                let title = format!("{} · @{}", display_name(user), user.username);
                ui.push_id(&user.id, |ui| {
                    if dialog.is_some() {
                        if ui.button(title).clicked() {
                            add = Some(user.id.clone());
                        }
                    } else {
                        let old = state.selected.contains(&user.id);
                        let mut checked = old;
                        if ui
                            .add_enabled(
                                old || state.selected.len() < MAX_MEMBERS - 1,
                                egui::Checkbox::new(&mut checked, title),
                            )
                            .changed()
                        {
                            if checked {
                                state.selected.insert(user.id.clone());
                            } else {
                                state.selected.remove(&user.id);
                            }
                        }
                    }
                });
            }
        });
    if count == 0 {
        ui.label(RichText::new("Нет подходящих друзей").color(SECONDARY));
    }
    add
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_group_dm_lifecycle() {
    use std::{
        collections::HashSet,
        time::{SystemTime, UNIX_EPOCH},
    };

    use crate::server_smoke::{required_env, wait_for};

    let server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    assert!(server.starts_with("http://127.0.0.1:"));
    let account_id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let mut owner = App::new(&egui::Context::default()).unwrap();
    owner.server.clone_from(&server);
    owner.username = format!("group_{account_id:x}");
    owner.password = format!("Isolated_group_{account_id}");
    owner.registering = true;
    owner.login();
    let mut events = HashSet::new();
    wait_for(
        &mut owner,
        &mut events,
        "register a local group owner",
        |app, _| app.socket_ready,
    );
    let owner_session = owner.session.clone().unwrap();

    let members = owner.runtime.block_on(async {
        let api = &owner.api;
        let mut members = Vec::new();
        for prefix in ["BACKSPACE_NATIVE_TEST", "BACKSPACE_NATIVE_TEST_PEER"] {
            let username = required_env(&format!("{prefix}_USERNAME"));
            let password = required_env(&format!("{prefix}_PASSWORD"));
            let member = api.login(&server, &username, &password).await.unwrap();
            let request = api
                .authorized(&owner_session, Method::POST, ["api", "social", "requests"])
                .unwrap()
                .json(&json!({"username": username}));
            let sent: Value = read_json(request).await.unwrap();
            let id = sent.get("requestId").and_then(Value::as_str).unwrap();
            let accept = api
                .authorized(&member, Method::PATCH, ["api", "social", "requests", id])
                .unwrap()
                .json(&json!({"status": "accepted"}));
            let _: Value = read_json(accept).await.unwrap();
            members.push(member.user.id);
        }
        members
    });

    owner.show_friends();
    wait_for(
        &mut owner,
        &mut events,
        "show both friends in the picker",
        |app, _| app.direct.social.list.friends.len() == 2 && !app.direct.loading,
    );
    owner.new_group_dm();
    owner.change_group_dm(Action::Create(members.clone()));
    wait_for(
        &mut owner,
        &mut events,
        "create a three-person group DM",
        |app, _| {
            !app.direct.groups.busy
                && app.selected_channel.as_ref().is_some_and(|id| {
                    app.direct.channels.iter().any(|dialog| {
                        dialog.id == *id
                            && dialog.owner_id.as_ref() == Some(&owner_session.user.id)
                            && dialog.members.len() == 3
                    })
                })
        },
    );
    let id = owner.selected_channel.clone().unwrap();
    owner.manage_group_dm(id.clone());
    owner.change_group_dm(Action::Rename {
        channel: id.clone(),
        name: "Нативная группа".into(),
    });
    wait_for(
        &mut owner,
        &mut events,
        "refresh the renamed group",
        |app, _| {
            app.direct
                .channels
                .iter()
                .any(|dialog| dialog.id == id && dialog.name.as_deref() == Some("Нативная группа"))
        },
    );
    owner.change_group_dm(Action::Transfer {
        channel: id.clone(),
        user: members[0].clone(),
    });
    wait_for(
        &mut owner,
        &mut events,
        "refresh the transferred owner",
        |app, _| {
            app.direct
                .channels
                .iter()
                .any(|dialog| dialog.id == id && dialog.owner_id.as_ref() == members.first())
        },
    );
    owner.change_group_dm(Action::Leave(id.clone()));
    wait_for(
        &mut owner,
        &mut events,
        "leave without retaining the group in the sidebar",
        |app, _| {
            !app.direct.groups.busy
                && app.selected_channel.is_none()
                && !app.direct.channels.iter().any(|dialog| dialog.id == id)
        },
    );
}
