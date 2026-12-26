use crate::i18n::t;
use eframe::egui::{self, RichText, TextEdit, Ui};
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;
use url::Url;

pub(crate) mod settings;

use crate::{
    App, Update,
    account::ImageKind,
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
    EditSpace,
    EditCategory,
    EditChannel,
    Leave,
    Requests,
    Bans,
}

impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::CreateSpace => t("spaces.create.title"),
            Self::JoinSpace => "Вступить по приглашению",
            Self::Channel => t("spaces.channel.create.title"),
            Self::Category => t("spaces.category.create.title"),
            Self::EditSpace => t("spaces.settings.title"),
            Self::EditCategory => "Изменить категорию",
            Self::EditChannel => "Изменить канал",
            Self::Requests => "Заявки на вступление",
            Self::Bans => "Заблокированные участники",
            Self::Leave => t("spaces.sidebar.space.leave"),
            Self::Invite => "Пригласить участников",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    id: Option<String>,
    user_id: String,
    user: Option<crate::api::User>,
    #[serde(alias = "reason")]
    message: Option<String>,
}

#[derive(Deserialize)]
struct Requests {
    requests: Vec<Entry>,
}

#[derive(Clone)]
enum Review {
    Unban(String),
    Decide(String, bool),
}

pub(crate) struct Dialog {
    action: Action,
    space: Option<String>,
    origin: Option<Url>,
    name: String,
    voice: bool,
    category: Option<String>,
    target: Option<String>,
    description: String,
    visibility: String,
    owner_title: Option<String>,
    icon: String,
    banner: String,
    avatar_color: String,
    picking: Option<ImageKind>,
    settings: settings::State,
    removing: bool,
    original: serde_json::Value,
    entries: Vec<Entry>,
    review: Option<Review>,
    invite: Option<String>,
    admission: Option<Admission>,
    busy: bool,
    error: Option<String>,
}

