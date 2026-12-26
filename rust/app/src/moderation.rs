use crate::i18n::t;
use eframe::egui::{self, RichText, ScrollArea, TextEdit, Ui};
use reqwest::Method;
use serde_json::{Value, json};

use crate::{
    App,
    api::{Api, ApiError, Session, User, read_json},
    ui::{DANGER, SECONDARY, semibold},
    ui_roster::{Member, Role, SpaceDetails},
    ui_style::{self, Icon},
};

const ADMINISTRATOR: u128 = 1 << 0;
const MANAGE_ROLES: u128 = 1 << 3;
const KICK_MEMBERS: u128 = 1 << 6;
const BAN_MEMBERS: u128 = 1 << 7;

struct Capabilities {
    held: u128,
    top: i32,
    superior: bool,
}

impl Capabilities {
    fn for_member(details: &SpaceDetails, actor: &User, target: &Member) -> Option<Self> {
        if target.user_id == actor.id || target.user_id == details.owner_id {
            return None;
        }
        let superior = actor.id == details.owner_id || actor.is_admin;
        let top = details
            .members
            .iter()
            .find(|member| member.user_id == actor.id)
            .map_or(0, |member| member.top_role_position(&details.id));
        if !superior && top <= target.top_role_position(&details.id) {
            return None;
        }
        let held = details
            .my_permissions
            .as_deref()
            .and_then(|bits| bits.parse().ok())
            .unwrap_or_default();
        let capability = Self {
            held,
            top,
            superior,
        };
        (capability.allowed(MANAGE_ROLES)
            || capability.allowed(KICK_MEMBERS)
            || capability.allowed(BAN_MEMBERS))
        .then_some(capability)
    }

    fn allowed(&self, permission: u128) -> bool {
        self.superior || self.held & ADMINISTRATOR != 0 || self.held & permission != 0
    }

