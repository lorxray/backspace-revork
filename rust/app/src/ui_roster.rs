use crate::i18n::t;
use eframe::egui::{
    self, Align, Color32, Frame, Layout, Margin, Popup, PopupCloseBehavior, RectAlign, RichText,
    ScrollArea, Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};
use reqwest::Method;
use serde::Deserialize;

use crate::{
    App,
    api::{Api, ApiError, Channel, Session, User, read_json},
};

pub(crate) const WIDTH: f32 = 240.0;
const SURFACE: Color32 = Color32::from_rgb(26, 26, 35);
const TEXT: Color32 = Color32::from_rgb(239, 239, 239);
const SECONDARY: Color32 = Color32::from_rgb(160, 160, 170);
const MUTED: Color32 = Color32::from_rgb(92, 92, 104);
const ROSE: Color32 = Color32::from_rgb(253, 164, 175);
const HOVER: Color32 = Color32::from_rgb(40, 40, 48);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SpaceDetails {
    pub(crate) id: String,
    pub(crate) owner_id: String,
    pub(crate) my_permissions: Option<String>,
    pub(crate) owner_title: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) visibility: Option<String>,
    #[serde(default)]
    pub(crate) categories: Vec<ChannelCategory>,
    #[serde(default)]
    pub(crate) members: Vec<Member>,
    #[serde(default)]
    pub(crate) roles: Vec<Role>,
    #[serde(default)]
    pub(crate) channels: Vec<Channel>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChannelCategory {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) position: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Member {
    pub(crate) user_id: String,
    nickname: Option<String>,
    pub(crate) user: MemberUser,
    #[serde(default)]
    roles: Vec<Role>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MemberUser {
    #[serde(flatten)]
    pub(crate) account: User,
    #[serde(default)]
    pub(crate) status: Presence,
    bio: Option<String>,
    custom_status: Option<String>,
    accent_color: Option<String>,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Presence {
    Online,
    Idle,
    Dnd,
    #[default]
    #[serde(other)]
    Offline,
}

impl Presence {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Online => t("common.states.online"),
            Self::Idle => t("common.states.idle"),
            Self::Dnd => t("common.states.doNotDisturb"),
            Self::Offline => t("common.states.offline"),
        }
    }

    pub(crate) fn color(self) -> Color32 {
        match self {
            Self::Online => Color32::from_rgb(134, 239, 172),
            Self::Idle => Color32::from_rgb(252, 211, 77),
            Self::Dnd => Color32::from_rgb(252, 165, 165),
            Self::Offline => Color32::from_rgb(58, 58, 68),
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Role {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) color: String,
    pub(crate) position: i32,
    pub(crate) permissions: Option<String>,
}

pub(crate) fn hex_color(color: &str) -> Option<Color32> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let rgb = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some(Color32::from_rgb(rgb[1], rgb[2], rgb[3]))
}

impl Member {
    pub(crate) fn has_role(&self, id: &str) -> bool {
        self.roles.iter().any(|role| role.id == id)
    }

    pub(crate) fn top_role_position(&self, space: &str) -> i32 {
        let space = crate::federation::wire_id(space);
        self.roles
            .iter()
            .filter(|role| role.id != space)
            .map(|role| role.position)
            .max()
            .unwrap_or(0)
            .max(0)
    }

    pub(crate) fn has_any_role(&self, ids: &[String]) -> bool {
        self.roles.iter().any(|role| ids.contains(&role.id))
    }
    pub(crate) fn name(&self) -> &str {
        self.nickname
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                self.user
                    .account
                    .display_name
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
            })
            .unwrap_or(&self.user.account.username)
    }

    pub(crate) fn top_role(&self) -> Option<&Role> {
        self.roles.iter().rev().max_by_key(|role| role.position)
    }

    pub(crate) fn chat_color(&self, is_owner: bool) -> Color32 {
        self.top_role()
            .and_then(|role| hex_color(&role.color))
            .unwrap_or(if is_owner {
                ROSE
            } else {
                Color32::from_rgb(196, 196, 204)
            })
    }

    fn color(&self, is_owner: bool) -> Color32 {
        let role_color = self
            .top_role()
            .and_then(|role| hex_color(&role.color))
            .or_else(|| is_owner.then_some(ROSE));
        match (self.user.status == Presence::Offline, role_color) {
            (true, Some(color)) => color.gamma_multiply(0.6),
            (true, None) => MUTED,
            (false, Some(color)) => color,
            (false, None) => TEXT,
        }
    }
}