pub(crate) enum ResultData {
    Space(Space),
    Updated(String),
    Left(String),
    Entries(Vec<Entry>),
    Admission(Admission),
    Requested(String),
    Invite(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Admission {
    space_id: String,
    space_name: String,
    member_count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Invitation {
    invite_code: String,
}

fn open(app: &mut App, action: Action) {
    let mut form = Dialog {
        action,
        space: app.selected_space.clone(),
        origin: app.space_session().map(|session| session.origin.clone()),
        name: String::new(),
        voice: false,
        category: None,
        target: None,
        description: String::new(),
        visibility: "private".into(),
        owner_title: None,
        icon: String::new(),
        banner: String::new(),
        avatar_color: if action == Action::CreateSpace {
            "mint".into()
        } else {
            String::new()
        },
        picking: None,
        settings: settings::State::default(),
        removing: false,
        original: serde_json::Value::Null,
        entries: Vec::new(),
        review: None,
        invite: None,
        admission: None,
        busy: false,
        error: None,
    };
    if matches!(action, Action::EditSpace | Action::Leave) {
        let Some(space) = app
            .spaces
            .iter()
            .find(|space| Some(&space.id) == form.space.as_ref())
        else {
            return;
        };
        let Some(details) = app
            .space_details
            .as_ref()
            .filter(|details| details.id == space.id)
        else {
            return;
        };
        form.name = space.name.clone();
        form.icon = space.icon.clone().unwrap_or_default();
        form.banner = space.banner.clone().unwrap_or_default();
        form.avatar_color = space.avatar_color.clone().unwrap_or_default();
        form.settings.listed = space.directory_listed;
        form.description = details.description.clone().unwrap_or_default();
        form.visibility = details
            .visibility
            .clone()
            .unwrap_or_else(|| "private".into());
        if app
            .space_session()
            .is_some_and(|session| session.user.id == details.owner_id)
        {
            form.owner_title = Some(details.owner_title.clone().unwrap_or_default());
        }
    }
    form.original = form.values();
    app.space_action = Some(form);
    if matches!(action, Action::Requests | Action::Bans) {
        app.submit_space_action();
    }
}

impl Dialog {
    fn values(&self) -> serde_json::Value {
        let mut values = json!({"name":self.name.trim()});
        match self.action {
            Action::EditSpace | Action::CreateSpace => {
                values["description"] = json!(self.description.trim());
                values["visibility"] = json!(self.visibility);
                if self.action == Action::EditSpace {
                    values["directoryListed"] =
                        json!(self.settings.listed && self.visibility != "private");
                }
                for (key, value) in [
                    ("icon", &self.icon),
                    ("banner", &self.banner),
                    ("avatarColor", &self.avatar_color),
                ] {
                    if self.action == Action::EditSpace || !value.is_empty() {
                        values[key] = json!(value);
                    }
                }
                if let Some(title) = &self.owner_title {
                    let title = title.trim();
                    values["ownerTitle"] = json!((!title.is_empty()).then_some(title));
                }
            }
            Action::Channel | Action::EditChannel => {
                values["categoryId"] = json!(self.category);
                if !self.voice {
                    values["topic"] = json!(self.description.trim());
                }
            }
            _ => {}
        }
        values
    }

    fn changes(&self) -> serde_json::Value {
        let mut body = self.values();
        if matches!(
            self.action,
            Action::EditSpace | Action::EditChannel | Action::EditCategory
        ) {
            body.as_object_mut()
                .unwrap()
                .retain(|k, v| self.original[k] != *v);
        }
        body
    }

    fn valid(&self) -> bool {
        if self.action == Action::EditSpace && (self.removing || self.target.is_some()) {
            return self.owner_title.is_some()
                && !self.settings.confirm.is_empty()
                && self.original["name"].as_str() == Some(&self.settings.confirm)
                && (self.removing ^ self.target.as_ref().is_some_and(|id| !id.is_empty()));
        }
        if self.removing
            || matches!(
                self.action,
                Action::Leave | Action::Invite | Action::Bans | Action::Requests
            )
        {
            return true;
        }
        if self.action == Action::JoinSpace {
            return !self.name.trim().is_empty();
        }
        let limit = if matches!(self.action, Action::EditSpace | Action::CreateSpace) {
            200
        } else {
            1024
        };
        (1..=100).contains(&self.name.trim().encode_utf16().count())
            && (self.voice || self.description.trim().encode_utf16().count() <= limit)
            && self
                .owner_title
                .as_ref()
                .is_none_or(|v| v.trim().encode_utf16().count() <= 32)
            && self.changes().as_object().is_some_and(|o| !o.is_empty())
    }
}

pub(crate) fn can_manage_channels(app: &App, channel: Option<&crate::api::Channel>) -> bool {
    let Some(details) = &app.space_details else {
        return false;
    };
    if app
        .space_session()
        .is_some_and(|session| session.user.id == details.owner_id)
    {
        return true;
    }
    let permissions = channel
        .and_then(|c| c.my_permissions.as_deref())
        .or(details.my_permissions.as_deref())
        .and_then(|p| p.parse::<u64>().ok())
        .unwrap_or_default();
    permissions & (1 | (1 << 2)) != 0
}

pub(crate) fn edit_channel(app: &mut App, id: String) {
    let Some(channel) = app.channels.iter().find(|c| c.id == id).cloned() else {
        return;
    };
    if !can_manage_channels(app, Some(&channel)) {
        return;
    }
    open(app, Action::EditChannel);
    let form = app.space_action.as_mut().unwrap();
    form.target = Some(id);
    form.voice = channel.kind == "voice";
    form.name = channel.name;
    form.category = channel.category_id;
    form.description = channel.topic.unwrap_or_default();
    form.original = form.values();
}

pub(crate) fn edit_category(app: &mut App, id: String) {
    if !can_manage_channels(app, None) {
        return;
    }
    let Some(name) = app
        .space_details
        .as_ref()
        .and_then(|d| d.categories.iter().find(|c| c.id == id))
        .map(|c| c.name.clone())
    else {
        return;
    };
    open(app, Action::EditCategory);
    let form = app.space_action.as_mut().unwrap();
    form.target = Some(id);
    form.name = name;
    form.original = form.values();
}

pub(crate) fn open_invite(app: &mut App, value: String) {
    open(app, Action::JoinSpace);
    if let Some(dialog) = &mut app.space_action {
        dialog.name = value;
    }
}

pub(crate) fn new_space(app: &mut App) {
    open(app, Action::CreateSpace);
}

pub(crate) fn space_menu(ui: &Ui, button: &egui::Response, app: &mut App) {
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
    let settings = administrator || permissions & (1 << 4) != 0;
    let popup = egui::Popup::menu(button).width(212.0);
    ui_style::paint_icon(
        ui,
        button.rect.right_center() - egui::vec2(26., 0.),
        if popup.is_open() {
            Icon::Close
        } else {
            Icon::Down
        },
        ui_style::MUTED,
    );
    popup.show(|ui| {
        for (action, enabled) in [
            (Action::Invite, invites),
            (Action::EditSpace, settings),
            (Action::Requests, settings),
            (Action::Bans, administrator || permissions & (1 << 7) != 0),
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
        if !owner {
            ui.separator();
            if ui
                .button(RichText::new(Action::Leave.label()).color(DANGER))
                .clicked()
            {
                ui.close();
                open(app, Action::Leave);
            }
        }
    });
}

pub(crate) fn render(ctx: &egui::Context, app: &mut App) {
    let origins: Vec<_> = app.connected_origins().cloned().collect();
    let Some(form) = app.space_action.as_ref() else {
        return;
    };
    if form.action == Action::EditSpace {
        settings::render(ctx, app);
        return;
    }
    let images = [&form.icon, &form.banner].map(|name| {
        if name.is_empty() {
            return None;
        }
        app.profile_image_at(form.origin.as_ref()?, name)
    });
    let Some(form) = app.space_action.as_mut() else {
        return;
    };
    let mut submit = false;
    let response = egui::Modal::new(egui::Id::new("space-actions"))
        .frame(ui_style::modal_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 52.0).clamp(150.0, 410.0));
            let mut close = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(form.action.label()).font(semibold(19.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui_style::icon_button(
                        ui,
                        Icon::Close,
                        t("common.actions.close"),
                        [26.0, 26.0],
                        !form.busy,
                    )
                    .clicked();
                });
            });
            ui.add_space(10.0);
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 105.0).max(85.))
                .show(ui, |ui| {
                    ui.add_enabled_ui(!form.busy, |ui| {
                        ui.set_width(ui.available_width());
                        if form.action == Action::CreateSpace {
                            form.appearance(ui, images.each_ref().map(Option::as_ref));
                        }
                        fields(
                            ui,
                            form,
                            &origins,
                            app.space_details.as_ref(),
                            &mut submit,
                            &mut close,
                        );
                    });
                });
            close
        });
    if !form.busy && (response.inner || response.should_close()) {
        app.space_action = None;
    } else if !form.busy && form.picking.is_some() {
        app.pick_space_image();
    } else if submit {
        app.submit_space_action();
    }
}

