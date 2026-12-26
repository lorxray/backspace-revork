//! Settings for the selected space share one draft across the overview,
//! discovery and member sections. Authority and uploads follow its origin.
use super::{Action, Dialog, Icon, open, ui_style};
use crate::i18n::t;
use crate::{
    App, Update,
    api::{ApiError, Space, read_json},
    ui::{ACCENT, DANGER, SECONDARY, TEXT, semibold},
    ui_settings::{card, nav_button},
};
use eframe::egui::{
    self, Align2, Color32, Frame, Rect, RichText, ScrollArea, Stroke, TextEdit, Ui, vec2,
};
use reqwest::Method;
use serde::Deserialize;

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash)]
enum Page {
    #[default]
    Overview,
    Discovery,
    Members,
}
impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Overview => t("spaces.settings.nav.tabs.overview"),
            Self::Discovery => t("spaces.settings.nav.tabs.discovery"),
            Self::Members => t("common.labels.members"),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Flags {
    discovery_enabled: bool,
    directory_enabled: bool,
    directory_configured: bool,
}

#[derive(Default)]
pub(super) struct State {
    page: Page,
    edit_title: bool,
    flags: Option<Result<Flags, String>>,
    fetching: bool,
    pub(super) listed: bool,
    listing_prompt: bool,
    pub(super) confirm: String,
}

pub(crate) fn edit_owner_title(app: &mut App) {
    open(app, Action::EditSpace);
    if let Some(form) = app
        .space_action
        .as_mut()
        .filter(|form| form.owner_title.is_some())
    {
        form.settings.page = Page::Members;
        form.settings.edit_title = true;
    }
}

#[cfg(test)]
impl State {
    pub(super) fn discovery_available(&self) -> bool {
        matches!(&self.flags, Some(Ok(flags)) if flags.discovery_enabled)
    }
}

pub(super) fn load(app: &mut App) {
    let Some(form) = app.space_action.as_ref() else {
        return;
    };
    let Some(space) = form.space.clone() else {
        return;
    };
    let Some(session) = app.session_for_space(&space).cloned() else {
        return;
    };
    let Some(form) = app.space_action.as_mut() else {
        return;
    };
    if form.settings.fetching || form.action != Action::EditSpace {
        return;
    }
    form.settings.fetching = true;
    let api = app.api.clone();
    app.launch(async move {
        let flags = async {
            read_json(api.authorized(&session, Method::GET, ["api", "settings", "streaming"])?)
                .await
        }
        .await;
        Update::SpaceDiscovery(space, flags)
    });
}

pub(crate) fn apply(app: &mut App, space: String, result: Result<Flags, ApiError>) {
    if let Some(form) = app
        .space_action
        .as_mut()
        .filter(|f| f.space.as_ref() == Some(&space) && f.settings.fetching)
    {
        form.settings.flags = Some(result.map_err(|e| e.to_string()));
        form.settings.fetching = false;
    }
}

#[derive(Default)]
enum Intent {
    #[default]
    None,
    Submit,
    Roles,
    Moderate(String, crate::moderation::MemberAction),
    Open(Action),
}

impl Dialog {
    pub(super) fn owner_action_allowed(&self, app: &App) -> bool {
        let Some(id) = self.space.as_ref() else {
            return false;
        };
        let Some(details) = app.space_details.as_ref().filter(|s| &s.id == id) else {
            return false;
        };
        let owner = app
            .session_for_space(id)
            .is_some_and(|s| s.user.id == details.owner_id);
        let same_space = app
            .spaces
            .iter()
            .any(|s| &s.id == id && s.name.trim() == self.settings.confirm);
        owner
            && same_space
            && self.valid()
            && !app.loading_space_details
            && (self.removing && self.target.is_none()
                || !self.removing
                    && self.target.as_ref().is_some_and(|id| {
                        id != &details.owner_id && details.members.iter().any(|m| &m.user_id == id)
                    }))
    }