impl Api {
    pub(crate) async fn space_details(
        &self,
        session: &Session,
        space_id: &str,
    ) -> Result<SpaceDetails, ApiError> {
        read_json(self.authorized(session, Method::GET, ["api", "spaces", space_id])?).await
    }
}

#[derive(PartialEq, Eq)]
enum GroupKey<'a> {
    Owner,
    Role(&'a str),
    Online,
    Offline,
}

struct Group<'a> {
    key: GroupKey<'a>,
    heading: &'a str,
    priority: i32,
    members: Vec<&'a Member>,
}

fn groups(details: &SpaceDetails) -> Vec<Group<'_>> {
    let mut groups: Vec<Group<'_>> = Vec::new();
    for member in &details.members {
        let (key, heading, priority) = if member.user.status == Presence::Offline {
            (GroupKey::Offline, t("common.states.offline"), i32::MIN)
        } else if member.user_id == details.owner_id {
            (
                GroupKey::Owner,
                details
                    .owner_title
                    .as_deref()
                    .unwrap_or(t("dm.roster.owner")),
                i32::MAX,
            )
        } else if let Some(role) = member.top_role() {
            (GroupKey::Role(&role.id), role.name.as_str(), role.position)
        } else {
            (GroupKey::Online, t("common.states.online"), -1)
        };
        if let Some(group) = groups.iter_mut().find(|group| group.key == key) {
            group.members.push(member);
        } else {
            groups.push(Group {
                key,
                heading,
                priority,
                members: vec![member],
            });
        }
    }
    groups.sort_by_key(|group| std::cmp::Reverse(group.priority));
    groups
}

enum ProfileAction {
    Contact,
    Moderate,
}

pub(crate) fn render(ui: &mut Ui, app: &mut App) {
    let Some(details) = &app.space_details else {
        ui.vertical_centered(|ui| {
            ui.add_space(18.0);
            if app.loading_space_details {
                ui.spinner();
            } else {
                ui.weak(t("native.membersUnavailable"));
            }
        });
        return;
    };

    let mut action = None;
    let owner = app
        .space_session()
        .is_some_and(|session| session.user.id == details.owner_id);
    let mut edit_title = false;
    ScrollArea::vertical()
        .id_salt(("space-members", &details.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE.inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.spacing_mut().interact_size.y = 14.0;
                for group in groups(details) {
                    ui.horizontal(|ui| {
                        ui.add_space(9.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!(
                                    "{} — {}",
                                    if group.key == GroupKey::Owner {
                                        group.heading.to_owned()
                                    } else {
                                        group.heading.to_uppercase()
                                    },
                                    group.members.len()
                                ))
                                .font(crate::ui::semibold(11.0))
                                .color(MUTED),
                            )
                            .truncate(),
                        );
                        if owner && group.key == GroupKey::Owner && ui.available_width() >= 16.0 {
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(16.0, 14.0), Sense::click());
                            crate::ui_style::paint_icon(
                                ui,
                                rect.center(),
                                crate::ui_style::Icon::Edit,
                                if response.hovered() { TEXT } else { MUTED },
                            );
                            edit_title = response.on_hover_text(t("native.editOwner")).clicked();
                        }
                    });
                    ui.add_space(5.0);
                    for member in group.members {
                        if let Some(selected) =
                            member_row(ui, app, member, member.user_id == details.owner_id)
                        {
                            action = Some((member.user.account.clone(), selected));
                        }
                    }
                    ui.add_space(17.0);
                }
            });
        });
    if edit_title {
        crate::space_actions::settings::edit_owner_title(app);
    }
    if let Some((user, action)) = action {
        match action {
            ProfileAction::Contact => {
                if let Some(origin) = app.space_session().map(|session| session.origin.clone()) {
                    app.show_direct();
                    app.open_direct_person(user, origin);
                }
            }
            ProfileAction::Moderate => app.open_moderation(user.id),
        }
    }
}