impl Dialog {
    fn appearance(&mut self, ui: &mut Ui, [icon, banner]: [Option<&egui::TextureHandle>; 2]) {
        ui.label(
            RichText::new(t("spaces.settings.overview.iconLabel"))
                .size(12.)
                .color(SECONDARY),
        );
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let (r, button) = ui.allocate_exact_size(egui::vec2(60.0, 60.0), egui::Sense::click());
            if let Some(texture) = icon {
                crate::ui::paint_avatar_texture(ui, texture, r, 32);
            } else {
                let id = self
                    .space
                    .as_deref()
                    .map(crate::federation::wire_id)
                    .unwrap_or_default();
                let initial = self
                    .name
                    .trim()
                    .chars()
                    .next()
                    .unwrap_or('П')
                    .to_uppercase()
                    .collect();
                crate::ui::gradient_avatar(
                    ui,
                    r,
                    32,
                    initial,
                    crate::ui::space_gradient(id, Some(&self.avatar_color)),
                );
            }
            if button.on_hover_text("Сменить значок").clicked() {
                self.picking = Some(ImageKind::SpaceIcon);
            }
            if self.action == Action::CreateSpace
                && ui
                    .link(
                        RichText::new("Сменить значок")
                            .size(13.0)
                            .color(crate::ui::ACCENT),
                    )
                    .clicked()
            {
                self.picking = Some(ImageKind::SpaceIcon);
            }
            if !self.icon.is_empty()
                && ui_style::icon_button(ui, Icon::Trash, "Удалить значок", [26., 26.], true)
                    .clicked()
            {
                self.icon.clear();
            }
        });
        ui.add_space(5.);
        ui.label(
            RichText::new(t("spaces.create.icon.colorLabel"))
                .size(12.0)
                .color(SECONDARY),
        );
        crate::account::avatar_colors(ui, &mut self.avatar_color, crate::ui::space_gradient);
        if self.action == Action::EditSpace {
            ui.add_space(5.);
            ui.label(
                RichText::new(t("spaces.settings.overview.bannerLabel"))
                    .size(12.0)
                    .color(SECONDARY),
            );
            let (rect, button) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 96.), egui::Sense::click());
            if let Some(texture) = banner.filter(|_| !self.banner.is_empty()) {
                crate::account::paint_cover(ui, texture, rect, 8.into());
            } else {
                ui.painter()
                    .rect_filled(rect, 8, egui::Color32::from_rgb(16, 16, 23));
                let center = rect.center() - egui::vec2(0., 11.);
                let stroke = egui::Stroke::new(1.5_f32, ui_style::BORDER);
                ui.painter().rect_stroke(
                    egui::Rect::from_center_size(center, egui::vec2(21., 18.)),
                    3,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                ui.painter().add(egui::Shape::line(
                    [(-10., 4.), (-4., -2.), (3., 5.), (6., 1.), (10., 5.)]
                        .map(|(x, y)| center + egui::vec2(x, y))
                        .to_vec(),
                    stroke,
                ));
                ui.painter().text(
                    rect.center() + egui::vec2(0., 13.),
                    egui::Align2::CENTER_CENTER,
                    if self.banner.is_empty() {
                        t("spaces.settings.overview.uploadBanner")
                    } else {
                        t("settings.account.profile.banner.change")
                    },
                    egui::FontId::proportional(11.),
                    ui_style::MUTED,
                );
            }
            let border = if button.hovered() {
                crate::ui::ACCENT
            } else {
                ui_style::BORDER
            };
            if self.banner.is_empty() {
                let r = rect.shrink(1.);
                let path = [
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                    r.left_top(),
                ];
                ui.painter().extend(egui::Shape::dashed_line(
                    &path,
                    egui::Stroke::new(2.0_f32, border),
                    6.,
                    4.,
                ));
            } else {
                ui_style::outline(ui, rect, 8.into(), border);
                if ui_style::icon_button(
                    ui,
                    Icon::Trash,
                    t("spaces.settings.overview.removeBanner"),
                    [24., 24.],
                    true,
                )
                .clicked()
                {
                    self.banner.clear();
                }
            }
            if button
                .on_hover_text(t("settings.account.profile.banner.change"))
                .clicked()
            {
                self.picking = Some(ImageKind::SpaceBanner);
            }
        }
        ui.add_space(6.);
    }

    fn switch_origin(&mut self, origin: Url) {
        if self.origin.as_ref() != Some(&origin) {
            // An upload belongs to one server. Never submit its name to a different one.
            self.icon.clear();
            self.banner.clear();
            self.picking = None;
            self.origin = Some(origin);
        }
    }
}