    fn cancel_owner_action(&mut self) {
        self.target = None;
        self.removing = false;
        self.settings.confirm.clear();
        self.error = None;
    }

    fn owner_controls(&mut self, ui: &mut Ui, app: &App, intent: &mut Intent) {
        let Some(details) = app.space_details.as_ref() else {
            return;
        };
        if !app
            .space_session()
            .is_some_and(|s| s.user.id == details.owner_id)
        {
            return;
        }
        ui.label(
            RichText::new("ОПАСНАЯ ЗОНА")
                .font(semibold(11.))
                .color(DANGER),
        );
        card(ui, |ui| {
            if self.removing || self.target.is_some() {
                let name = self.original["name"].as_str().unwrap_or_default();
                if let Some(target) = &mut self.target {
                    ui.label(
                        "Выберите нового владельца. После передачи вы станете обычным участником.",
                    );
                    let label = details
                        .members
                        .iter()
                        .find(|m| m.user_id == *target)
                        .map_or_else(
                            || "Выбрать участника".to_owned(),
                            |m| format!("{} · @{}", m.name(), m.user.account.username),
                        );
                    egui::ComboBox::from_id_salt("new-space-owner")
                        .selected_text(label)
                        .width(ui.available_width().min(360.))
                        .show_ui(ui, |ui| {
                            for m in details
                                .members
                                .iter()
                                .filter(|m| m.user_id != details.owner_id)
                            {
                                if ui
                                    .selectable_value(
                                        target,
                                        m.user_id.clone(),
                                        format!("{} · @{}", m.name(), m.user.account.username),
                                    )
                                    .changed()
                                {
                                    self.settings.confirm.clear();
                                }
                            }
                        });
                } else {
                    ui.colored_label(
                        DANGER,
                        "Пространство, каналы, сообщения и файлы будут удалены навсегда.",
                    );
                }
                ui.label(format!("Для подтверждения введите название «{name}»"));
                ui.add(
                    TextEdit::singleline(&mut self.settings.confirm)
                        .char_limit(100)
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal_wrapped(|ui| {
                    if ui.button(t("common.actions.cancel")).clicked() {
                        self.cancel_owner_action();
                        return;
                    }
                    let action = if self.removing {
                        "Удалить пространство навсегда"
                    } else {
                        t("spaces.settings.overview.transfer.button")
                    };
                    if ui
                        .add_enabled(
                            self.owner_action_allowed(app),
                            egui::Button::new(RichText::new(action).color(DANGER)),
                        )
                        .clicked()
                    {
                        *intent = Intent::Submit;
                    }
                });
            } else {
                let clean = self.changes().as_object().is_some_and(|v| v.is_empty());
                if !clean {
                    ui.weak(
                        "Сохраните или отмените изменения перед сменой владельца или удалением.",
                    );
                }
                ui.add_enabled_ui(clean, |ui| {
                    ui.label(
                        RichText::new(t("spaces.settings.overview.transfer.description"))
                            .size(12.)
                            .color(ui_style::MUTED),
                    );
                    let transfer = egui::Button::new(
                        RichText::new(t("spaces.settings.overview.transfer.button"))
                            .font(semibold(14.))
                            .color(Color32::WHITE),
                    )
                    .fill(Color32::from_rgb(252, 211, 77))
                    .corner_radius(5)
                    .min_size(vec2(ui.available_width().min(221.), 36.));
                    if ui
                        .add_enabled(
                            details
                                .members
                                .iter()
                                .any(|m| m.user_id != details.owner_id),
                            transfer,
                        )
                        .clicked()
                    {
                        self.target = Some(String::new());
                    }
                    ui.add_space(6.);
                    ui_style::rule(ui);
                    ui.add_space(6.);
                    ui.label(
                        RichText::new(t("spaces.settings.overview.delete.description"))
                            .size(12.)
                            .color(ui_style::MUTED),
                    );
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(t("spaces.settings.overview.delete.button"))
                                    .font(semibold(14.))
                                    .color(Color32::WHITE),
                            )
                            .fill(DANGER)
                            .corner_radius(5)
                            .min_size(vec2(ui.available_width().min(190.), 36.)),
                        )
                        .clicked()
                    {
                        self.removing = true;
                    }
                });
            }
        });
    }

    fn overview(&mut self, ui: &mut Ui, app: &App, intent: &mut Intent) {
        let textures = [&self.icon, &self.banner].map(|name| {
            if name.is_empty() {
                return None;
            }
            app.profile_image_at(self.origin.as_ref()?, name)
        });
        section(ui, "ОФОРМЛЕНИЕ ПРОСТРАНСТВА");
        card(ui, |ui| {
            ui.add_enabled_ui(!self.removing && self.target.is_none(), |ui| {
                self.appearance(ui, textures.each_ref().map(Option::as_ref));
                ui.label(
                    RichText::new(t("spaces.settings.overview.nameLabel"))
                        .size(12.)
                        .color(SECONDARY),
                );
                ui.add(
                    TextEdit::singleline(&mut self.name)
                        .char_limit(100)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(12, 10))
                        .font(semibold(14.)),
                );
            });
        });
        ui.add_space(10.);
        self.owner_controls(ui, app, intent);
    }

    fn discovery(&mut self, ui: &mut Ui, intent: &mut Intent) {
        let flags = match &self.settings.flags {
            Some(Ok(flags)) => Some(flags),
            Some(Err(message)) => {
                ui.colored_label(DANGER, message);
                if ui.button(t("common.actions.retry")).clicked() {
                    self.settings.flags = None;
                }
                None
            }
            None => {
                ui.spinner();
                None
            }
        };
        let configured = flags.is_some_and(|f| f.directory_configured);
        let enabled = flags.is_some_and(|f| f.directory_enabled);
        if flags.is_some_and(|f| !f.discovery_enabled) {
            let yellow = Color32::from_rgb(250, 204, 21);
            Frame::NONE
                .fill(yellow.gamma_multiply(0.10))
                .stroke(Stroke::new(1.0_f32, yellow.gamma_multiply(0.32)))
                .corner_radius(4)
                .inner_margin(13)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(t("spaces.settings.discovery.disabledNotice"))
                            .color(yellow)
                            .size(13.),
                    );
                });
            ui.add_space(12.);
        }
        section(ui, "ВИДИМОСТЬ");
        ui.label(
            RichText::new(t("spaces.settings.discovery.visibility.hint"))
                .size(12.)
                .color(ui_style::MUTED),
        );
        card(ui, |ui| {
            for (value, label, help) in [
                (
                    "private",
                    t("spaces.settings.discovery.visibility.options.private.label"),
                    "Присоединиться могут только те, у кого есть ссылка приглашения",
                ),
                (
                    "request",
                    t("spaces.settings.discovery.visibility.options.request.label"),
                    "Видно в разделе «Обзор». Можно запросить вступление",
                ),
                (
                    "public",
                    t("spaces.settings.discovery.visibility.options.public.label"),
                    "Видно в разделе «Обзор». Присоединиться может любой",
                ),
            ] {
                let selected = self.visibility == value;
                let row = Frame::NONE
                    .fill(Color32::from_white_alpha(if selected { 39 } else { 0 }))
                    .inner_margin(10)
                    .corner_radius(4)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            ui.set_min_height(36.);
                            let dot = ui.allocate_space(vec2(16., 16.)).1.center();
                            ui.painter().circle_filled(
                                dot,
                                6.,
                                if selected {
                                    ACCENT
                                } else {
                                    Color32::from_gray(60)
                                },
                            );
                            ui.painter().circle_stroke(
                                dot,
                                5.75,
                                Stroke::new(
                                    1.0_f32,
                                    if selected {
                                        TEXT
                                    } else {
                                        Color32::from_gray(130)
                                    },
                                ),
                            );
                            if selected {
                                ui.painter().circle_filled(dot, 3., Color32::WHITE);
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.;
                                ui.label(RichText::new(label).font(semibold(14.)));
                                ui.label(RichText::new(help).size(12.).color(ui_style::MUTED));
                            });
                        });
                    });
                let control = row.response.interact(egui::Sense::click());
                control.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::RadioButton,
                        ui.is_enabled(),
                        selected,
                        label,
                    )
                });
                if control.clicked() {
                    self.visibility = value.into();
                    self.settings.listing_prompt = false;
                    if value == "private" {
                        self.settings.listed = false;
                    }
                }
            }
        });
        ui.add_space(9.);
        section(ui, "ВНЕШНЕЕ ПРОСТРАНСТВО");
        card(ui, |ui| {
            let allowed = configured && enabled && self.visibility != "private";
            let mut list = self.settings.listed;
            ui.add_enabled_ui(allowed || list, |ui| {
                if ui_style::toggle_detail(
                    ui,
                    t("spaces.settings.discovery.directory.label"),
                    Some(t("spaces.settings.discovery.directory.hint")),
                    &mut list,
                ) {
                    self.settings.listing_prompt = list;
                    if !list {
                        self.settings.listed = false;
                    }
                }
            });
            if flags.is_some() && !allowed {
                ui.label(
                    RichText::new(if !configured {
                        t("spaces.settings.discovery.directory.notConfigured")
                    } else if !enabled {
                        "Администратор сервера отключил добавление в каталог."
                    } else {
                        "Закрытое пространство нельзя добавить в каталог."
                    })
                    .size(12.)
                    .color(SECONDARY),
                );
            }
            ui.label(RichText::new("После добавления станут общедоступными название, описание, значок, баннер, число участников пространства и адрес этого сервера. Посетители каталога загружают значок и баннер с этого сервера.").size(12.).color(ui_style::MUTED));
            if self.settings.listing_prompt && allowed {
                ui.horizontal_wrapped(|ui| {
                    if ui.button(t("common.actions.cancel")).clicked() {
                        self.settings.listing_prompt = false
                    }
                    if ui.button("Подтвердить добавление").clicked() {
                        self.settings.listed = true;
                        self.settings.listing_prompt = false;
                    }
                });
            }
        });
        ui.add_space(9.);
        section(ui, "ОПИСАНИЕ");
        ui.add(
            TextEdit::multiline(&mut self.description)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .char_limit(200),
        );
        if self.visibility == "request" && ui.button("Заявки на вступление").clicked()
        {
            *intent = Intent::Open(Action::Requests);
        }
    }

    fn members(&mut self, ui: &mut Ui, app: &App, intent: &mut Intent) {
        let Some(details) = app.space_details.as_ref() else {
            ui.spinner();
            return;
        };
        if self.settings.edit_title
            && let Some(title) = &mut self.owner_title
        {
            section(ui, "НАЗВАНИЕ РОЛИ ВЛАДЕЛЬЦА");
            ui.add(
                TextEdit::singleline(title)
                    .hint_text(t("spaces.settings.members.owner"))
                    .desired_width(f32::INFINITY)
                    .char_limit(32),
            );
        }
        ui.label(
            RichText::new(t("spaces.settings.members.description"))
                .size(12.)
                .color(ui_style::MUTED),
        );
        ui.add_space(9.);
        section(ui, &format!("УЧАСТНИКИ ({})", details.members.len()));
        Frame::NONE
            .fill(Color32::from_rgb(25, 25, 32))
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(16, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.;
                for member in &details.members {
                    ui.push_id(&member.user_id, |ui| {
                        let owner = member.user_id == details.owner_id;
                        let role = member.top_role();
                        let role_name = if owner {
                            details
                                .owner_title
                                .as_deref()
                                .unwrap_or(t("spaces.settings.members.owner"))
                        } else {
                            role.map_or(t("spaces.settings.members.noRoles"), |r| r.name.as_str())
                        };
                        let color = if owner || role.is_some() {
                            member.chat_color(owner)
                        } else {
                            ui_style::MUTED
                        };
                        let access = crate::moderation::available(app, member);
                        let show_controls = access && ui.available_width() > 350.;
                        let row = ui.horizontal(|ui| {
                            ui.set_min_height(50.);
                            let avatar = crate::ui::avatar_at(
                                ui,
                                app,
                                &member.user.account,
                                32.,
                                self.origin.as_ref(),
                            );
                            let dot = avatar.rect.right_bottom() - vec2(4., 4.);
                            ui.painter().circle_filled(dot, 5., ui_style::CARD);
                            ui.painter()
                                .circle_filled(dot, 3., member.user.status.color());
                            ui.vertical(|ui| {
                                ui.set_width(
                                    (ui.available_width() - if show_controls { 192. } else { 0. })
                                        .max(40.),
                                );
                                ui.spacing_mut().item_spacing.y = 2.;
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(member.name()).font(semibold(14.)),
                                    )
                                    .truncate(),
                                );
                                let badge = if owner || role.is_some() {
                                    color.gamma_multiply(0.15)
                                } else {
                                    Color32::TRANSPARENT
                                };
                                Frame::NONE
                                    .fill(badge)
                                    .corner_radius(4)
                                    .inner_margin(egui::Margin::symmetric(5, 2))
                                    .show(ui, |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(role_name).size(10.).color(color),
                                            )
                                            .truncate(),
                                        );
                                    });
                            });
                            if owner && self.owner_title.is_some() && row_owner_edit(ui) {
                                self.settings.edit_title = true;
                            }
                            if show_controls
                                && let Some(action) =
                                    crate::moderation::member_controls(ui, app, member)
                            {
                                *intent = Intent::Moderate(member.user_id.clone(), action);
                            }
                        });
                        if access {
                            let mut rect = row.response.rect;
                            if show_controls {
                                rect.max.x = (rect.max.x - 192.).max(rect.min.x + 32.);
                            }
                            if ui
                                .interact(
                                    rect,
                                    ui.make_persistent_id("edit-member"),
                                    egui::Sense::click(),
                                )
                                .on_hover_text("Управление участником")
                                .clicked()
                            {
                                *intent = Intent::Moderate(
                                    member.user_id.clone(),
                                    crate::moderation::MemberAction::Manage,
                                );
                            }
                        }
                    });
                }
            });
    }
}