fn member_row(ui: &mut Ui, app: &App, member: &Member, is_owner: bool) -> Option<ProfileAction> {
    let status = member.user.status;
    let activity = app
        .space_session()
        .and_then(|session| activity_label(app, &member.user.account, &session.origin));
    let custom_status = activity
        .as_deref()
        .or(member.user.custom_status.as_deref())
        .filter(|value| status != Presence::Offline && !value.trim().is_empty());
    let (id, rect) = ui.allocate_space(vec2(ui.available_width(), 46.0));
    let response = ui.interact(rect, id.with(&member.user_id), Sense::click());
    if ui.is_rect_visible(rect) {
        let row_background = if response.hovered() { HOVER } else { SURFACE };
        if response.hovered() {
            ui.painter().rect_filled(rect, 4, row_background);
        }
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                4,
                Stroke::new(1.0_f32, Color32::from_rgb(124, 108, 246)),
                egui::StrokeKind::Inside,
            );
        }
        let mut content = ui.new_child(
            UiBuilder::new()
                .max_rect(rect.shrink2(vec2(8.0, 0.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        content.set_clip_rect(ui.clip_rect().intersect(rect));
        content.spacing_mut().item_spacing.x = 10.0;
        crate::ui::user_avatar(&mut content, app, &member.user.account, 32.0);
        if status == Presence::Offline {
            let [r, g, b, _] = row_background.to_array();
            content.painter().circle_filled(
                pos2(rect.left() + 24.0, rect.center().y),
                16.0,
                Color32::from_rgba_unmultiplied(r, g, b, 102),
            );
        }
        // Match the profile avatar's visible dot and cleared ring around it.
        let dot = pos2(rect.left() + 36.0, rect.center().y + 12.0);
        content.painter().circle_filled(dot, 6.0, row_background);
        content.painter().circle_filled(dot, 3.0, status.color());
        let text_width = content.available_width();
        let text_height = if custom_status.is_some() { 29.0 } else { 18.0 };
        let (text, _) = content.allocate_exact_size(vec2(text_width, text_height), Sense::hover());
        let mut text = content.new_child(
            UiBuilder::new()
                .max_rect(text)
                .layout(Layout::top_down(Align::Min)),
        );
        text.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add(
                egui::Label::new(
                    RichText::new(member.name())
                        .font(crate::ui::semibold(13.5))
                        .color(member.color(is_owner)),
                )
                .truncate(),
            );
            if let Some(status) = custom_status {
                ui.add(egui::Label::new(RichText::new(status).size(10.0).color(MUTED)).truncate());
            }
        });
    }
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, member.name()));
    Popup::from_toggle_button_response(&response)
        .align(RectAlign::LEFT_START)
        .gap(6.0)
        .width(340.0)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            Frame::popup(ui.style())
                .fill(SURFACE)
                .inner_margin(Margin::ZERO)
                .corner_radius(12),
        )
        .show(|ui| profile(ui, app, member, is_owner))
        .and_then(|profile| profile.inner)
}

fn profile(ui: &mut Ui, app: &App, member: &Member, is_owner: bool) -> Option<ProfileAction> {
    let width = (ui.ctx().content_rect().width() - 24.0).clamp(200.0, 340.0);
    ui.set_width(width);
    let (header, _) = ui.allocate_exact_size(vec2(width, 132.0), Sense::hover());
    let banner = egui::Rect::from_min_size(header.min, vec2(width, 80.0));
    let corners = egui::CornerRadius {
        nw: 12,
        ne: 12,
        sw: 0,
        se: 0,
    };
    let account = app.current_profile(&member.user.account);
    let image = account
        .banner
        .as_deref()
        .and_then(|file| app.profile_image_at(&app.space_session()?.origin, file));
    if let Some(texture) = image {
        let original = texture.size_vec2();
        let scale = (width / original.x).max(banner.height() / original.y);
        let uv =
            egui::Rect::from_center_size(egui::pos2(0.5, 0.5), banner.size() / (original * scale));
        egui::Image::new(&texture)
            .uv(uv)
            .corner_radius(corners)
            .paint_at(ui, banner);
    } else if let Some(color) = account
        .accent_color
        .as_deref()
        .or(member.user.accent_color.as_deref())
        .and_then(hex_color)
    {
        ui.painter().rect_filled(banner, corners, color);
    } else {
        let gradient = crate::ui::avatar_gradient(&account.id, account.avatar_color.as_deref());
        let texture = crate::ui_assets::gradient(ui.ctx(), gradient);
        egui::Image::new(&texture)
            .corner_radius(corners)
            .tint(Color32::from_gray(175))
            .paint_at(ui, banner);
    }
    let avatar = header.min + vec2(16.0, 36.0);
    let avatar_rect = egui::Rect::from_min_size(avatar, vec2(80.0, 80.0));
    ui.painter()
        .circle_filled(avatar_rect.center(), 44.0, SURFACE);
    let mut picture = ui.new_child(UiBuilder::new().max_rect(avatar_rect));
    picture.set_clip_rect(ui.clip_rect());
    crate::ui::user_avatar(&mut picture, app, &member.user.account, 80.0);
    let dot = avatar + vec2(72.0, 72.0);
    ui.painter().circle_filled(dot, 10.0, SURFACE);
    ui.painter()
        .circle_filled(dot, 6.0, member.user.status.color());
    Frame::NONE
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: 0,
            bottom: 16,
        })
        .show(ui, |ui| profile_details(ui, app, member, is_owner))
        .inner
}