fn fields(
    ui: &mut Ui,
    form: &mut Dialog,
    origins: &[Url],
    details: Option<&crate::ui_roster::SpaceDetails>,
    submit: &mut bool,
    close: &mut bool,
) {
    if matches!(form.action, Action::Requests | Action::Bans) {
        if let Some(error) = &form.error {
            ui.colored_label(DANGER, error);
        }
        if form.busy {
            ui.spinner();
            return;
        }
        if form.entries.is_empty() && form.error.is_none() {
            ui.weak(if form.action == Action::Requests {
                "Новых заявок нет"
            } else {
                "Нет заблокированных участников"
            });
        }
        if ui.button(t("common.actions.refresh")).clicked() {
            form.review = None;
            *submit = true;
        }
        for entry in &form.entries {
            ui.separator();
            ui.label(
                RichText::new(
                    entry
                        .user
                        .as_ref()
                        .map(crate::ui::display_name)
                        .unwrap_or(&entry.user_id),
                )
                .font(semibold(15.0)),
            );
            if let Some(user) = &entry.user {
                ui.weak(format!("@{}", user.username));
            }
            if let Some(message) = &entry.message {
                ui.add(egui::Label::new(message).wrap());
            }
            ui.horizontal_wrapped(|ui| {
                if form.action == Action::Requests {
                    if let Some(id) = &entry.id {
                        for (accept, label) in [
                            (true, t("common.actions.accept")),
                            (false, t("common.actions.decline")),
                        ] {
                            if ui.button(label).clicked() {
                                form.review = Some(Review::Decide(id.clone(), accept));
                                *submit = true;
                            }
                        }
                    }
                } else if matches!(&form.review,Some(Review::Unban(id)) if id==&entry.user_id) {
                    if ui.button("Подтвердить разблокировку").clicked() {
                        *submit = true;
                    }
                    if ui.button(t("common.actions.cancel")).clicked() {
                        form.review = None;
                    }
                } else if ui.button("Разблокировать…").clicked() {
                    form.review = Some(Review::Unban(entry.user_id.clone()));
                }
            });
        }
        return;
    }
    if form.removing || form.action == Action::Leave {
        let (text, button) = match form.action {
            Action::Leave => (
                format!(
                    "Покинуть «{}»? Чтобы вернуться, потребуется снова вступить в пространство.",
                    form.name
                ),
                t("common.actions.leave"),
            ),
            Action::EditCategory => (
                format!(
                    "Удалить категорию «{}»? Каналы останутся без категории.",
                    form.name
                ),
                t("spaces.category.settings.deleteButton"),
            ),
            _ => (
                format!(
                    "Удалить канал «{}» и все его сообщения? Это действие нельзя отменить.",
                    form.name
                ),
                t("spaces.channel.settings.deleteButton"),
            ),
        };
        ui.label(text);
        if let Some(error) = &form.error {
            ui.colored_label(DANGER, error);
        }
        if form.busy {
            ui.spinner();
        } else {
            ui.horizontal_wrapped(|ui| {
                if ui.button(t("common.actions.cancel")).clicked() {
                    if form.removing {
                        form.removing = false;
                        form.error = None;
                    } else {
                        *close = true;
                    }
                }
                *submit = ui.button(RichText::new(button).color(DANGER)).clicked();
            });
        }
        return;
    }
    if let Some(entry) = &form.admission {
        ui.label(RichText::new(&entry.space_name).font(semibold(16.0)));
        ui.weak(format!(
            "Участники: {} · Вступление по заявке",
            entry.member_count
        ));
        ui.add(
            TextEdit::multiline(&mut form.description)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .char_limit(200)
                .hint_text("Сообщение (необязательно)"),
        );
        if let Some(error) = &form.error {
            ui.colored_label(DANGER, error);
        }
        if form.busy {
            ui.spinner();
        } else {
            *submit = ui_style::primary(ui, "Отправить заявку", true).clicked();
        }
        return;
    }
    if let Some(link) = &form.invite {
        ui.add(egui::Label::new(link).wrap().selectable(true));
        if ui_style::primary(ui, t("admin.invites.row.copyLink"), true).clicked() {
            ui.ctx().copy_text(link.clone());
        }
        return;
    }
    if form.action != Action::Invite {
        let label = if form.action == Action::JoinSpace {
            t("auth.register.invite.placeholder")
        } else {
            t("admin.invites.form.name")
        };
        ui.label(RichText::new(label).color(SECONDARY));
        ui.add_enabled(
            !form.busy,
            TextEdit::singleline(&mut form.name)
                .desired_width(f32::INFINITY)
                .char_limit(if form.action == Action::JoinSpace {
                    4096
                } else {
                    100
                }),
        );
    }
    if matches!(form.action, Action::JoinSpace | Action::CreateSpace) && origins.len() > 1 {
        let origin = form
            .origin
            .as_ref()
            .map(Url::as_str)
            .unwrap_or(t("admin.mobile.title"));
        egui::ComboBox::from_id_salt("space-action-server")
            .selected_text(origin)
            .show_ui(ui, |ui| {
                for origin in origins {
                    if ui
                        .selectable_label(form.origin.as_ref() == Some(origin), origin.as_str())
                        .clicked()
                    {
                        form.switch_origin(origin.clone());
                    }
                }
            });
    }
    if form.action == Action::CreateSpace {
        ui.label(t("spaces.create.description.label"));
        ui.add(
            TextEdit::multiline(&mut form.description)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .char_limit(200),
        );
        ui.label(t("spaces.settings.discovery.visibility.label"));
        for (value, label) in [
            ("private", t("admin.general.discovery.levels.invite.label")),
            ("public", "Открыто для всех"),
            ("request", "По заявке"),
        ] {
            ui.radio_value(&mut form.visibility, value.into(), label);
        }
    }
    if matches!(form.action, Action::Channel | Action::EditChannel) {
        if form.action == Action::Channel {
            ui.add_enabled(
                !form.busy,
                egui::Checkbox::new(&mut form.voice, t("voice.status.voiceChannel")),
            );
        }
        if !form.voice {
            ui.label("Тема канала");
            ui.add(
                TextEdit::multiline(&mut form.description)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .char_limit(1024),
            );
        }
        if let Some(details) = details {
            let label = details
                .categories
                .iter()
                .find(|category| Some(&category.id) == form.category.as_ref())
                .map_or(t("spaces.channel.create.noCategory"), |category| {
                    category.name.as_str()
                });
            egui::ComboBox::from_id_salt("new-channel-category")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut form.category,
                        None,
                        t("spaces.channel.create.noCategory"),
                    );
                    for item in &details.categories {
                        ui.selectable_value(&mut form.category, Some(item.id.clone()), &item.name);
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
            Action::Invite => t("admin.invites.createModal.submit"),
            Action::JoinSpace => "Вступить",
            Action::EditSpace | Action::EditChannel | Action::EditCategory => {
                t("admin.invites.editModal.submit")
            }
            _ => t("spaces.create.submit"),
        };
        *submit = ui_style::primary(ui, label, form.valid()).clicked();
        if matches!(form.action, Action::EditChannel | Action::EditCategory)
            && ui
                .button(
                    RichText::new(if form.action == Action::EditChannel {
                        "Удалить канал…"
                    } else {
                        "Удалить категорию…"
                    })
                    .color(DANGER),
                )
                .clicked()
        {
            form.removing = true;
            form.error = None;
        }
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

struct Submission {
    space: Option<String>,
    action: Action,
    remote: bool,
    code: String,
    admission: Option<(String, String)>,
    review: Option<Review>,
    target: Option<String>,
    removing: bool,
    body: serde_json::Value,
}

impl Submission {
    async fn execute(
        self,
        api: &crate::api::Api,
        session: &crate::api::Session,
    ) -> Result<ResultData, ApiError> {
        let Self {
            space,
            action,
            remote,
            code,
            admission,
            review,
            target,
            removing,
            body,
        } = self;
        let post = |route: &[&str]| api.authorized(session, Method::POST, route.iter().copied());
        let space_result = |mut space: Space| {
            if remote {
                space.id = crate::federation::scoped_id(&session.origin, &space.id);
            }
            ResultData::Space(space)
        };
        match action {
            Action::CreateSpace => read_json(post(&["api", "spaces"])?.json(&body))
                .await
                .map(space_result),
            Action::JoinSpace => {
                if let Some((id, message)) = admission {
                    let _: crate::explore::Request = read_json(
                        post(&["api", "spaces", &id, "request-join"])?
                            .json(&json!({"message":message})),
                    )
                    .await?;
                    let key = if remote {
                        crate::federation::scoped_id(&session.origin, &id)
                    } else {
                        id
                    };
                    return Ok(ResultData::Requested(key));
                }
                let result =
                    read_json(post(&["api", "spaces", "join"])?.json(&json!({"inviteCode": code})))
                        .await;
                if matches!(&result,Err(ApiError::Rejected{code,..}) if code=="join_request_required")
                {
                    let preview = api.authorized(
                        session,
                        Method::GET,
                        ["api", "spaces", "invite", &code, "preview"],
                    )?;
                    read_json(preview).await.map(ResultData::Admission)
                } else {
                    result.map(space_result)
                }
            }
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
                        let path = if action == Action::Channel {
                            "channels"
                        } else {
                            "categories"
                        };
                        let _: serde_json::Value =
                            read_json(post(&["api", "spaces", &space, path])?.json(&body)).await?;
                        Ok(ResultData::Updated(space))
                    }
                    Action::Requests | Action::Bans => {
                        let path = if action == Action::Bans {
                            "bans"
                        } else {
                            "join-requests"
                        };
                        if let Some(review) = review {
                            let request = match review {
                                Review::Unban(id) => api.authorized(
                                    session,
                                    Method::DELETE,
                                    ["api", "spaces", &space, path, &id],
                                )?,
                                Review::Decide(id, accept) => api
                                    .authorized(
                                        session,
                                        Method::PATCH,
                                        ["api", "spaces", &space, path, &id],
                                    )?
                                    .json(&json!({"action":if accept{"accept"}else{"decline"}})),
                            };
                            crate::api::checked_response(request).await?;
                        }
                        let request =
                            api.authorized(session, Method::GET, ["api", "spaces", &space, path])?;
                        let entries = if action == Action::Bans {
                            read_json(request).await?
                        } else {
                            read_json::<Requests>(request).await?.requests
                        };
                        Ok(ResultData::Entries(entries))
                    }
                    Action::EditSpace => {
                        if removing {
                            crate::api::checked_response(api.authorized(
                                session,
                                Method::DELETE,
                                ["api", "spaces", &space],
                            )?)
                            .await?;
                            return Ok(ResultData::Left(space));
                        }
                        if let Some(new_owner) = target {
                            let request = api.authorized(
                                session,
                                Method::PATCH,
                                ["api", "spaces", &space, "transfer-ownership"],
                            )?;
                            return read_json(request.json(&json!({"newOwnerId":new_owner})))
                                .await
                                .map(space_result);
                        }
                        let request =
                            api.authorized(session, Method::PATCH, ["api", "spaces", &space])?;
                        read_json(request.json(&body)).await.map(space_result)
                    }
                    Action::Leave => {
                        crate::api::checked_response(api.authorized(
                            session,
                            Method::DELETE,
                            ["api", "spaces", &space, "members", &session.user.id],
                        )?)
                        .await?;
                        Ok(ResultData::Left(space))
                    }
                    Action::EditCategory | Action::EditChannel => {
                        let path = if action == Action::EditChannel {
                            "channels"
                        } else {
                            "categories"
                        };
                        let id = target.ok_or(ApiError::InvalidAddress)?;
                        let method = if removing {
                            Method::DELETE
                        } else {
                            Method::PATCH
                        };
                        let request = api.authorized(session, method, ["api", path, &id])?;
                        crate::api::checked_response(if removing {
                            request
                        } else {
                            request.json(&body)
                        })
                        .await?;
                        Ok(ResultData::Updated(space))
                    }
                    _ => unreachable!("space creation and joining already handled"),
                }
            }
        }
    }
}