fn section(ui: &mut Ui, label: &str) {
    ui.label(
        RichText::new(label)
            .font(semibold(11.))
            .color(ui_style::MUTED),
    );
}

fn row_owner_edit(ui: &mut Ui) -> bool {
    let response = ui.interact(
        ui.min_rect(),
        ui.make_persistent_id("edit-owner-title"),
        egui::Sense::click(),
    );
    response
        .on_hover_text("Изменить название роли владельца")
        .clicked()
}

fn navigation(ui: &mut Ui, app: &App, form: &mut Dialog, space: &Space, intent: &mut Intent) {
    let bans = can_ban(app, form);
    let roles = crate::space_permissions::available(app);
    let nav_frame = Frame::NONE
        .fill(Color32::from_rgb(20, 20, 26))
        .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(18)))
        .corner_radius(8);
    nav_frame.inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(36., 36.), egui::Sense::hover());
            crate::ui_navigation::space_icon(ui, app, space, r, 18);
            ui.add(egui::Label::new(RichText::new(&space.name).font(semibold(14.))).truncate())
                .on_hover_text(&space.name);
        });
    });
    let height = ui.available_height();
    nav_frame.inner_margin(8).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_min_height((height - 18.).max(0.));
        ui.spacing_mut().item_spacing.y = 0.;
        let heading = |ui: &mut Ui, label: &str| {
            let r = ui.allocate_space(vec2(ui.available_width(), 23.)).1;
            ui.painter().text(
                r.left_center() + vec2(12., 0.),
                Align2::LEFT_CENTER,
                label,
                semibold(10.),
                ui_style::MUTED,
            );
        };
        heading(ui, "ОБЩИЕ");
        for page in [Page::Overview, Page::Discovery] {
            if nav_button(ui, page.title(), form.settings.page == page) {
                form.cancel_owner_action();
                form.settings.page = page;
            }
        }
        ui.add_space(8.);
        ui_style::rule(ui);
        ui.add_space(8.);
        heading(ui, "УПРАВЛЕНИЕ");
        if nav_button(
            ui,
            t("common.labels.members"),
            form.settings.page == Page::Members,
        ) {
            form.cancel_owner_action();
            form.settings.page = Page::Members;
        }
        if roles && nav_button(ui, t("spaces.settings.nav.tabs.roles"), false) {
            *intent = Intent::Roles;
        }
        if bans && nav_button(ui, t("spaces.settings.nav.tabs.bans"), false) {
            *intent = Intent::Open(Action::Bans);
        }
    });
}

