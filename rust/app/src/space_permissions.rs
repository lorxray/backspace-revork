use crate::i18n::t;
use eframe::egui::{self, Button, ComboBox, Id, RichText, ScrollArea, TextEdit, Ui};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    App,
    api::{Api, ApiError, Session, read_json},
    federation::wire_id,
    ui::{DANGER, SECONDARY, semibold},
    ui_roster::{Role, SpaceDetails},
    ui_style::{self, Icon},
};

const ADMINISTRATOR: u128 = 1 << 0;
const VIEW_CHANNEL: u128 = 1 << 1;
const MANAGE_ROLES: u128 = 1 << 3;
const NO_OVERRIDE_VERSION: &str = "none";

struct Permission {
    bit: u128,
    key: &'static str,
    label: &'static str,
    scope: Scope,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Space,
    Channel,
    Voice,
}

const PERMISSIONS: &[Permission] = &[
    permission(
        0,
        "ADMINISTRATOR",
        "spaces.permissions.names.administrator",
        Scope::Space,
    ),
    permission(
        1,
        "VIEW_CHANNEL",
        "spaces.permissions.names.viewChannel",
        Scope::Channel,
    ),
    permission(
        2,
        "MANAGE_CHANNELS",
        "spaces.permissions.names.manageChannels",
        Scope::Channel,
    ),
    permission(
        3,
        "MANAGE_ROLES",
        "spaces.permissions.names.manageRoles",
        Scope::Space,
    ),
    permission(
        4,
        "MANAGE_SPACE",
        "spaces.permissions.names.manageSpace",
        Scope::Space,
    ),
    permission(
        5,
        "CREATE_INVITE",
        "spaces.permissions.names.createInvite",
        Scope::Channel,
    ),
    permission(
        6,
        "KICK_MEMBERS",
        "spaces.permissions.names.kickMembers",
        Scope::Space,
    ),
    permission(
        7,
        "BAN_MEMBERS",
        "spaces.permissions.names.banMembers",
        Scope::Space,
    ),
    permission(
        10,
        "SEND_MESSAGES",
        "spaces.permissions.names.sendMessages",
        Scope::Channel,
    ),
    permission(
        11,
        "MANAGE_MESSAGES",
        "spaces.permissions.names.manageMessages",
        Scope::Channel,
    ),
    permission(
        12,
        "ATTACH_FILES",
        "spaces.permissions.names.attachFiles",
        Scope::Channel,
    ),
    permission(
        13,
        "READ_MESSAGE_HISTORY",
        "spaces.permissions.names.readMessageHistory",
        Scope::Channel,
    ),
    permission(
        14,
        "ADD_REACTIONS",
        "spaces.permissions.names.addReactions",
        Scope::Channel,
    ),
    permission(
        15,
        "MENTION_EVERYONE",
        "spaces.permissions.names.mentionEveryone",
        Scope::Channel,
    ),
    permission(
        20,
        "CONNECT",
        "spaces.permissions.names.connect",
        Scope::Voice,
    ),
    permission(21, "SPEAK", "spaces.permissions.names.speak", Scope::Voice),
    permission(
        22,
        "MUTE_MEMBERS",
        "spaces.permissions.names.muteMembers",
        Scope::Voice,
    ),
    permission(
        23,
        "DEAFEN_MEMBERS",
        "spaces.permissions.names.deafenMembers",
        Scope::Voice,
    ),
    permission(
        24,
        "MOVE_MEMBERS",
        "spaces.permissions.names.moveMembers",
        Scope::Voice,
    ),
    permission(
        25,
        "STREAM",
        "spaces.permissions.names.stream",
        Scope::Voice,
    ),
    permission(
        26,
        "DISCONNECT_MEMBERS",
        "spaces.permissions.names.disconnectMembers",
        Scope::Voice,
    ),
];

const fn permission(
    shift: u32,
    key: &'static str,
    label: &'static str,
    scope: Scope,
) -> Permission {
    Permission {
        bit: 1 << shift,
        key,
        label,
        scope,
    }
}

fn parse_bits(value: &str) -> Option<u128> {
    let value = value.trim();
    if value.is_empty() {
        return Some(0);
    }
    if value.starts_with('-') {
        let number = value.parse::<i128>().ok()?;
        let known_bits = PERMISSIONS
            .iter()
            .fold(0, |all, permission| all | permission.bit);
        return Some(number as u128 & known_bits);
    }
    let lower = value.to_ascii_lowercase();
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(number) = lower.strip_prefix(prefix) {
            return u128::from_str_radix(number, radix).ok();
        }
    }
    if value.starts_with('[') {
        let keys = serde_json::from_str::<Vec<Value>>(value).ok()?;
        return Some(PERMISSIONS.iter().fold(0, |bits, permission| {
            if keys.iter().any(|key| key.as_str() == Some(permission.key)) {
                bits | permission.bit
            } else {
                bits
            }
        }));
    }
    value.parse().ok()
}