fn profile_details(
    ui: &mut Ui,
    app: &App,
    member: &Member,
    is_owner: bool,
) -> Option<ProfileAction> {
    let account = app.current_profile(&member.user.account);
    ui.add(
        egui::Label::new(
            RichText::new(member.name())
                .size(16.0)
                .strong()
                .color(member.color(is_owner)),
        )
        .truncate(),
    );
    ui.add(
        egui::Label::new(
            RichText::new(format!("@{}", account.username))
                .size(13.0)
                .color(MUTED),
        )
        .truncate(),
    );
    ui.label(
        RichText::new(
            member
                .user
                .custom_status
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| member.user.status.label()),
        )
        .size(12.0)
        .color(SECONDARY),
    );
    if let Some(activity) = app
        .space_session()
        .and_then(|s| activity_label(app, account, &s.origin))
    {
        ui.label(RichText::new(activity).size(13.0).color(SECONDARY));
    }
    if let Some(bio) = account
        .bio
        .as_deref()
        .or(member.user.bio.as_deref())
        .filter(|bio| !bio.trim().is_empty())
    {
        ui.separator();
        ui.label(
            RichText::new(t("social.profile.aboutMe").to_uppercase())
                .size(11.0)
                .strong()
                .color(MUTED),
        );
        ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
            ui.add(egui::Label::new(bio).wrap().selectable(true));
        });
    }
    if !member.roles.is_empty() {
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for role in &member.roles {
                ui.label(
                    RichText::new(&role.name)
                        .color(hex_color(&role.color).unwrap_or(SECONDARY))
                        .size(11.0),
                );
            }
        });
    }
    let can_contact = app
        .space_session()
        .is_some_and(|session| session.user.id != account.id);
    let contact = can_contact
        && ui
            .add_sized(
                vec2(ui.available_width(), 32.0),
                egui::Button::new(t("social.friend.message")),
            )
            .clicked();
    if contact {
        ui.close();
        return Some(ProfileAction::Contact);
    }
    if crate::moderation::available(app, member)
        && ui
            .add_sized(
                vec2(ui.available_width(), 31.0),
                egui::Button::new(t("native.manageMember")),
            )
            .clicked()
    {
        ui.close();
        return Some(ProfileAction::Moderate);
    }
    None
}

#[derive(Deserialize)]
pub(crate) struct Activity {
    #[serde(rename = "type")]
    kind: String,
    name: String,
    details: Option<String>,
    state: Option<String>,
}

pub(crate) type Activities = std::collections::HashMap<String, Vec<Activity>>;

fn activity_label(app: &App, user: &User, origin: &url::Url) -> Option<String> {
    let list = app.activities.get(&app.space_key(origin, &user.id))?;
    let item = list
        .iter()
        .find(|item| item.kind != "custom")
        .or_else(|| list.first())?;
    let title = match item.kind.as_str() {
        "playing" => t("native.game"),
        "listening" => t("native.listening"),
        "streaming" => t("native.live"),
        "watching" => t("native.watching"),
        _ => "",
    };
    let detail = item
        .details
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or(&item.name);
    let mut line = format!("{title}{detail}");
    if let Some(state) = item.state.as_deref().filter(|value| !value.is_empty()) {
        line.push_str(" · ");
        line.push_str(state);
    }
    Some(line)
}

