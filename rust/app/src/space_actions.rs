use eframe::egui::{self, RichText, TextEdit, Ui};
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::{
    App, Update,
    api::{ApiError, Space, read_json},
    ui::{DANGER, SECONDARY, semibold},
    ui_style::{self, Icon},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    CreateSpace,
    JoinSpace,
    Channel,
    Category,
    Invite,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::CreateSpace => "Создать пространство",
            Self::JoinSpace => "Вступить по приглашению",
            Self::Channel => "Создать канал",
            Self::Category => "Создать категорию",
            Self::Invite => "Пригласить участников",
        }
    }
}

pub(crate) struct Dialog {
    action: Action,
    space: Option<String>,
    origin: Option<Url>,
    name: String,
    voice: bool,
    category: Option<String>,
    invite: Option<String>,
    busy: bool,
    error: Option<String>,
}

pub(crate) enum ResultData {
    Space(Space),
    Updated(String),
    Invite(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invitation {
    invite_code: String,
}

fn open(app: &mut App, action: Action) {
    app.space_action = Some(Dialog {
        action,
        space: app.selected_space.clone(),
        origin: app.space_session().map(|session| session.origin.clone()),
        name: String::new(),
        voice: false,
        category: None,
        invite: None,
        busy: false,
        error: None,
    });
}

pub(crate) fn open_invite(app: &mut App, value: String) {
    open(app, Action::JoinSpace);
    if let Some(dialog) = &mut app.space_action {
        dialog.name = value;
    }
}

pub(crate) fn new_space_button(ui: &mut Ui, app: &mut App) {
    ui.menu_button(RichText::new("+").font(semibold(21.0)), |ui| {
        for action in [Action::CreateSpace, Action::JoinSpace] {
            if ui.button(action.label()).clicked() {
                ui.close();
                open(app, action);
            }
        }
        if ui.button("Подключённые серверы").clicked() {
            ui.close();
            app.federation.open = true;
        }
    })
    .response
    .on_hover_text("Добавить пространство");
}

pub(crate) fn space_menu(ui: &mut Ui, app: &mut App) {
    let Some(details) = &app.space_details else {
        return;
    };
    let owner = app
        .space_session()
        .is_some_and(|session| session.user.id == details.owner_id);
    let permissions = details
        .my_permissions
        .as_deref()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_default();
    let administrator = owner || permissions & 1 != 0;
    let channels = administrator || permissions & (1 << 2) != 0;
    let invites = administrator || permissions & (1 << 5) != 0;
    let roles = crate::space_permissions::available(app);
    if !channels && !invites && !roles {
        return;
    }
    ui.menu_button("···", |ui| {
        for (action, enabled) in [
            (Action::Invite, invites),
            (Action::Channel, channels),
            (Action::Category, channels),
        ] {
            if enabled && ui.button(action.label()).clicked() {
                ui.close();
                open(app, action);
            }
        }
        if roles && ui.button("Роли и права доступа…").clicked() {
            ui.close();
            app.open_roles();
        }
    })
    .response
    .on_hover_text("Действия пространства");
}

pub(crate) fn render(ctx: &egui::Context, app: &mut App) {
    let origins: Vec<_> = app.connected_origins().cloned().collect();
    let Some(form) = app.space_action.as_mut() else {
        return;
    };
    let mut submit = false;
    let response = egui::Modal::new(egui::Id::new("space-actions"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 70.0).clamp(245.0, 410.0));
            let mut close = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(form.action.label()).font(semibold(19.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close =
                        ui_style::icon_button(ui, Icon::Close, "Закрыть", [26.0, 26.0], !form.busy)
                            .clicked();
                });
            });
            ui.add_space(10.0);
            if let Some(link) = &form.invite {
                ui.add(egui::Label::new(link).wrap().selectable(true));
                if ui_style::primary(ui, "Копировать ссылку", true).clicked() {
                    ctx.copy_text(link.clone());
                }
                return close;
            }
            if form.action != Action::Invite {
                let label = if form.action == Action::JoinSpace {
                    "Код или ссылка приглашения"
                } else {
                    "Название"
                };
                ui.label(RichText::new(label).color(SECONDARY));
                ui.add_enabled(
                    !form.busy,
                    TextEdit::singleline(&mut form.name)
                        .desired_width(f32::INFINITY)
                        .char_limit(4096),
                );
            }
            if matches!(form.action, Action::JoinSpace | Action::CreateSpace) && origins.len() > 1 {
                let origin = form.origin.as_ref().map(Url::as_str).unwrap_or("Сервер");
                egui::ComboBox::from_id_salt("space-action-server")
                    .selected_text(origin)
                    .show_ui(ui, |ui| {
                        for origin in &origins {
                            ui.selectable_value(
                                &mut form.origin,
                                Some(origin.clone()),
                                origin.as_str(),
                            );
                        }
                    });
            }
            if form.action == Action::Channel {
                ui.add_enabled(
                    !form.busy,
                    egui::Checkbox::new(&mut form.voice, "Голосовой канал"),
                );
                if let Some(details) = &app.space_details {
                    let label = details
                        .categories
                        .iter()
                        .find(|category| Some(&category.id) == form.category.as_ref())
                        .map_or("Без категории", |category| {
                            category.name.as_str()
                        });
                    egui::ComboBox::from_id_salt("new-channel-category")
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut form.category, None, "Без категории");
                            for item in &details.categories {
                                ui.selectable_value(
                                    &mut form.category,
                                    Some(item.id.clone()),
                                    &item.name,
                                );
                            }
                        });
                }
            }
            if let Some(error) = &form.error {
                ui.label(RichText::new(error).color(DANGER));
            }
            if form.busy {
                ui.spinner();
            } else {
                let label = match form.action {
                    Action::Invite => "Создать ссылку",
                    Action::JoinSpace => "Вступить",
                    _ => "Создать",
                };
                submit = ui_style::primary(
                    ui,
                    label,
                    form.action == Action::Invite || !form.name.trim().is_empty(),
                )
                .clicked();
            }
            close
        });
    if !form.busy && (response.inner || response.should_close()) {
        app.space_action = None;
    } else if submit {
        app.submit_space_action();
    }
}