fn role_version(bits: u128) -> String {
    let hash = format!("role:{bits}")
        .bytes()
        .fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        });
    format!("{hash:016x}")
}

struct Access<'a> {
    details: &'a SpaceDetails,
    actor: &'a str,
    top: i32,
    superior: bool,
    held: u128,
}

impl<'a> Access<'a> {
    fn new(app: &'a App) -> Option<Self> {
        let details = app.space_details.as_ref()?;
        let actor = &app.space_session()?.user;
        let held = details
            .my_permissions
            .as_deref()
            .and_then(parse_bits)
            .unwrap_or_default();
        let superior = actor.id == details.owner_id || actor.is_admin;
        let top = details
            .members
            .iter()
            .find(|member| member.user_id == actor.id)
            .map_or(0, |member| member.top_role_position(wire_id(&details.id)));
        if !superior && held & (MANAGE_ROLES | ADMINISTRATOR) == 0 {
            return None;
        }
        let held = if superior || held & ADMINISTRATOR != 0 {
            u128::MAX
        } else {
            held
        };
        Some(Self {
            details,
            actor: &actor.id,
            top,
            superior,
            held,
        })
    }

    fn rank(&self, position: i32) -> bool {
        self.superior || position < self.top
    }

    fn move_role(&self, role: &Role, anchor: &Role, above: bool) -> Option<Request> {
        let everyone = wire_id(&self.details.id);
        if role.id == everyone
            || anchor.id == everyone
            || role.id == anchor.id
            || !self.rank(role.position)
            || !self.rank(anchor.position)
        {
            return None;
        }
        let mut fields = json!({"position": anchor.position});
        fields[if above { "above" } else { "below" }] = json!(anchor.id);
        Some(Request::EditRole {
            id: role.id.clone(),
            fields,
        })
    }

    fn target(&self, target: &OverrideTarget) -> bool {
        match target.kind {
            OverrideKind::Role => self
                .details
                .roles
                .iter()
                .find(|role| role.id == target.id)
                .is_some_and(|role| self.rank(role.position)),
            OverrideKind::Member => {
                target.id == self.actor
                    || self
                        .details
                        .members
                        .iter()
                        .find(|member| member.user_id == target.id)
                        .is_some_and(|member| {
                            member.user_id != self.details.owner_id
                                && self.rank(member.top_role_position(wire_id(&self.details.id)))
                        })
            }
        }
    }
}

pub(crate) fn available(app: &App) -> bool {
    !app.loading_space_details && Access::new(app).is_some()
}