    fn role_allowed(&self, details: &SpaceDetails, role: &Role, add: bool) -> bool {
        role.id != crate::federation::wire_id(&details.id)
            && self.allowed(MANAGE_ROLES)
            && (self.superior || role.position < self.top)
            && (!add
                || self.superior
                || self.held & ADMINISTRATOR != 0
                || role
                    .permissions
                    .as_deref()
                    .and_then(|bits| bits.parse::<u128>().ok())
                    .is_some_and(|bits| bits & !self.held == 0))
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    space: String,
    user: String,
}

#[derive(Clone)]
enum Action {
    Kick,
    Ban,
    Role { id: String, name: String, add: bool },
}

impl Action {
    fn title(&self) -> String {
        match self {
            Self::Kick => "Исключить из пространства".into(),
            Self::Ban => "Заблокировать в пространстве".into(),
            Self::Role { name, add, .. } => format!(
                "{} «{name}»",
                if *add {
                    "Назначить роль"
                } else {
                    "Снять роль"
                }
            ),
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    target: Option<Target>,
    action: Option<Action>,
    reason: String,
    busy: bool,
    error: Option<String>,
}

pub(crate) struct Update {
    target: Target,
    action: Action,
    result: Result<(), ApiError>,
}

pub(crate) fn available(app: &App, member: &Member) -> bool {
    let (Some(details), Some(session)) = (&app.space_details, app.space_session()) else {
        return false;
    };
    !app.loading_space_details && Capabilities::for_member(details, &session.user, member).is_some()
}

#[derive(Clone, Copy)]
pub(crate) enum MemberAction {
    Manage,
    Kick,
    Ban,
}

pub(crate) fn member_controls(ui: &mut Ui, app: &App, member: &Member) -> Option<MemberAction> {
    let access = Capabilities::for_member(
        app.space_details.as_ref()?,
        &app.space_session()?.user,
        member,
    )?;
    ui.spacing_mut().item_spacing.x = 18.;
    for (permission, label, action) in [
        (
            BAN_MEMBERS,
            t("spaces.settings.members.ban"),
            MemberAction::Ban,
        ),
        (
            KICK_MEMBERS,
            t("spaces.settings.members.kick"),
            MemberAction::Kick,
        ),
    ] {
        if access.allowed(permission)
            && ui
                .add(egui::Button::new(RichText::new(label).color(DANGER).size(12.)).frame(false))
                .clicked()
        {
            return Some(action);
        }
    }
    None
}

impl App {
    pub(crate) fn confirm_member_action(&mut self, user: String, action: MemberAction) {
        if self.moderation.busy {
            return;
        }
        self.open_moderation(user.clone());
        if self
            .moderation
            .target
            .as_ref()
            .is_some_and(|t| t.user == user)
        {
            self.moderation.action = match action {
                MemberAction::Manage => None,
                MemberAction::Kick => Some(Action::Kick),
                MemberAction::Ban => Some(Action::Ban),
            };
        }
    }

    pub(crate) fn open_moderation(&mut self, user: String) {
        let Some(details) = &self.space_details else {
            return;
        };
        if self.moderation.busy
            || !details
                .members
                .iter()
                .any(|member| member.user_id == user && available(self, member))
        {
            return;
        }
        self.moderation = State {
            target: Some(Target {
                space: details.id.clone(),
                user,
            }),
            ..State::default()
        };
    }

    fn submit_moderation(&mut self) {
        let (Some(session), Some(details), Some(target), Some(action)) = (
            self.space_session().cloned(),
            self.space_details.as_ref(),
            self.moderation.target.clone(),
            self.moderation.action.clone(),
        ) else {
            return;
        };
        if self.moderation.busy || details.id != target.space || self.loading_space_details {
            return;
        }
        let capability = details
            .members
            .iter()
            .find(|member| member.user_id == target.user)
            .and_then(|member| Capabilities::for_member(details, &session.user, member));
        let allowed = capability.is_some_and(|capability| match &action {
            Action::Kick => capability.allowed(KICK_MEMBERS),
            Action::Ban => capability.allowed(BAN_MEMBERS),
            Action::Role { id, add, .. } => details
                .roles
                .iter()
                .find(|role| role.id == *id)
                .is_some_and(|role| capability.role_allowed(details, role, *add)),
        });
        if !allowed {
            self.moderation.error = Some("Права на это действие изменились.".into());
            return;
        }
        self.moderation.busy = true;
        self.moderation.error = None;
        let reason = self.moderation.reason.trim().to_owned();
        let api = self.api.clone();
        self.launch(async move {
            let result = api.moderate(&session, &target, &action, &reason).await;
            crate::Update::Moderation(Update {
                target,
                action,
                result,
            })
        });
    }

    pub(crate) fn apply_moderation(&mut self, update: Update) {
        if self.moderation.target.as_ref() != Some(&update.target) {
            return;
        }
        self.moderation.busy = false;
        match update.result {
            Err(error) => self.moderation.error = Some(error.to_string()),
            Ok(()) => {
                self.moderation = State::default();
                if self.selected_space.as_deref() == Some(&update.target.space) {
                    if matches!(update.action, Action::Kick | Action::Ban)
                        && let Some(details) = &mut self.space_details
                    {
                        details
                            .members
                            .retain(|member| member.user_id != update.target.user);
                    }
                    self.load_channels(update.target.space);
                }
            }
        }
    }
}

impl Api {
    async fn moderate(
        &self,
        session: &Session,
        target: &Target,
        action: &Action,
        reason: &str,
    ) -> Result<(), ApiError> {
        let space = target.space.as_str();
        let user = target.user.as_str();
        let request = match action {
            Action::Kick => self.authorized(
                session,
                Method::DELETE,
                ["api", "spaces", space, "members", user],
            )?,
            Action::Ban => self
                .authorized(session, Method::POST, ["api", "spaces", space, "bans"])?
                .json(&json!({"userId": user, "reason": reason})),
            Action::Role { id, add: true, .. } => self
                .authorized(
                    session,
                    Method::POST,
                    ["api", "spaces", space, "members", user, "roles"],
                )?
                .json(&json!({"roleId": id})),
            Action::Role { id, add: false, .. } => self.authorized(
                session,
                Method::DELETE,
                ["api", "spaces", space, "members", user, "roles", id],
            )?,
        };
        read_json::<Value>(request).await.map(|_| ())
    }
}

pub(crate) fn render(ctx: &egui::Context, app: &mut App) {
    let Some(target) = &app.moderation.target else {
        return;
    };
    let details = app
        .space_details
        .as_ref()
        .filter(|details| details.id == target.space);
    let member = details.and_then(|details| {
        details
            .members
            .iter()
            .find(|member| member.user_id == target.user)
    });
    let capability =
        details
            .zip(member)
            .zip(app.space_session())
            .and_then(|((details, member), session)| {
                Capabilities::for_member(details, &session.user, member)
            });
    let state = &mut app.moderation;
    let mut submit = false;
    let dialog = egui::Modal::new(egui::Id::new("moderation"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 70.0).clamp(210.0, 390.0));
            let mut close = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Управление участником").font(semibold(18.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui_style::icon_button(
                        ui,
                        Icon::Close,
                        t("common.actions.close"),
                        [26.0, 26.0],
                        !state.busy,
                    )
                    .clicked();
                });
            });
            if let Some(member) = member {
                ui.add(egui::Label::new(RichText::new(member.name()).color(SECONDARY)).truncate());
            }
            if let Some(error) = &state.error {
                ui.label(RichText::new(error).color(DANGER));
            }
            if state.busy {
                ui.spinner();
            } else if let (Some(details), Some(member), Some(capability)) =
                (details, member, capability)
            {
                if let Some(action) = &state.action {
                    ui.label(action.title());
                    if matches!(action, Action::Ban) {
                        ui.add(
                            TextEdit::singleline(&mut state.reason)
                                .hint_text("Причина (необязательно)")
                                .char_limit(180)
                                .desired_width(f32::INFINITY),
                        );
                    }
                    ui.horizontal(|ui| {
                        if ui.button(t("common.navigation.back")).clicked() {
                            state.action = None;
                            state.error = None;
                        }
                        submit = ui_style::primary(
                            ui,
                            t("common.actions.confirm"),
                            state.action.is_some() && !app.loading_space_details,
                        )
                        .clicked();
                    });
                } else {
                    role_actions(ui, state, details, member, &capability);
                    for (allowed, label, action) in [
                        (
                            capability.allowed(KICK_MEMBERS),
                            "Исключить из пространства",
                            Action::Kick,
                        ),
                        (
                            capability.allowed(BAN_MEMBERS),
                            "Заблокировать в пространстве",
                            Action::Ban,
                        ),
                    ] {
                        if allowed && ui.button(RichText::new(label).color(DANGER)).clicked() {
                            state.action = Some(action);
                        }
                    }
                }
            } else {
                ui.label("Действия с этим участником недоступны.");
            }
            close
        });
    if !state.busy && (dialog.inner || dialog.should_close()) {
        *state = State::default();
    } else if submit {
        app.submit_moderation();
    }
}