fn panel(
    ctx: &egui::Context,
    app: &App,
    form: &mut Dialog,
    space: &Space,
    intent: &mut Intent,
) -> bool {
    let available = ctx.content_rect().size();
    let width = (available.x * 0.9).min(1152.) - 2.;
    let height = available.y * 0.85 - 2.;
    let mut close = false;
    let dialog = egui::Modal::new(egui::Id::new("space-settings"))
        .frame(
            ui_style::modal_frame(ctx)
                .fill(Color32::from_rgb(18, 18, 24))
                .inner_margin(egui::Margin::ZERO)
                .corner_radius(12)
                .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(14))),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            let area = ui.allocate_space(vec2(width, height)).1;
            let mut inner = area.shrink(16.);
            let wide = width >= 600.;
            let nav_rect = Rect::from_min_size(
                inner.min,
                vec2(
                    if wide {
                        176.
                    } else {
                        (inner.width() - 36.).max(90.)
                    },
                    inner.height(),
                ),
            );
            let mut nav = ui.new_child(egui::UiBuilder::new().max_rect(nav_rect));
            nav.spacing_mut().item_spacing = vec2(12., 12.);
            nav.add_enabled_ui(!form.busy, |ui| {
                if wide {
                    ScrollArea::vertical()
                        .id_salt("space-settings-nav")
                        .auto_shrink([false, false])
                        .show(ui, |ui| navigation(ui, app, form, space, intent));
                } else {
                    egui::ComboBox::from_id_salt("space-settings-page")
                        .selected_text(form.settings.page.title())
                        .width(ui.available_width().min(250.))
                        .show_ui(ui, |ui| {
                            for page in [Page::Overview, Page::Discovery, Page::Members] {
                                if ui
                                    .selectable_value(&mut form.settings.page, page, page.title())
                                    .changed()
                                {
                                    form.cancel_owner_action();
                                }
                            }
                            if crate::space_permissions::available(app)
                                && ui.button(t("spaces.settings.nav.tabs.roles")).clicked()
                            {
                                *intent = Intent::Roles;
                            }
                            if can_ban(app, form)
                                && ui.button(t("spaces.settings.nav.tabs.bans")).clicked()
                            {
                                *intent = Intent::Open(Action::Bans);
                            }
                        });
                }
            });
            if wide {
                inner.min.x += if form.settings.page == Page::Members {
                    208.
                } else {
                    204.
                };
                inner.min.y += 10.;
                if inner.width() < 668. {
                    inner.max.x -= 38.;
                }
                if inner.width() > 592. {
                    inner = Rect::from_center_size(inner.center(), vec2(592., inner.height()));
                }
            } else {
                inner.min.y += 42.;
            }
            inner.max.y = area.bottom();
            let mut body = ui.new_child(egui::UiBuilder::new().max_rect(inner));
            body.set_clip_rect(ui.clip_rect().intersect(inner));
            body.spacing_mut().item_spacing = vec2(8., 9.);
            body.add_enabled_ui(!form.busy, |ui| {
                ScrollArea::vertical()
                    .id_salt(("space-settings-body", form.settings.page))
                    .max_height(inner.height().max(20.))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(form.settings.page.title())
                                .font(semibold(18.))
                                .color(TEXT),
                        );
                        ui.add_space(if form.settings.page == Page::Overview {
                            20.
                        } else {
                            19.
                        });
                        match form.settings.page {
                            Page::Overview => form.overview(ui, app, intent),
                            Page::Discovery => form.discovery(ui, intent),
                            Page::Members => form.members(ui, app, intent),
                        }
                        if let Some(message) = &form.error {
                            ui.colored_label(DANGER, message);
                        }
                        if form.busy {
                            ui.spinner();
                        }
                        if form.target.is_none()
                            && !form.removing
                            && form.changes().as_object().is_some_and(|o| !o.is_empty())
                        {
                            ui.horizontal_wrapped(|ui| {
                                if ui_style::primary(
                                    ui,
                                    t("admin.invites.editModal.submit"),
                                    form.valid() && !form.settings.listing_prompt,
                                )
                                .clicked()
                                {
                                    *intent = Intent::Submit;
                                }
                                if ui.button("Отменить").clicked() {
                                    *intent = Intent::Open(Action::EditSpace);
                                }
                            });
                        }
                        ui.add_space(16.);
                    });
            });
            let rect = Rect::from_min_size(area.right_top() + vec2(-48., 16.), vec2(32., 32.));
            let mut corner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            corner
                .painter()
                .circle_filled(rect.center(), 16., Color32::from_rgb(28, 28, 37));
            close = ui_style::icon_button(
                &mut corner,
                Icon::Close,
                t("common.actions.close"),
                [32., 32.],
                !form.busy,
            )
            .clicked();
        });
    close || dialog.should_close()
}