#[derive(Clone, PartialEq, Eq)]
enum Page {
    Roles,
    Overrides(Entity),
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Entity {
    id: String,
    label: String,
    kind: EntityKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntityKind {
    Channel { voice: bool },
    Category,
}

impl Entity {
    pub(crate) fn channel(channel: &crate::api::Channel) -> Self {
        Self {
            id: channel.id.clone(),
            label: channel.name.clone(),
            kind: EntityKind::Channel {
                voice: channel.kind == "voice",
            },
        }
    }

    pub(crate) fn category(category: &crate::ui_roster::ChannelCategory) -> Self {
        Self {
            id: category.id.clone(),
            label: category.name.clone(),
            kind: EntityKind::Category,
        }
    }

    fn route(&self) -> [&str; 4] {
        let entity = match self.kind {
            EntityKind::Channel { .. } => "channels",
            EntityKind::Category => "categories",
        };
        ["api", entity, &self.id, "overrides"]
    }

    fn shows(&self, scope: Scope) -> bool {
        match scope {
            Scope::Space => false,
            Scope::Channel => true,
            Scope::Voice => !matches!(self.kind, EntityKind::Channel { voice: false }),
        }
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum OverrideKind {
    Role,
    Member,
}

impl OverrideKind {
    fn key(self) -> &'static str {
        match self {
            Self::Role => "role",
            Self::Member => "member",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Role => "Роль",
            Self::Member => t("native.member"),
        }
    }
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct OverrideTarget {
    #[serde(rename = "targetType")]
    kind: OverrideKind,
    #[serde(rename = "targetId")]
    id: String,
}

#[derive(Deserialize)]
struct OverrideRow {
    #[serde(flatten)]
    target: OverrideTarget,
    allow: String,
    deny: String,
    version: Option<String>,
}

#[derive(Clone)]
struct OverrideDraft {
    target: OverrideTarget,
    label: String,
    original: Option<(u128, u128)>,
    version: Option<String>,
    allow: u128,
    deny: u128,
    confirming_delete: bool,
}

#[derive(Clone)]
struct RoleDraft {
    role: String,
    name: String,
    color: String,
    original_name: String,
    original_color: String,
    original: Option<u128>,
    permissions: u128,
    confirming_delete: bool,
}

impl RoleDraft {
    fn from_role(role: &Role) -> Self {
        let original = role.permissions.as_deref().and_then(parse_bits);
        Self {
            role: role.id.clone(),
            name: role.name.clone(),
            color: role.color.clone(),
            original_name: role.name.clone(),
            original_color: role.color.clone(),
            permissions: original.unwrap_or_default(),
            original,
            confirming_delete: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    dialog: Option<Dialog>,
}

struct Dialog {
    space: String,
    page: Page,
    busy: bool,
    error: Option<String>,
    role_name: String,
    role: Option<RoleDraft>,
    overrides: Option<Vec<OverrideRow>>,
    override_draft: Option<OverrideDraft>,
    target_search: String,
}

enum Request {
    CreateRole(String),
    EditRole { id: String, fields: Value },
    DeleteRole(String),
    List(Entity),
    PutOverride(Entity, OverrideDraft),
    DeleteOverride(Entity, OverrideDraft),
}

pub(crate) struct Updated {
    space: String,
    page: Page,
    result: Result<Outcome, ApiError>,
}

enum Outcome {
    Roles,
    Overrides(Vec<OverrideRow>),
    OverrideSaved(OverrideRow),
    OverrideRemoved(OverrideTarget),
}

impl Request {
    async fn execute(self, api: &Api, session: &Session, space: &str) -> Result<Outcome, ApiError> {
        let role_path = ["api", "spaces", space, "roles"];
        match self {
            Self::CreateRole(name) => {
                let request = api
                    .authorized(session, Method::POST, role_path)?
                    .json(&json!({"name": name}));
                read_json::<Value>(request).await?;
            }
            Self::EditRole { id, fields } => {
                let request = api
                    .authorized(
                        session,
                        Method::PATCH,
                        role_path.into_iter().chain([id.as_str()]),
                    )?
                    .json(&fields);
                read_json::<Value>(request).await?;
            }
            Self::DeleteRole(id) => {
                let request = api.authorized(
                    session,
                    Method::DELETE,
                    role_path.into_iter().chain([id.as_str()]),
                )?;
                read_json::<Value>(request).await?;
            }
            Self::List(entity) => return list_overrides(api, session, &entity).await,
            Self::PutOverride(entity, draft) => {
                let mut payload = json!({
                    "targetType": draft.target.kind.key(),
                    "targetId": draft.target.id,
                    "allow": draft.allow.to_string(),
                    "deny": draft.deny.to_string(),
                });
                if let Some(version) = draft.version {
                    payload["version"] = json!(version);
                }
                let request = api
                    .authorized(session, Method::PUT, entity.route())?
                    .json(&payload);
                #[derive(Deserialize)]
                struct Saved {
                    version: Option<String>,
                }
                let saved: Saved = read_json(request).await?;
                return Ok(Outcome::OverrideSaved(OverrideRow {
                    target: draft.target,
                    allow: draft.allow.to_string(),
                    deny: draft.deny.to_string(),
                    version: saved.version,
                }));
            }
            Self::DeleteOverride(entity, draft) => {
                let target = [draft.target.kind.key(), draft.target.id.as_str()];
                let mut request = api.authorized(
                    session,
                    Method::DELETE,
                    entity.route().into_iter().chain(target),
                )?;
                if let Some(version) = draft.version.as_deref() {
                    request = request.query(&[("version", version)]);
                }
                read_json::<Value>(request).await?;
                return Ok(Outcome::OverrideRemoved(draft.target));
            }
        }
        Ok(Outcome::Roles)
    }
}

async fn list_overrides(
    api: &Api,
    session: &Session,
    entity: &Entity,
) -> Result<Outcome, ApiError> {
    read_json(api.authorized(session, Method::GET, entity.route())?)
        .await
        .map(Outcome::Overrides)
}

impl App {
    pub(crate) fn open_roles(&mut self) {
        self.open_permissions(Page::Roles);
    }

    pub(crate) fn open_overrides(&mut self, entity: Entity) {
        if self.open_permissions(Page::Overrides(entity.clone())) {
            self.submit_permissions(Request::List(entity));
        }
    }

    fn open_permissions(&mut self, page: Page) -> bool {
        let Some(space) = self.selected_space.clone().filter(|_| available(self)) else {
            return false;
        };
        if self
            .space_permissions
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.busy)
        {
            return false;
        }
        self.space_permissions.dialog = Some(Dialog {
            space,
            page,
            busy: false,
            error: None,
            role_name: String::new(),
            role: None,
            overrides: None,
            override_draft: None,
            target_search: String::new(),
        });
        true
    }

    fn submit_permissions(&mut self, request: Request) {
        let Some(dialog) = &self.space_permissions.dialog else {
            return;
        };
        if dialog.busy || self.selected_space.as_deref() != Some(&dialog.space) {
            return;
        }
        let Some(session) = self.session_for_space(&dialog.space).cloned() else {
            return;
        };
        let space = dialog.space.clone();
        let page = dialog.page.clone();
        let Some(dialog) = &mut self.space_permissions.dialog else {
            return;
        };
        dialog.busy = true;
        dialog.error = None;
        let api = self.api.clone();
        self.launch(async move {
            let result = request.execute(&api, &session, &space).await;
            crate::Update::PermissionEditor(Updated {
                space,
                page,
                result,
            })
        });
    }

    pub(crate) fn apply_permission_editor(&mut self, update: Updated) {
        let Some(dialog) = &mut self.space_permissions.dialog else {
            return;
        };
        if dialog.space != update.space || dialog.page != update.page {
            return;
        }
        dialog.busy = false;
        match update.result {
            Ok(Outcome::Roles) => {
                dialog.role = None;
                dialog.role_name.clear();
                self.load_channels(update.space);
            }
            Ok(Outcome::Overrides(rows)) => {
                dialog.overrides = Some(rows);
                dialog.override_draft = None;
            }
            Ok(Outcome::OverrideSaved(row)) => {
                let rows = dialog.overrides.get_or_insert_with(Vec::new);
                rows.retain(|current| current.target != row.target);
                rows.push(row);
                dialog.override_draft = None;
                self.load_channels(update.space);
            }
            Ok(Outcome::OverrideRemoved(target)) => {
                if let Some(rows) = &mut dialog.overrides {
                    rows.retain(|row| row.target != target);
                }
                dialog.override_draft = None;
                self.load_channels(update.space);
            }
            Err(ApiError::Rejected { code, .. }) if code == "role_permissions_conflict" => {
                dialog.error =
                    Some("Права роли уже изменились. Откройте свежую версию роли.".into());
                dialog.role = None;
                self.load_channels(update.space);
            }
            Err(ApiError::Rejected { code, .. }) if code == "overrides_conflict" => {
                dialog.error = Some(
                    "Права уже изменились. Обновите список перед следующим изменением.".into(),
                );
                dialog.override_draft = None;
                dialog.overrides = None;
            }
            Err(error) => dialog.error = Some(error.to_string()),
        }
    }
}

pub(crate) fn render(ctx: &egui::Context, app: &mut App) {
    let Some(mut dialog) = app.space_permissions.dialog.take() else {
        return;
    };
    if app.selected_space.as_deref() != Some(&dialog.space) {
        return;
    }
    let access = Access::new(app);
    let response = egui::Modal::new(Id::new("space-permissions"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 70.0).clamp(240.0, 575.0));
            let (title, overrides) = match &dialog.page {
                Page::Roles => ("Роли пространства".into(), None),
                Page::Overrides(entity) => {
                    (format!("Права · {}", entity.label), Some(entity.clone()))
                }
            };
            let mut close = false;
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(title).font(semibold(18.0))).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui_style::icon_button(
                        ui,
                        Icon::Close,
                        t("common.actions.close"),
                        [26.0, 26.0],
                        !dialog.busy,
                    )
                    .clicked();
                });
            });
            if let Some(error) = &dialog.error {
                ui.label(RichText::new(error).color(DANGER));
            }
            if dialog.busy || app.loading_space_details {
                ui.spinner();
                return (close, None);
            }
            let Some(access) = &access else {
                ui.label("Права на управление ролями недоступны.");
                return (close, None);
            };
            let request = ScrollArea::vertical()
                .id_salt("space-permissions-scroll")
                .max_height((ctx.content_rect().height() - 155.0).clamp(150.0, 515.0))
                .show(ui, |ui| {
                    if let Some(entity) = &overrides {
                        override_editor(ui, &mut dialog, access, entity)
                    } else {
                        role_editor(ui, &mut dialog, access)
                    }
                })
                .inner;
            (close, request)
        });
    let dismissed = response.should_close();
    let (close, request) = response.inner;
    if !dialog.busy && (close || dismissed) {
        return;
    }
    app.space_permissions.dialog = Some(dialog);
    if let Some(request) = request {
        app.submit_permissions(request);
    }
}