impl App {
    fn pick_space_image(&mut self) {
        let Some(form) = self.space_action.as_ref() else {
            return;
        };
        let session = form
            .origin
            .as_ref()
            .and_then(|origin| self.session_for_origin(origin))
            .cloned();
        let Some(form) = self.space_action.as_mut() else {
            return;
        };
        if form.busy || !matches!(form.action, Action::CreateSpace | Action::EditSpace) {
            return;
        }
        let Some(kind) = form.picking else { return };
        let Some(session) = session else {
            form.picking = None;
            form.error = Some("Подключитесь к серверу и повторите попытку.".into());
            return;
        };
        form.busy = true;
        form.error = None;
        let api = self.api.clone();
        self.launch(async move {
            let result = crate::account::upload_image(&api, &session, kind).await;
            Update::SpaceImage(session.origin, kind, result)
        });
    }

    pub(crate) fn apply_space_image(
        &mut self,
        origin: Url,
        kind: ImageKind,
        result: Result<Option<String>, String>,
    ) {
        let Some(form) = self.space_action.as_mut().filter(|form| {
            form.busy && form.origin.as_ref() == Some(&origin) && form.picking == Some(kind)
        }) else {
            return;
        };
        form.busy = false;
        form.picking = None;
        match result {
            Ok(Some(name)) if kind == ImageKind::SpaceIcon => form.icon = name,
            Ok(Some(name)) if kind == ImageKind::SpaceBanner => form.banner = name,
            Ok(_) => {}
            Err(error) => form.error = Some(error),
        }
    }