fn join_code(value: &str, server: &Url) -> Option<String> {
    let value = value.trim();
    if let Ok(url) = Url::parse(value) {
        let mut path = url.path_segments()?;
        if url.origin() != server.origin()
            || !url.username().is_empty()
            || url.password().is_some()
            || path.next()? != "join"
        {
            return None;
        }
        let token = path.next()?;
        return (path.next().is_none() && !token.is_empty()).then(|| token.to_owned());
    }
    (!value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
    .then(|| value.to_owned())
}

impl App {
    fn submit_space_action(&mut self) {
        let Some(form) = self.space_action.as_ref() else {
            return;
        };
        let action = form.action;
        let space = form.space.clone();
        let name = form.name.trim().to_owned();
        let origin = if action == Action::JoinSpace {
            Url::parse(&name)
                .ok()
                .and_then(|url| crate::api::normalize_address(url.as_str()).ok())
                .or_else(|| form.origin.clone())
        } else {
            form.origin.clone()
        };
        let session = match (action, space.as_deref(), origin.as_ref()) {
            (Action::CreateSpace | Action::JoinSpace, _, Some(origin)) => {
                self.session_for_origin(origin)
            }
            (Action::CreateSpace | Action::JoinSpace, _, None) => self.session.as_ref(),
            (_, Some(space), _) => self.session_for_space(space),
            _ => None,
        }
        .cloned();
        let Some(form) = self.space_action.as_mut() else {
            return;
        };
        let Some(session) = session else {
            form.error = Some("Подключитесь к серверу приглашения и повторите попытку.".into());
            return;
        };
        let code = if action == Action::JoinSpace {
            let Some(code) = join_code(&name, &session.origin) else {
                form.error = Some("Укажите код или ссылку приглашения на текущем сервере.".into());
                return;
            };
            code
        } else {
            String::new()
        };
        form.busy = true;
        form.error = None;
        let category = form.category.clone();
        let kind = if form.voice { "voice" } else { "text" };
        let api = self.api.clone();
        let remote = self
            .session
            .as_ref()
            .is_some_and(|primary| primary.origin != session.origin);
        self.launch(async move {
            let result = async {
                let post =
                    |route: &[&str]| api.authorized(&session, Method::POST, route.iter().copied());
                let space_result = |mut space: Space| {
                    if remote {
                        space.id = crate::federation::scoped_id(&session.origin, &space.id);
                    }
                    ResultData::Space(space)
                };
                match action {
                    Action::CreateSpace => {
                        read_json(post(&["api", "spaces"])?.json(&json!({"name": name})))
                            .await
                            .map(space_result)
                    }
                    Action::JoinSpace => read_json(
                        post(&["api", "spaces", "join"])?.json(&json!({"inviteCode": code})),
                    )
                    .await
                    .map(space_result),
                    action => {
                        let space = space.ok_or(ApiError::InvalidAddress)?;
                        match action {
                            Action::Invite => {
                                let invitation: Invitation =
                                    read_json(post(&["api", "spaces", &space, "invite"])?).await?;
                                let link = session
                                    .origin
                                    .join("join/")
                                    .map_err(|_| ApiError::InvalidAddress)?;
                                let mut link = link;
                                link.path_segments_mut()
                                    .map_err(|_| ApiError::InvalidAddress)?
                                    .pop_if_empty()
                                    .push(&invitation.invite_code);
                                Ok(ResultData::Invite(link.to_string()))
                            }
                            Action::Channel | Action::Category => {
                                let (path, body) = if action == Action::Channel {
                                    (
                                        "channels",
                                        json!({"name": name, "type": kind, "categoryId": category}),
                                    )
                                } else {
                                    ("categories", json!({"name": name}))
                                };
                                let _: serde_json::Value =
                                    read_json(post(&["api", "spaces", &space, path])?.json(&body))
                                        .await?;
                                Ok(ResultData::Updated(space))
                            }
                            _ => unreachable!("space creation and joining already handled"),
                        }
                    }
                }
            }
            .await;
            Update::SpaceAction(result)
        });
    }

    pub(crate) fn apply_space_action(&mut self, result: Result<ResultData, ApiError>) {
        match result {
            Ok(ResultData::Space(space)) => {
                let id = space.id.clone();
                if self.session_for_space(&id).is_none() {
                    self.space_action = None;
                    return;
                }
                if !self.spaces.iter().any(|item| item.id == id) {
                    self.spaces.push(space);
                }
                self.space_action = None;
                self.select_space(id);
            }
            Ok(ResultData::Updated(space)) => {
                self.space_action = None;
                if self.selected_space.as_deref() == Some(&space) {
                    self.load_channels(space);
                }
            }
            Ok(ResultData::Invite(link)) => {
                if let Some(form) = &mut self.space_action {
                    form.invite = Some(link);
                    form.busy = false;
                }
            }
            Err(error) => {
                if let Some(form) = &mut self.space_action {
                    form.error = Some(error.to_string());
                    form.busy = false;
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_registration_space_and_invite() {
    use crate::server_smoke::wait_for;
    use std::{
        collections::HashSet,
        time::{SystemTime, UNIX_EPOCH},
    };

    let server = std::env::var("BACKSPACE_NATIVE_TEST_ORIGIN").unwrap();
    assert!(server.starts_with("http://127.0.0.1:"));
    let mut owner = App::new(&egui::Context::default()).unwrap();
    owner.server = server.clone();
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis();
    owner.username = format!("fixture_{id:x}");
    owner.password = format!("Isolated_smoke_{id}");
    owner.registering = true;
    owner.login();
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "register using the native form",
        |app, _| app.socket_ready,
    );

    open(&mut owner, Action::CreateSpace);
    owner.space_action.as_mut().unwrap().name = "Нативное тестовое пространство".into();
    owner.submit_space_action();
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "create the native space",
        |app, _| app.space_action.is_none() && !app.loading_channels && app.space_details.is_some(),
    );
    let created = owner.selected_space.clone().unwrap();
    open(&mut owner, Action::Category);
    owner.space_action.as_mut().unwrap().name = "Тестовая категория".into();
    owner.submit_space_action();
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "create a category through the native form",
        |app, _| {
            app.space_details.as_ref().is_some_and(|details| {
                details
                    .categories
                    .iter()
                    .any(|category| category.name == "Тестовая категория")
            })
        },
    );
    open(&mut owner, Action::Channel);
    {
        let dialog = owner.space_action.as_mut().unwrap();
        dialog.name = "native-test-voice".into();
        dialog.voice = true;
        dialog.category = owner
            .space_details
            .as_ref()
            .unwrap()
            .categories
            .iter()
            .find(|category| category.name == "Тестовая категория")
            .map(|category| category.id.clone());
    }
    owner.submit_space_action();
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "create a voice channel with a category",
        |app, _| {
            app.channels.iter().any(|channel| {
                channel.name == "native-test-voice"
                    && channel.kind == "voice"
                    && channel.category_id.is_some()
            })
        },
    );
    open(&mut owner, Action::Invite);
    owner.submit_space_action();
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "generate an invitation",
        |app, _| {
            app.space_action
                .as_ref()
                .is_some_and(|form| form.invite.is_some())
        },
    );
    let invite = owner.space_action.take().unwrap().invite.unwrap();
    let mut peer = App::new(&egui::Context::default()).unwrap();
    peer.server = server;
    peer.username = std::env::var("BACKSPACE_NATIVE_TEST_PEER_USERNAME").unwrap();
    peer.password = std::env::var("BACKSPACE_NATIVE_TEST_PEER_PASSWORD").unwrap();
    peer.login();
    wait_for(
        &mut peer,
        &mut HashSet::new(),
        "connect the invitation recipient",
        |app, _| app.socket_ready,
    );
    open(&mut peer, Action::JoinSpace);
    peer.space_action.as_mut().unwrap().name = invite;
    peer.submit_space_action();
    wait_for(
        &mut peer,
        &mut HashSet::new(),
        "join via the native invitation form",
        |app, _| {
            app.space_action.is_none()
                && app.selected_space.as_deref() == Some(&created)
                && !app.loading_channels
        },
    );
}