fn role_editor(ui: &mut Ui, dialog: &mut Dialog, access: &Access<'_>) -> Option<Request> {
    if let Some(draft) = &mut dialog.role {
        if ui.button("К списку ролей").clicked() {
            dialog.role = None;
            dialog.error = None;
            return None;
        }
        return role_fields(ui, draft, access);
    }
    let can_create = access.rank(1);
    let create = ui
        .horizontal(|ui| {
            let width = (ui.available_width() - 90.0).max(85.0);
            ui.add_enabled(
                can_create,
                TextEdit::singleline(&mut dialog.role_name)
                    .hint_text("Название новой роли")
                    .char_limit(100)
                    .desired_width(width),
            );
            ui.add_enabled(
                can_create && !dialog.role_name.trim().is_empty(),
                Button::new(t("spaces.create.submit")),
            )
            .clicked()
        })
        .inner;
    if create {
        return Some(Request::CreateRole(dialog.role_name.trim().into()));
    }
    let mut roles: Vec<_> = access.details.roles.iter().collect();
    roles.sort_by_key(|role| std::cmp::Reverse(role.position));
    for (index, role) in roles.iter().enumerate() {
        let may_edit = access.rank(role.position);
        let mut request = None;
        ui.push_id(&role.id, |ui| {
            ui.horizontal(|ui| {
                if ui.button(&role.name).clicked() {
                    dialog.role = Some(RoleDraft::from_role(role));
                    dialog.error = None;
                }
                if role.id == wire_id(&dialog.space) || !may_edit {
                    return;
                }
                for (caption, neighbor, above) in [
                    (
                        "↑",
                        index.checked_sub(1).and_then(|i| roles.get(i).copied()),
                        true,
                    ),
                    ("↓", roles.get(index + 1).copied(), false),
                ] {
                    let movement =
                        neighbor.and_then(|anchor| access.move_role(role, anchor, above));
                    if ui
                        .add_enabled(movement.is_some(), Button::new(caption))
                        .clicked()
                    {
                        request = movement;
                    }
                }
            });
        });
        if request.is_some() {
            return request;
        }
    }
    None
}