pub(crate) fn direct(ui: &mut Ui, app: &mut App) {
    let group = app.direct.channels.iter().find(|channel| {
        Some(&channel.id) == app.selected_channel.as_ref() && channel.owner_id.is_some()
    });
    let session = if group.is_some() {
        app.chat_session()
    } else {
        app.social_session()
    };
    let Some(session) = session else { return };
    let mut open = None;
    let mut manage = None;
    let users = group.map_or(&app.direct.social.list.friends, |channel| &channel.members);
    ScrollArea::vertical()
        .id_salt("activity")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE.inner_margin(12).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                if let Some(group) = group {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!(
                                    "{} · {}",
                                    t("common.labels.members"),
                                    users.len()
                                ))
                                .font(crate::ui::semibold(17.0)),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        manage = Some(group.id.clone());
                    }
                } else {
                    ui.label(
                        RichText::new(t("social.activity.title")).font(crate::ui::semibold(20.0)),
                    );
                }
                ui.add_space(12.0);
                let mut rows = users
                    .iter()
                    .map(|user| {
                        let origin = user.delivered_by.as_ref().unwrap_or(&session.origin);
                        let mut status = crate::social::presence(user);
                        if let Some(friend) = app.direct.social.list.friends.iter().find(|f| {
                            f.id == user.id
                                && f.delivered_by.as_ref().unwrap_or(&session.origin) == origin
                        }) {
                            status = crate::social::presence(friend);
                        }
                        let activity = if status != Presence::Offline {
                            activity_label(app, user, origin)
                        } else {
                            None
                        };
                        let section = if status == Presence::Offline {
                            2
                        } else if activity.is_some() && group.is_none() {
                            0
                        } else {
                            1
                        };
                        (section, user, status, activity, origin)
                    })
                    .collect::<Vec<_>>();
                rows.sort_by_cached_key(|(section, user, ..)| {
                    (*section, crate::ui::display_name(user).to_lowercase())
                });
                for (index, title) in [
                    t("native.active"),
                    t("common.states.online"),
                    t("common.states.offline"),
                ]
                .into_iter()
                .enumerate()
                {
                    let count = rows
                        .iter()
                        .filter(|(section, ..)| *section == index)
                        .count();
                    if count == 0 {
                        continue;
                    }
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("{title} — {count}"))
                            .font(crate::ui::semibold(11.0))
                            .color(MUTED),
                    );
                    ui.add_space(5.0);
                    for (_, user, status, activity, origin) in
                        rows.iter().filter(|(section, ..)| *section == index)
                    {
                        let status = *status;
                        let origin = *origin;
                        let user = *user;
                        let (rect, response) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        if response.hovered() || index == 0 {
                            ui.painter().rect_filled(rect, 6, HOVER);
                        }
                        let mut row = ui.new_child(
                            UiBuilder::new()
                                .max_rect(rect.shrink2(vec2(8.0, 0.0)))
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        let avatar = crate::ui::avatar_at(&mut row, app, user, 32.0, Some(origin));
                        let dot = avatar.rect.right_bottom() - vec2(4.0, 4.0);
                        row.painter().circle_filled(dot, 6.0, SURFACE);
                        row.painter().circle_filled(dot, 3.8, status.color());
                        row.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            let detail = activity
                                .as_deref()
                                .or(user.custom_status.as_deref())
                                .filter(|_| status != Presence::Offline);
                            ui.add_space(if detail.is_some() { 5.0 } else { 13.0 });
                            ui.add(
                                egui::Label::new(
                                    RichText::new(crate::ui::display_name(user))
                                        .size(13.5)
                                        .color(if status == Presence::Offline {
                                            SECONDARY
                                        } else {
                                            TEXT
                                        }),
                                )
                                .halign(Align::Min)
                                .truncate(),
                            );
                            if let Some(value) = detail {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(value).size(11.0).color(SECONDARY),
                                    )
                                    .halign(Align::Min)
                                    .truncate(),
                                )
                                .on_hover_text(value);
                            }
                        });
                        Popup::from_toggle_button_response(&response)
                            .align(RectAlign::LEFT_START)
                            .gap(6.0)
                            .width(260.0)
                            .show(|ui| {
                                ui.set_width(250.0);
                                crate::ui::avatar_at(ui, app, user, 50.0, Some(origin));
                                ui.label(
                                    RichText::new(crate::ui::display_name(user))
                                        .font(crate::ui::semibold(17.0)),
                                );
                                ui.weak(format!("@{} · {}", user.username, status.label()));
                                if let Some(bio) = &user.bio {
                                    ui.label(bio);
                                }
                                if let Some(activity) = activity {
                                    ui.label(activity);
                                }
                                if user.id != session.user.id
                                    && crate::ui_style::primary(
                                        ui,
                                        t("social.profile.sendMessage"),
                                        !app.direct.opening,
                                    )
                                    .clicked()
                                {
                                    open = Some((user.clone(), origin.clone()));
                                    ui.close();
                                }
                            });
                    }
                }
                if users.is_empty() && !app.direct.social.loading {
                    ui.weak(t("social.empty.activity"));
                }
            });
        });
    if let Some((user, origin)) = open {
        app.open_direct_person(user, origin);
    }
    if let Some(channel) = manage {
        app.manage_group_dm(channel);
    }
}