fn role_actions(
    ui: &mut Ui,
    state: &mut State,
    details: &SpaceDetails,
    member: &Member,
    capability: &Capabilities,
) {
    if !capability.allowed(MANAGE_ROLES) {
        return;
    }
    ui.label(RichText::new(t("social.profile.roles")).font(semibold(14.0)));
    let mut roles: Vec<_> = details
        .roles
        .iter()
        .filter_map(|role| {
            let add = !member.has_role(&role.id);
            capability
                .role_allowed(details, role, add)
                .then_some((role, add))
        })
        .collect();
    roles.sort_by_key(|(role, _)| std::cmp::Reverse(role.position));
    if roles.is_empty() {
        ui.label(RichText::new("Нет доступных ролей").color(SECONDARY));
    }
    ScrollArea::vertical()
        .id_salt("moderation-roles")
        .max_height(155.0)
        .show(ui, |ui| {
            for (role, add) in roles {
                if ui
                    .button(format!(
                        "{} · {}",
                        if add {
                            "Назначить"
                        } else {
                            "Снять"
                        },
                        role.name
                    ))
                    .clicked()
                {
                    state.action = Some(Action::Role {
                        id: role.id.clone(),
                        name: role.name.clone(),
                        add,
                    });
                }
            }
        });
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_member_moderation() {
    use std::{
        collections::HashSet,
        time::{SystemTime, UNIX_EPOCH},
    };

    use crate::{
        api::Space,
        server_smoke::{required_env, wait_for},
    };

    let server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    assert!(server.starts_with("http://127.0.0.1:"));
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let mut owner = App::new(&egui::Context::default()).unwrap();
    owner.server.clone_from(&server);
    owner.username = format!("mod_{stamp:x}");
    owner.password = format!("Isolated_moderator_{stamp}");
    owner.registering = true;
    owner.login();
    let mut events = HashSet::new();
    wait_for(
        &mut owner,
        &mut events,
        "register a local moderation owner",
        |app, _| app.socket_ready,
    );
    let session = owner.session.clone().unwrap();

    let (space, role, peer, invite) = owner.runtime.block_on(async {
        let api = &owner.api;
        let peer = api
            .register(
                &server,
                &format!("member_{stamp:x}"),
                &format!("Isolated_member_{stamp}"),
                None,
            )
            .await
            .unwrap();
        let create = api
            .authorized(&session, Method::POST, ["api", "spaces"])
            .unwrap()
            .json(&json!({"name": "Проверка управления участниками"}));
        let space: Space = read_json(create).await.unwrap();
        let invite: Value = read_json(
            api.authorized(
                &session,
                Method::POST,
                ["api", "spaces", &space.id, "invite"],
            )
            .unwrap(),
        )
        .await
        .unwrap();
        let invite = invite["inviteCode"].as_str().unwrap().to_owned();
        let role: Role = read_json(
            api.authorized(
                &session,
                Method::POST,
                ["api", "spaces", &space.id, "roles"],
            )
            .unwrap()
            .json(&json!({"name": "Проверочная роль", "permissions": "0"})),
        )
        .await
        .unwrap();
        let _: Space = read_json(
            api.authorized(&peer, Method::POST, ["api", "spaces", "join"])
                .unwrap()
                .json(&json!({"inviteCode": invite})),
        )
        .await
        .unwrap();
        (space, role, peer, invite)
    });

    owner.select_space(space.id.clone());
    wait_for(
        &mut owner,
        &mut events,
        "fetch roles and members for moderation",
        |app, _| {
            app.space_details.as_ref().is_some_and(|details| {
                available(
                    app,
                    details
                        .members
                        .iter()
                        .find(|member| member.user_id == peer.user.id)
                        .unwrap(),
                )
            })
        },
    );
    for add in [true, false] {
        owner.open_moderation(peer.user.id.clone());
        owner.moderation.action = Some(Action::Role {
            id: role.id.clone(),
            name: role.name.clone(),
            add,
        });
        owner.submit_moderation();
        wait_for(
            &mut owner,
            &mut events,
            "refresh the role after confirmation",
            |app, _| {
                app.moderation.target.is_none()
                    && !app.loading_space_details
                    && app
                        .space_details
                        .as_ref()
                        .and_then(|details| {
                            details
                                .members
                                .iter()
                                .find(|member| member.user_id == peer.user.id)
                        })
                        .is_some_and(|member| member.has_role(&role.id) == add)
            },
        );
    }

    owner.open_moderation(peer.user.id.clone());
    owner.moderation.action = Some(Action::Kick);
    owner.submit_moderation();
    wait_for(
        &mut owner,
        &mut events,
        "remove the confirmed member from the roster",
        |app, _| {
            app.moderation.target.is_none()
                && !app.loading_space_details
                && app.space_details.as_ref().is_some_and(|details| {
                    details
                        .members
                        .iter()
                        .all(|member| member.user_id != peer.user.id)
                })
        },
    );
    let join = || {
        owner
            .api
            .authorized(&peer, Method::POST, ["api", "spaces", "join"])
            .unwrap()
            .json(&json!({"inviteCode": invite}))
    };
    owner.runtime.block_on(read_json::<Space>(join())).unwrap();
    wait_for(
        &mut owner,
        &mut events,
        "receive the rejoined member",
        |app, _| {
            app.space_details.as_ref().is_some_and(|details| {
                details
                    .members
                    .iter()
                    .any(|member| member.user_id == peer.user.id)
            })
        },
    );
    owner.open_moderation(peer.user.id.clone());
    owner.moderation.action = Some(Action::Ban);
    owner.moderation.reason = "Изолированная проверка блокировки".into();
    owner.submit_moderation();
    wait_for(
        &mut owner,
        &mut events,
        "finish the confirmed ban",
        |app, _| app.moderation.target.is_none(),
    );
    let retry = owner
        .api
        .authorized(&peer, Method::POST, ["api", "spaces", "join"])
        .unwrap()
        .json(&json!({"inviteCode": invite}));
    assert!(matches!(
        owner.runtime.block_on(read_json::<Space>(retry)),
        Err(ApiError::Rejected { status: 403, .. })
    ));
}