fn role_fields(ui: &mut Ui, draft: &mut RoleDraft, access: &Access<'_>) -> Option<Request> {
    let Some(role) = access
        .details
        .roles
        .iter()
        .find(|role| role.id == draft.role)
    else {
        ui.label("Роль больше не существует.");
        return None;
    };
    let allowed = access.rank(role.position);
    let everyone = draft.role == wire_id(&access.details.id);
    if !allowed {
        ui.label(RichText::new("Эта роль находится на вашем уровне или выше.").color(SECONDARY));
    }
    ui.add_enabled(
        allowed && !everyone,
        TextEdit::singleline(&mut draft.name)
            .hint_text(t("admin.invites.form.name"))
            .char_limit(100),
    );
    ui.add_enabled(
        allowed && !everyone,
        TextEdit::singleline(&mut draft.color)
            .hint_text("#RRGGBB")
            .char_limit(7),
    );
    ui.separator();
    for permission in PERMISSIONS {
        let mut value = draft.permissions & permission.bit != 0;
        let editable = draft.original.is_some() && allowed && access.held & permission.bit != 0;
        if ui
            .add_enabled(
                editable,
                egui::Checkbox::new(&mut value, t(permission.label)),
            )
            .changed()
        {
            if value {
                draft.permissions |= permission.bit;
            } else {
                draft.permissions &= !permission.bit;
            }
        }
    }
    let mut fields = json!({});
    if !everyone && draft.name.trim() != draft.original_name {
        fields["name"] = json!(draft.name.trim());
    }
    if !everyone && draft.color != draft.original_color {
        fields["color"] = json!(draft.color);
    }
    if let Some(original) = draft
        .original
        .filter(|original| *original != draft.permissions)
    {
        fields["permissions"] = json!(draft.permissions.to_string());
        fields["permissionsVersion"] = json!(role_version(original));
    }
    let valid_color = draft
        .color
        .strip_prefix('#')
        .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let has_changes = fields.as_object().is_some_and(|fields| !fields.is_empty());
    let can_save =
        allowed && has_changes && (everyone || valid_color && !draft.name.trim().is_empty());
    if ui_style::primary(ui, "Сохранить роль", can_save).clicked() {
        return Some(Request::EditRole {
            id: draft.role.clone(),
            fields,
        });
    }
    let can_delete =
        allowed && !everyone && draft.original.is_some_and(|bits| bits & !access.held == 0);
    if can_delete {
        if draft.confirming_delete {
            ui.label("Удалить роль и снять её со всех участников?");
            if ui
                .button(RichText::new(t("chat.message.actions.confirmDelete")).color(DANGER))
                .clicked()
            {
                return Some(Request::DeleteRole(draft.role.clone()));
            }
            if ui.button(t("common.actions.cancel")).clicked() {
                draft.confirming_delete = false;
            }
        } else if ui
            .button(RichText::new(t("spaces.roles.delete")).color(DANGER))
            .clicked()
        {
            draft.confirming_delete = true;
        }
    }
    None
}