fn can_ban(app: &App, form: &Dialog) -> bool {
    let permissions = app
        .space_details
        .as_ref()
        .and_then(|s| s.my_permissions.as_deref()?.parse::<u64>().ok())
        .unwrap_or_default();
    form.owner_title.is_some() || permissions & (1 | (1 << 7)) != 0
}

pub(super) fn render(ctx: &egui::Context, app: &mut App) {
    let Some(mut form) = app.space_action.take() else {
        return;
    };
    let Some(space) = app
        .spaces
        .iter()
        .find(|space| Some(&space.id) == form.space.as_ref() && form.space == app.selected_space)
    else {
        return;
    };
    let mut intent = Intent::None;
    let close = panel(ctx, app, &mut form, space, &mut intent);
    if close && !form.busy {
        if form.removing || form.target.is_some() {
            form.cancel_owner_action();
            app.space_action = Some(form);
        }
        return;
    }
    let needs_flags = form.settings.page == Page::Discovery
        && form.settings.flags.is_none()
        && !form.settings.fetching;
    let picking = !form.busy && form.picking.is_some();
    if matches!(intent, Intent::Open(Action::Bans | Action::Requests))
        && form.changes().as_object().is_some_and(|v| !v.is_empty())
    {
        form.error = Some("Сначала сохраните или отмените изменения.".into());
        intent = Intent::None;
    }
    app.space_action = Some(form);
    if needs_flags {
        load(app);
    }
    if picking {
        app.pick_space_image();
        return;
    }
    match intent {
        Intent::Open(action) => open(app, action),
        Intent::Submit => app.submit_space_action(),
        Intent::Moderate(id, action) => app.confirm_member_action(id, action),
        Intent::Roles => app.open_roles(),
        Intent::None => {}
    }
}