    pub(crate) fn remove_space(&mut self, space: &str) {
        self.spaces.retain(|s| s.id != space);
        if self.voice_space.as_deref() == Some(space) {
            self.leave_voice();
        }
        self.unread_counts
            .retain(|id, _| self.voice_roster.space_for_channel(id) != Some(space));
        self.requested_reads
            .retain(|id, _| self.voice_roster.space_for_channel(id) != Some(space));
        self.voice_roster.forget_space(space);
        if self.selected_space.as_deref() == Some(space) {
            self.space_selection += 1;
            self.selected_space = None;
            self.space_details = None;
            self.loading_channels = false;
            self.loading_space_details = false;
            self.channels.clear();
            if self.chat_kind == crate::ChatKind::Channel {
                self.show_friends();
            }
        }
    }

    fn submit_space_action(&mut self) {
        let Some(form) = self.space_action.as_ref() else {
            return;
        };
        if form.busy || !form.valid() {
            return;
        }
        let action = form.action;
        if action == Action::EditSpace
            && (form.removing || form.target.is_some())
            && !form.owner_action_allowed(self)
        {
            if let Some(form) = self.space_action.as_mut() {
                form.error = Some("Проверьте название, владельца и состав пространства.".into());
            }
            return;
        }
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
        let mut body = form.changes();
        if action == Action::Channel {
            body["type"] = json!(if form.voice { "voice" } else { "text" });
        }
        let admission = form
            .admission
            .as_ref()
            .map(|a| (a.space_id.clone(), form.description.trim().to_owned()));
        let review = form.review.take();
        let target = form.target.clone();
        let removing = form.removing;
        let api = self.api.clone();
        let remote = self
            .session
            .as_ref()
            .is_some_and(|primary| primary.origin != session.origin);
        let submission = Submission {
            space,
            action,
            remote,
            code,
            admission,
            review,
            target,
            removing,
            body,
        };
        self.launch(async move { Update::SpaceAction(submission.execute(&api, &session).await) });
    }