fn override_editor(
    ui: &mut Ui,
    dialog: &mut Dialog,
    access: &Access<'_>,
    entity: &Entity,
) -> Option<Request> {
    if let Some(draft) = &mut dialog.override_draft {
        if ui.button("К списку правил").clicked() {
            dialog.override_draft = None;
            dialog.error = None;
            return None;
        }
        return override_fields(ui, draft, access, entity);
    }
    if ui.button("Обновить список").clicked() {
        return Some(Request::List(entity.clone()));
    }
    let Some(rows) = &dialog.overrides else {
        return None;
    };
    ui.add(
        TextEdit::singleline(&mut dialog.target_search)
            .hint_text("Найти участника или роль")
            .desired_width(f32::INFINITY)
            .char_limit(100),
    );
    let search = dialog.target_search.trim().to_lowercase();
    let roles = access.details.roles.iter().map(|role| {
        (
            OverrideTarget {
                kind: OverrideKind::Role,
                id: role.id.clone(),
            },
            role.name.as_str(),
        )
    });
    let members = access.details.members.iter().map(|member| {
        (
            OverrideTarget {
                kind: OverrideKind::Member,
                id: member.user_id.clone(),
            },
            member.name(),
        )
    });
    for (target, name) in roles.chain(members) {
        if !name.to_lowercase().contains(&search) {
            continue;
        }
        let row = rows.iter().find(|row| row.target == target);
        let label = format!("{} · {name}", target.kind.label());
        let caption = if row.is_some() {
            format!("{label} · Правило задано")
        } else {
            label.clone()
        };
        if ui
            .add_enabled(
                access.target(&target) || row.is_some(),
                Button::new(caption),
            )
            .clicked()
        {
            let original =
                row.and_then(|row| Some((parse_bits(&row.allow)?, parse_bits(&row.deny)?)));
            if row.is_some() && original.is_none() {
                dialog.error = Some("Сервер вернул неизвестный формат прав.".into());
                continue;
            }
            let (allow, deny) = original.unwrap_or_default();
            dialog.override_draft = Some(OverrideDraft {
                target,
                label,
                original,
                allow,
                deny,
                version: row.map_or(Some(NO_OVERRIDE_VERSION.into()), |row| row.version.clone()),
                confirming_delete: false,
            });
            dialog.error = None;
        }
    }
    None
}

fn override_fields(
    ui: &mut Ui,
    draft: &mut OverrideDraft,
    access: &Access<'_>,
    entity: &Entity,
) -> Option<Request> {
    ui.label(RichText::new(&draft.label).font(semibold(15.0)));
    let allowed = access.target(&draft.target);
    ui.label(
        RichText::new("По умолчанию — использовать разрешения пространства или категории.")
            .color(SECONDARY),
    );
    for permission in PERMISSIONS
        .iter()
        .filter(|permission| entity.shows(permission.scope))
    {
        let can_change = allowed && access.held & permission.bit != 0;
        let mut choice = if draft.deny & permission.bit != 0 {
            Decision::Deny
        } else if draft.allow & permission.bit != 0 {
            Decision::Allow
        } else {
            Decision::Inherit
        };
        let previous = choice;
        ui.horizontal(|ui| {
            ui.add_enabled_ui(can_change, |ui| {
                ComboBox::from_id_salt(permission.key)
                    .width(122.0)
                    .selected_text(choice.label())
                    .show_ui(ui, |ui| {
                        for option in [Decision::Inherit, Decision::Allow, Decision::Deny] {
                            ui.selectable_value(&mut choice, option, option.label());
                        }
                    });
            });
            ui.label(t(permission.label));
        });
        if choice != previous {
            draft.allow &= !permission.bit;
            draft.deny &= !permission.bit;
            match choice {
                Decision::Allow => draft.allow |= permission.bit,
                Decision::Deny => draft.deny |= permission.bit,
                Decision::Inherit => {}
            }
        }
    }
    let original = draft.original.unwrap_or_default();
    if draft.target.kind == OverrideKind::Role
        && draft.target.id == wire_id(&access.details.id)
        && original.1 & VIEW_CHANNEL != 0
        && draft.deny & VIEW_CHANNEL == 0
    {
        ui.label(RichText::new("После сохранения канал или категория станут видимы всем участникам с правом просмотра.").color(DANGER));
    }
    let bits = (draft.allow, draft.deny);
    if ui_style::primary(ui, "Сохранить права", allowed && bits != original).clicked()
    {
        return Some(Request::PutOverride(entity.clone(), draft.clone()));
    }
    if draft.original.is_some() && allowed && (original.0 | original.1) & !access.held == 0 {
        if draft.confirming_delete {
            ui.label("Удалить правило и вернуть разрешения по умолчанию?");
            if ui
                .button(RichText::new(t("chat.message.actions.confirmDelete")).color(DANGER))
                .clicked()
            {
                return Some(Request::DeleteOverride(entity.clone(), draft.clone()));
            }
            if ui.button(t("common.actions.cancel")).clicked() {
                draft.confirming_delete = false;
            }
        } else if ui
            .button(RichText::new("Удалить правило").color(DANGER))
            .clicked()
        {
            draft.confirming_delete = true;
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decision {
    Inherit,
    Allow,
    Deny,
}

impl Decision {
    fn label(self) -> &'static str {
        match self {
            Self::Inherit => t("common.states.default"),
            Self::Allow => t("spaces.permissions.tristate.allow"),
            Self::Deny => t("spaces.permissions.tristate.deny"),
        }
    }
}

#[test]
fn permissions_use_server_bit_assignments_and_versions() {
    assert_eq!(
        parse_bits(r#"["VIEW_CHANNEL", "SEND_MESSAGES", "UNKNOWN"]"#),
        Some((1 << 1) | (1 << 10))
    );
    assert_eq!(parse_bits("0x22"), Some(34));
    assert_eq!(parse_bits("-2").unwrap() & ADMINISTRATOR, 0);
    assert_eq!(role_version(0), "39ed472f7cc3842b");
}

#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_role_and_channel_permission_editors() {
    use std::collections::HashSet;

    use crate::server_smoke::{required_env, wait_for};
    let mut app = App::new(&egui::Context::default()).unwrap();
    app.server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    assert!(app.server.starts_with("http://127.0.0.1:"));
    app.username = required_env("BACKSPACE_NATIVE_TEST_USERNAME");
    app.password = required_env("BACKSPACE_NATIVE_TEST_PASSWORD");
    let mut events = HashSet::new();
    app.login();
    wait_for(
        &mut app,
        &mut events,
        "load permission editors",
        |app, _| app.socket_ready && available(app),
    );

    let role_name = "Проверка редактора ролей";
    app.open_roles();
    app.submit_permissions(Request::CreateRole(role_name.into()));
    wait_for(&mut app, &mut events, "create a role", |app, _| {
        app.space_details
            .as_ref()
            .is_some_and(|details| details.roles.iter().any(|role| role.name == role_name))
            && !app.loading_space_details
    });
    let role = app
        .space_details
        .as_ref()
        .unwrap()
        .roles
        .iter()
        .find(|role| role.name == role_name)
        .unwrap();
    let id = role.id.clone();
    let original = parse_bits(role.permissions.as_deref().unwrap()).unwrap();
    let altered = original ^ VIEW_CHANNEL;
    app.submit_permissions(Request::EditRole {
        id: id.clone(),
        fields: json!({
            "permissions": altered.to_string(),
            "permissionsVersion": role_version(original),
            "name": "Переименованная роль",
        }),
    });
    wait_for(&mut app, &mut events, "save role permissions", |app, _| {
        app.space_details.as_ref().is_some_and(|details| {
            details.roles.iter().any(|role| {
                role.id == id
                    && role.name == "Переименованная роль"
                    && role.permissions.as_deref().and_then(parse_bits) == Some(altered)
            })
        }) && !app.loading_space_details
    });

    let anchor_name = "Соседняя роль для перестановки";
    app.submit_permissions(Request::CreateRole(anchor_name.into()));
    wait_for(
        &mut app,
        &mut events,
        "create a role reordering anchor",
        |app, _| {
            !app.loading_space_details
                && app.space_details.as_ref().is_some_and(|details| {
                    details.roles.iter().any(|role| role.name == anchor_name)
                })
        },
    );
    let access = Access::new(&app).unwrap();
    let roles = &access.details.roles;
    let role = roles.iter().find(|role| role.id == id).unwrap();
    let anchor = roles.iter().find(|role| role.name == anchor_name).unwrap();
    let everyone = roles
        .iter()
        .find(|role| role.id == access.details.id)
        .unwrap();
    let anchor_id = anchor.id.clone();
    assert!(role.position > anchor.position);
    assert!(access.move_role(role, everyone, false).is_none());
    let movement = access.move_role(role, anchor, false).unwrap();
    app.submit_permissions(movement);
    wait_for(
        &mut app,
        &mut events,
        "move a role below its neighbor",
        |app, _| {
            if app.loading_space_details {
                return false;
            }
            let roles = &app.space_details.as_ref().unwrap().roles;
            let Some(role) = roles.iter().find(|role| role.id == id) else {
                return false;
            };
            let Some(anchor) = roles.iter().find(|role| role.id == anchor_id) else {
                return false;
            };
            role.position < anchor.position
        },
    );

    let channel_id = required_env("BACKSPACE_NATIVE_TEST_STICKERS_CHANNEL");
    let channel = app
        .channels
        .iter()
        .find(|channel| channel.id == channel_id)
        .unwrap();
    let entity = Entity::channel(channel);
    app.open_overrides(entity.clone());
    wait_for(
        &mut app,
        &mut events,
        "load channel permission rules",
        |app, _| {
            app.space_permissions
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.overrides.is_some())
        },
    );
    let target = OverrideTarget {
        kind: OverrideKind::Role,
        id: id.clone(),
    };
    let draft = OverrideDraft {
        target: target.clone(),
        label: role_name.into(),
        original: None,
        version: Some(NO_OVERRIDE_VERSION.into()),
        allow: 0,
        deny: VIEW_CHANNEL,
        confirming_delete: false,
    };
    app.submit_permissions(Request::PutOverride(entity.clone(), draft.clone()));
    wait_for(
        &mut app,
        &mut events,
        "save a channel permission rule",
        |app, _| {
            app.space_permissions
                .dialog
                .as_ref()
                .and_then(|dialog| dialog.overrides.as_ref())
                .is_some_and(|rows| {
                    rows.iter()
                        .any(|row| row.target == target && row.deny == VIEW_CHANNEL.to_string())
                })
        },
    );
    let row = app
        .space_permissions
        .dialog
        .as_ref()
        .unwrap()
        .overrides
        .as_ref()
        .unwrap()
        .iter()
        .find(|row| row.target == target)
        .unwrap();
    let version = row.version.clone();
    if version.is_some() {
        app.submit_permissions(Request::PutOverride(entity.clone(), draft.clone()));
        wait_for(
            &mut app,
            &mut events,
            "reject a stale permission write",
            |app, _| {
                app.space_permissions
                    .dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.error.is_some() && dialog.overrides.is_none())
            },
        );
        app.submit_permissions(Request::List(entity.clone()));
        wait_for(&mut app, &mut events, "reload after conflict", |app, _| {
            app.space_permissions
                .dialog
                .as_ref()
                .is_some_and(|dialog| dialog.overrides.is_some())
        });
    }
    app.submit_permissions(Request::DeleteOverride(
        entity,
        OverrideDraft {
            original: Some((0, VIEW_CHANNEL)),
            version,
            ..draft
        },
    ));
    wait_for(
        &mut app,
        &mut events,
        "remove a channel permission rule",
        |app, _| {
            !app.loading_space_details
                && app
                    .space_permissions
                    .dialog
                    .as_ref()
                    .and_then(|dialog| dialog.overrides.as_ref())
                    .is_some_and(|rows| rows.iter().all(|row| row.target != target))
        },
    );
    app.open_roles();
    app.submit_permissions(Request::DeleteRole(id.clone()));
    wait_for(
        &mut app,
        &mut events,
        "remove the temporary role",
        |app, _| {
            !app.loading_space_details
                && app
                    .space_details
                    .as_ref()
                    .is_some_and(|details| details.roles.iter().all(|role| role.id != id))
        },
    );
    app.submit_permissions(Request::DeleteRole(anchor_id.clone()));
    wait_for(&mut app, &mut events, "remove the anchor role", |app, _| {
        !app.loading_space_details
            && app
                .space_details
                .as_ref()
                .is_some_and(|details| details.roles.iter().all(|role| role.id != anchor_id))
    });
}