    pub(crate) fn apply_space_action(&mut self, result: Result<ResultData, ApiError>) {
        match result {
            Ok(ResultData::Space(space)) => {
                let id = space.id.clone();
                if self.session_for_space(&id).is_none() {
                    self.space_action = None;
                    return;
                }
                if let Some(current) = self.spaces.iter_mut().find(|item| item.id == id) {
                    *current = space;
                } else {
                    self.spaces.push(space);
                }
                self.space_action = None;
                self.select_space(id);
            }
            Ok(ResultData::Admission(info)) => {
                if let Some(form) = &mut self.space_action {
                    form.admission = Some(info);
                    form.busy = false;
                }
            }
            Ok(ResultData::Requested(key)) => {
                self.space_action = None;
                self.explore.pending.insert(key);
                self.status = Some("Заявка на вступление отправлена.".into());
            }
            Ok(ResultData::Entries(entries)) => {
                if let Some(form) = &mut self.space_action {
                    form.entries = entries;
                    form.busy = false;
                }
            }
            Ok(ResultData::Left(space)) => {
                self.space_action = None;
                self.remove_space(&space);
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

#[cfg(test)]
#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_explore_and_manage() {
    use crate::server_smoke::{fixture_user, wait_for};
    use std::collections::HashSet;
    fn image(app: &mut App, kind: ImageKind) -> String {
        let file =
            crate::account::prepare_image(std::path::Path::new("assets/logo-mark.png"), kind)
                .unwrap();
        let session = app.session.as_ref().unwrap();
        assert_eq!(session.origin.host_str(), Some("127.0.0.1"));
        let name = app
            .runtime
            .block_on(crate::account::upload_prepared(&app.api, session, &file))
            .unwrap();
        let form = app.space_action.as_mut().unwrap();
        form.busy = true;
        form.picking = Some(kind);
        app.apply_space_image(session.origin.clone(), kind, Ok(Some(name.clone())));
        name
    }
    fn complete(app: &mut App, step: &str) {
        app.submit_space_action();
        wait_for(app, &mut HashSet::new(), step, |a, _| {
            assert!(
                a.space_action
                    .as_ref()
                    .and_then(|f| f.error.as_ref())
                    .is_none(),
                "{step}: {:?}",
                a.space_action.as_ref().and_then(|f| f.error.as_ref())
            );
            a.space_action.is_none() && !a.loading_channels && !a.loading_space_details
        });
    }
    let mut owner = fixture_user(false);
    let mut peer = fixture_user(true);
    let origin = owner.session.as_ref().unwrap().origin.clone();
    crate::instance::enable_fixture_discovery(&mut owner);
    open(&mut owner, Action::CreateSpace);
    let icon = image(&mut owner, ImageKind::SpaceIcon);
    let form = owner.space_action.as_mut().unwrap();
    form.name = "Каталог".into();
    form.avatar_color = "amber".into();
    form.visibility = "request".into();
    form.description = "Тестовое описание".into();
    complete(&mut owner, "create a discoverable space");
    let id = owner.selected_space.clone().unwrap();
    let space = owner.spaces.iter().find(|s| s.id == id).unwrap();
    assert_eq!(space.icon.as_ref(), Some(&icon));
    assert_eq!(space.avatar_color.as_deref(), Some("amber"));
    assert_eq!(
        owner.space_details.as_ref().unwrap().description.as_deref(),
        Some("Тестовое описание")
    );
    open(&mut owner, Action::Invite);
    owner.submit_space_action();
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "request-only invitation",
        |a, _| a.space_action.as_ref().is_some_and(|f| !f.busy),
    );
    let link = owner.space_action.take().unwrap().invite.unwrap();
    open_invite(&mut peer, link);
    peer.submit_space_action();
    wait_for(
        &mut peer,
        &mut HashSet::new(),
        "offer admission instead of joining",
        |a, _| a.space_action.as_ref().is_some_and(|f| !f.busy),
    );
    let admission = peer.space_action.take().unwrap();
    assert_eq!(
        admission.admission.as_ref().map(|a| &a.space_id),
        Some(&id),
        "{:?}",
        admission.error
    );
    assert!(!peer.explore.pending.contains(&id));
    peer.show_explore();
    wait_for(&mut peer, &mut HashSet::new(), "browse spaces", |app, _| {
        app.explore.has_result(&id)
    });
    peer.join_listing(origin.clone(), id.clone(), Some("Привет".into()));
    wait_for(
        &mut peer,
        &mut HashSet::new(),
        "request admission",
        |app, _| app.explore.pending.contains(&id),
    );
    open(&mut owner, Action::Requests);
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "load pending requests",
        |app, _| app.space_action.as_ref().is_some_and(|d| !d.busy),
    );
    let form = owner.space_action.as_mut().unwrap();
    assert_eq!(form.entries.len(), 1, "{:?}", form.error);
    let entry = form.entries.first().unwrap();
    assert_eq!(entry.message.as_deref(), Some("Привет"));
    form.review = Some(Review::Decide(entry.id.clone().unwrap(), true));
    owner.submit_space_action();
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "accept request",
        |app, _| {
            app.space_action
                .as_ref()
                .is_some_and(|d| !d.busy && d.entries.is_empty())
        },
    );
    owner.space_action = None;
    wait_for(
        &mut peer,
        &mut HashSet::new(),
        "receive admission by socket",
        |app, _| app.spaces.iter().any(|s| s.id == id) && !app.explore.pending.contains(&id),
    );
    peer.select_space(id.clone());
    wait_for(
        &mut peer,
        &mut HashSet::new(),
        "select joined space",
        |a, _| a.space_details.as_ref().is_some_and(|s| s.id == id) && !a.loading_channels,
    );
    assert!(!can_manage_channels(&peer, None));
    open(&mut owner, Action::EditSpace);
    settings::load(&mut owner);
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "receive space directory policy",
        |a, _| {
            a.space_action
                .as_ref()
                .is_some_and(|f| f.settings.discovery_available())
        },
    );
    let banner = image(&mut owner, ImageKind::SpaceBanner);
    let form = owner.space_action.as_mut().unwrap();
    assert_eq!(form.changes(), json!({"banner":banner}));
    form.avatar_color = "sky".into();
    form.name = "Каталог 2".into();
    form.visibility = "public".into();
    form.owner_title = Some("Создатель".into());
    assert!(form.changes().get("description").is_none());
    complete(&mut owner, "edit space");
    wait_for(
        &mut peer,
        &mut HashSet::new(),
        "receive space settings",
        |a, _| {
            a.space_details
                .as_ref()
                .is_some_and(|s| s.owner_title.as_deref() == Some("Создатель"))
                && a.spaces.iter().any(|s| {
                    s.id == id
                        && s.name == "Каталог 2"
                        && s.icon.as_ref() == Some(&icon)
                        && s.banner.as_ref() == Some(&banner)
                        && s.avatar_color.as_deref() == Some("sky")
                })
        },
    );
    open(&mut owner, Action::EditSpace);
    let form = owner.space_action.as_mut().unwrap();
    form.icon.clear();
    form.banner.clear();
    assert_eq!(form.changes(), json!({"banner":"","icon":""}));
    complete(&mut owner, "remove space icon and banner");
    wait_for(
        &mut peer,
        &mut HashSet::new(),
        "receive space image removal",
        |a, _| {
            a.spaces.iter().any(|s| {
                s.id == id
                    && s.icon.is_none()
                    && s.banner.is_none()
                    && s.avatar_color.as_deref() == Some("sky")
            })
        },
    );
    open(&mut peer, Action::Leave);
    complete(&mut peer, "leave space");
    assert!(!peer.spaces.iter().any(|s| s.id == id));
    peer.show_explore();
    peer.join_listing(origin, id.clone(), None);
    wait_for(&mut peer, &mut HashSet::new(), "public join", |app, _| {
        app.selected_space.as_ref() == Some(&id) && app.home != crate::navigation::Home::Explore
    });
    open(&mut owner, Action::Category);
    owner.space_action.as_mut().unwrap().name = "category-a".into();
    complete(&mut owner, "new category");
    let category = owner
        .space_details
        .as_ref()
        .unwrap()
        .categories
        .iter()
        .find(|c| c.name == "category-a")
        .unwrap()
        .id
        .clone();
    edit_category(&mut owner, category.clone());
    owner.space_action.as_mut().unwrap().name = "category-b".into();
    complete(&mut owner, "rename category");
    assert!(
        owner
            .space_details
            .as_ref()
            .unwrap()
            .categories
            .iter()
            .any(|c| c.name == "category-b")
    );
    open(&mut owner, Action::Channel);
    let form = owner.space_action.as_mut().unwrap();
    form.name = "channel-a".into();
    form.description = "topic".into();
    form.category = Some(category.clone());
    complete(&mut owner, "channel with topic");
    let channel = owner
        .channels
        .iter()
        .find(|c| c.name == "channel-a")
        .unwrap()
        .id
        .clone();
    edit_channel(&mut owner, channel.clone());
    let form = owner.space_action.as_mut().unwrap();
    assert_eq!(form.description, "topic");
    form.name = "channel-b".into();
    form.description = "new topic".into();
    complete(&mut owner, "edit channel");
    assert!(
        owner
            .channels
            .iter()
            .any(|c| c.name == "channel-b" && c.topic.as_deref() == Some("new topic"))
    );
    edit_category(&mut owner, category.clone());
    owner.space_action.as_mut().unwrap().removing = true;
    complete(&mut owner, "delete category but retain channel");
    assert!(
        owner
            .channels
            .iter()
            .any(|c| c.id == channel && c.category_id.is_none())
    );
    edit_channel(&mut owner, channel.clone());
    owner.space_action.as_mut().unwrap().removing = true;
    complete(&mut owner, "delete channel");
    assert!(!owner.channels.iter().any(|c| c.id == channel));
    let new_owner = peer.session.as_ref().unwrap().user.id.clone();
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "verify new owner is a member",
        |a, _| {
            !a.loading_space_details
                && a.space_details
                    .as_ref()
                    .is_some_and(|s| s.members.iter().any(|m| m.user_id == new_owner))
        },
    );
    open(&mut owner, Action::EditSpace);
    let form = owner.space_action.as_mut().unwrap();
    form.target = Some(new_owner.clone());
    form.settings.confirm = "Каталог".into();
    assert!(!form.valid());
    owner.submit_space_action();
    assert!(!owner.space_action.as_ref().unwrap().busy);
    let form = owner.space_action.as_mut().unwrap();
    form.settings.confirm = "Каталог 2".into();
    form.target = Some("missing".into());
    owner.submit_space_action();
    assert!(owner.space_action.as_ref().unwrap().error.is_some());
    owner.space_action.as_mut().unwrap().target = Some(new_owner.clone());
    complete(&mut owner, "transfer disposable space");
    wait_for(
        &mut peer,
        &mut HashSet::new(),
        "receive ownership and reset old title",
        |a, _| {
            !a.loading_space_details
                && a.space_details.as_ref().is_some_and(|s| {
                    s.id == id && s.owner_id == new_owner && s.owner_title.is_none()
                })
        },
    );
    assert_eq!(owner.space_details.as_ref().unwrap().owner_id, new_owner);
    open(&mut owner, Action::EditSpace);
    let form = owner.space_action.as_mut().unwrap();
    form.removing = true;
    form.settings.confirm = "Каталог 2".into();
    assert!(!form.valid());
    open(&mut peer, Action::EditSpace);
    let form = peer.space_action.as_mut().unwrap();
    form.removing = true;
    assert!(!form.valid());
    form.settings.confirm = "Каталог 2".into();
    assert!(form.valid());
    complete(&mut peer, "delete disposable space");
    assert!(!peer.spaces.iter().any(|s| s.id == id));
    // The server does not broadcast a space deletion. Reopening its channel
    // list must remove the stale entry when the details endpoint reports 404.
    owner.load_channels(id.clone());
    wait_for(
        &mut owner,
        &mut HashSet::new(),
        "refresh removed space",
        |a, _| !a.spaces.iter().any(|s| s.id == id),
    );
}

#[cfg(test)]
#[test]
fn space_appearance_keeps_uploads_on_their_original_server() {
    let mut app = App::new(&egui::Context::default()).unwrap();
    open(&mut app, Action::CreateSpace);
    let form = app.space_action.as_mut().unwrap();
    let local = Url::parse("https://a.example").unwrap();
    let remote = Url::parse("https://b.example").unwrap();
    form.switch_origin(local.clone());
    form.icon = "local.png".into();
    form.avatar_color = "sky".into();
    form.switch_origin(local.clone());
    assert_eq!(form.values()["icon"], "local.png");
    form.switch_origin(remote);
    form.busy = true;
    form.picking = Some(ImageKind::SpaceIcon);
    app.apply_space_image(local, ImageKind::SpaceIcon, Ok(Some("stale.png".into())));
    let form = app.space_action.as_ref().unwrap();
    assert!(form.busy);
    assert_eq!(form.values()["avatarColor"], "sky");
    assert!(form.values().get("icon").is_none());
    assert!(form.values().get("banner").is_none());
}

#[cfg(test)]
#[test]
fn edit_channel_preserves_voice_vibe_and_unicode_limits() {
    let mut app = App::new(&egui::Context::default()).unwrap();
    open(&mut app, Action::EditChannel);
    let form = app.space_action.as_mut().unwrap();
    form.voice = true;
    form.description = "vibe URL".into();
    form.name = "🎧".repeat(51);
    assert!(!form.valid());
    form.name = "🎧".repeat(50);
    assert!(form.valid());
    assert!(form.values().get("topic").is_none());
    form.original = form.values();
    assert!(!form.valid());
    form.name = "studio".into();
    assert_eq!(form.changes(), json!({"name":"studio"}));
}
