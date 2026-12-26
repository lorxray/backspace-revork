use crate::i18n::t;
use eframe::egui::{self, RichText, TextEdit, Ui};
use reqwest::Method;
use serde_json::{Map, Value, json};
use url::Url;

use crate::{
    App, Update,
    api::{ApiError, User, read_json},
    ui::{SECONDARY, semibold},
    ui_style,
};

pub(crate) fn invite_token(value: &str) -> Option<String> {
    let value = value.trim();
    if let Ok(url) = Url::parse(value) {
        return url
            .query_pairs()
            .find(|(name, _)| name == "invite")
            .map(|(_, token)| token.into_owned());
    }
    (!value.is_empty()).then(|| value.to_owned())
}

#[derive(Clone, PartialEq, Eq)]
struct ProfileValues {
    name: String,
    avatar: String,
    banner: String,
    avatar_color: String,
    accent_color: String,
    bio: String,
    custom_status: String,
    status: String,
}

impl From<&User> for ProfileValues {
    fn from(user: &User) -> Self {
        Self {
            name: user.display_name.clone().unwrap_or_default(),
            avatar: user.avatar.clone().unwrap_or_default(),
            banner: user.banner.clone().unwrap_or_default(),
            avatar_color: user.avatar_color.clone().unwrap_or_default(),
            accent_color: user.accent_color.clone().unwrap_or_default(),
            bio: user.bio.clone().unwrap_or_default(),
            custom_status: user.custom_status.clone().unwrap_or_default(),
            status: user
                .status
                .clone()
                .filter(|s| matches!(s.as_str(), "online" | "idle" | "dnd"))
                .unwrap_or_else(|| "online".into()),
        }
    }
}

pub(crate) struct ProfileDraft {
    original: ProfileValues,
    values: ProfileValues,
    saving: bool,
    uploading: bool,
}

pub(crate) fn avatar_colors(
    ui: &mut Ui,
    selection: &mut String,
    gradient: fn(&str, Option<&str>) -> [egui::Color32; 2],
) {
    ui.horizontal_wrapped(|ui| {
        for (slot, title) in [
            ("mint", "Мята"),
            ("sky", "Небо"),
            ("lavender", "Лаванда"),
            ("coral", "Коралл"),
            ("rose", "Роза"),
            ("teal", "Бирюзовый"),
            ("amber", "Янтарь"),
        ] {
            let (r, response) =
                ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::click());
            let colors = gradient("", Some(slot));
            let texture = crate::ui_assets::gradient(ui.ctx(), colors);
            egui::Image::new(&texture).corner_radius(14).paint_at(ui, r);
            if selection.as_str() == slot || response.hovered() {
                ui.painter().circle_stroke(
                    r.center(),
                    14.5,
                    egui::Stroke::new(1.5_f32, crate::ui::TEXT),
                );
            }
            if response.on_hover_text(title).clicked() {
                *selection = slot.into();
            }
        }
    });
}

pub(crate) fn paint_cover(
    ui: &Ui,
    texture: &egui::TextureHandle,
    cover: egui::Rect,
    radius: egui::CornerRadius,
) {
    let size = texture.size_vec2();
    let ratio = cover.aspect_ratio() / (size.x / size.y);
    let half = egui::vec2(ratio.min(1.0), (1.0 / ratio).min(1.0)) * 0.5;
    let center = egui::pos2(0.5, 0.5);
    egui::Image::new(texture)
        .uv(egui::Rect::from_min_max(center - half, center + half))
        .corner_radius(radius)
        .paint_at(ui, cover);
}

pub(crate) fn profile_editor(ui: &mut Ui, app: &mut App) {
    let Some(session) = app.session.as_ref() else {
        return;
    };
    let draft = app.profile_draft.get_or_insert_with(|| {
        let original = ProfileValues::from(&session.user);
        ProfileDraft {
            values: original.clone(),
            original,
            saving: false,
            uploading: false,
        }
    });
    let mut preview = session.user.clone();
    preview.avatar = (!draft.values.avatar.is_empty()).then(|| draft.values.avatar.clone());
    preview.avatar_color = Some(draft.values.avatar_color.clone());
    preview.display_name = Some(draft.values.name.clone());
    let banner = draft.values.banner.clone();
    let accent = draft.values.accent_color.clone();
    let writable = preview.home_instance.is_none() || preview.federation_home_orphaned;
    let texture = (!banner.is_empty())
        .then(|| app.profile_image_at(&session.origin, &banner))
        .flatten();
    let banner_fill = crate::ui_roster::hex_color(&accent)
        .map(|color| {
            let [r, g, b, _] = color
                .to_array()
                .map(|component| component.saturating_sub(40));
            [color, egui::Color32::from_rgb(r, g, b)]
        })
        .unwrap_or_else(|| {
            crate::ui::avatar_gradient(&preview.id, preview.avatar_color.as_deref())
        });
    let paint_banner = |ui: &Ui, cover: egui::Rect, opacity: f32, radius: egui::CornerRadius| {
        if let Some(texture) = &texture {
            paint_cover(ui, texture, cover, radius);
        } else {
            let colors = banner_fill.map(|c| c.gamma_multiply(opacity));
            let texture =
                crate::ui_assets::diagonal_gradient(ui.ctx(), colors, cover.aspect_ratio());
            egui::Image::new(&texture)
                .corner_radius(radius)
                .paint_at(ui, cover);
        }
    };
    ui.add_space(5.0);
    ui.label(
        RichText::new(t("native.profile"))
            .font(semibold(11.0))
            .color(ui_style::MUTED),
    );
    ui.add_space(-4.0);
    let (r, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 180.0),
        egui::Sense::hover(),
    );
    ui.painter().rect_filled(r, 8, ui_style::CARD);
    paint_banner(
        ui,
        egui::Rect::from_min_size(r.min, egui::vec2(r.width(), 80.0)),
        0.6,
        egui::CornerRadius {
            nw: 8,
            ne: 8,
            sw: 0,
            se: 0,
        },
    );
    let center = r.min + egui::vec2(48.0, 90.0);
    ui.painter().circle_filled(center, 32.0, ui_style::CARD);
    let mut avatar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_center_size(center, egui::vec2(56.0, 56.0))),
    );
    crate::ui::avatar_at(&mut avatar, app, &preview, 56.0, Some(&session.origin));
    let text = ui
        .painter()
        .with_clip_rect(r.shrink(8.0).intersect(ui.clip_rect()));
    text.text(
        r.min + egui::vec2(16.0, 139.0),
        egui::Align2::LEFT_CENTER,
        crate::ui::display_name(&preview),
        semibold(15.0),
        crate::ui::TEXT,
    );
    text.text(
        r.min + egui::vec2(16.0, 158.0),
        egui::Align2::LEFT_CENTER,
        format!("@{}", preview.username),
        egui::FontId::proportional(12.0),
        ui_style::MUTED,
    );
    ui_style::outline(ui, r, 8.into(), ui_style::BORDER);
    let avatar_texture = preview
        .avatar
        .as_ref()
        .and_then(|name| app.profile_image_at(&session.origin, name));
    let Some(draft) = app.profile_draft.as_mut() else {
        return;
    };
    let values = &mut draft.values;
    let mut upload = None;
    let mut reset = false;
    let mut save = false;
    ui.add_space(4.0);
    crate::ui_settings::card(ui, |ui| {
        ui.add_enabled_ui(
            !draft.saving && !draft.uploading && !app.privacy_pending,
            |ui| {
                if !writable {
                    ui.weak("Профиль редактируется на домашнем сервере.");
                }
                ui.add_enabled_ui(writable, |ui| {
                    let label = |ui: &mut Ui, text: &str| {
                        ui.label(RichText::new(text).size(12.0).color(SECONDARY));
                    };
                    label(ui, t("settings.account.profile.avatar.label"));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let (r, avatar) =
                            ui.allocate_exact_size(egui::vec2(64.0, 64.0), egui::Sense::click());
                        if avatar
                            .on_hover_text(t("settings.account.profile.avatar.change"))
                            .clicked()
                        {
                            upload = Some(false);
                        }
                        if let Some(texture) = &avatar_texture {
                            crate::ui::paint_avatar_texture(ui, texture, r, 32);
                        } else {
                            crate::ui::gradient_avatar(
                                ui,
                                r,
                                32,
                                crate::ui::initials(crate::ui::display_name(&preview)),
                                crate::ui::avatar_gradient(
                                    &preview.id,
                                    preview.avatar_color.as_deref(),
                                ),
                            );
                        }
                        if ui
                            .link(
                                RichText::new(t("settings.account.profile.avatar.change"))
                                    .size(12.0)
                                    .color(crate::ui::ACCENT),
                            )
                            .clicked()
                        {
                            upload = Some(false);
                        }
                        if !values.avatar.is_empty()
                            && ui_style::icon_button(
                                ui,
                                ui_style::Icon::Trash,
                                "Удалить аватар",
                                [24.0, 26.0],
                                true,
                            )
                            .clicked()
                        {
                            values.avatar.clear();
                        }
                    });
                    ui.add_space(4.0);
                    label(ui, t("settings.account.profile.banner.label"));
                    let (r, button) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 72.0),
                        egui::Sense::click(),
                    );
                    if button
                        .on_hover_text(t("settings.account.profile.banner.change"))
                        .clicked()
                    {
                        upload = Some(true);
                    }
                    paint_banner(ui, r, 0.5, 8.into());
                    ui_style::outline(ui, r, 8.into(), ui_style::BORDER);
                    ui.add_space(-6.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .link(
                                RichText::new(t("settings.account.profile.banner.change"))
                                    .size(12.0)
                                    .color(crate::ui::ACCENT),
                            )
                            .clicked()
                        {
                            upload = Some(true);
                        }
                        if !values.banner.is_empty()
                            && ui_style::icon_button(
                                ui,
                                ui_style::Icon::Trash,
                                t("spaces.settings.overview.removeBanner"),
                                [24.0, 26.0],
                                true,
                            )
                            .clicked()
                        {
                            values.banner.clear();
                        }
                    });
                    label(ui, t("settings.account.profile.avatarColor.label"));
                    avatar_colors(ui, &mut values.avatar_color, crate::ui::avatar_gradient);
                    label(ui, t("settings.account.profile.bannerColor.label"));
                    let presets = [
                        [
                            "#047857", "#4338ca", "#7c3aed", "#c2410c", "#be185d", "#0e7490",
                            "#b45309",
                        ],
                        [
                            "#10b981", "#6366f1", "#c084fc", "#f97316", "#ec4899", "#06b6d4",
                            "#f59e0b",
                        ],
                        [
                            "#6ee7b7", "#a5b4fc", "#e9d5ff", "#fdba74", "#f9a8d4", "#67e8f9",
                            "#fcd34d",
                        ],
                    ];
                    for colors in presets {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            let width = ui.available_width() / 7.0;
                            for hex in colors {
                                let (r, hit) = ui.allocate_exact_size(
                                    egui::vec2(width, 28.0),
                                    egui::Sense::click(),
                                );
                                let radius = 14.0_f32.min(width * 0.45);
                                let center = r.left_center() + egui::vec2(radius, 0.0);
                                if let Some(color) = crate::ui_roster::hex_color(hex) {
                                    ui.painter().circle_filled(center, radius, color);
                                }
                                if hit.hovered() || values.accent_color.eq_ignore_ascii_case(hex) {
                                    ui.painter().circle_stroke(
                                        center,
                                        radius + 1.0,
                                        egui::Stroke::new(1.5_f32, crate::ui::TEXT),
                                    );
                                }
                                if hit.on_hover_text(hex).clicked() {
                                    values.accent_color = hex.into();
                                }
                            }
                        });
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Свой цвет");
                        let color = crate::ui_roster::hex_color(&values.accent_color)
                            .unwrap_or(crate::ui::ACCENT)
                            .to_array();
                        let mut rgb = [color[0], color[1], color[2]];
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            values.accent_color =
                                format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
                        }
                        if ui.button("Сбросить цвета").clicked() {
                            values.accent_color.clear();
                            values.avatar_color.clear();
                        }
                    });
                    ui.label(t("common.labels.displayName"));
                    ui.add(
                        TextEdit::singleline(&mut values.name)
                            .char_limit(32)
                            .desired_width(f32::INFINITY),
                    );
                    ui.label("О себе");
                    ui.add(
                        TextEdit::multiline(&mut values.bio)
                            .char_limit(190)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                });
                ui.label("Текст статуса");
                ui.add(
                    TextEdit::singleline(&mut values.custom_status)
                        .char_limit(128)
                        .desired_width(f32::INFINITY),
                );
                let statuses: [(&str, &str); 3] = [
                    ("online", t("common.states.online")),
                    ("idle", t("common.states.idle")),
                    ("dnd", t("common.states.doNotDisturb")),
                ];
                let label = statuses
                    .iter()
                    .find(|(value, _)| *value == values.status)
                    .map_or(t("settings.account.details.status.label"), |(_, label)| {
                        *label
                    });
                egui::ComboBox::from_id_salt("account-status")
                    .selected_text(label)
                    .show_ui(ui, |ui| {
                        for (status, label) in statuses {
                            ui.selectable_value(&mut values.status, status.to_owned(), label);
                        }
                    });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    save = ui_style::primary(
                        ui,
                        t("admin.invites.editModal.submit"),
                        *values != draft.original,
                    )
                    .clicked();
                    if *values != draft.original {
                        reset = ui.button("Отменить").clicked();
                    }
                });
            },
        );
    });
    if draft.saving {
        ui.label(RichText::new("Сохраняем профиль…").color(SECONDARY));
    }
    if draft.uploading {
        ui.spinner();
    }
    if let Some(banner) = upload {
        draft.uploading = true;
        app.settings_error = None;
        let api = app.api.clone();
        let session = session.clone();
        app.launch(async move {
            let kind = if banner {
                ImageKind::Banner
            } else {
                ImageKind::Avatar
            };
            let result = upload_image(&api, &session, kind)
                .await
                .map(|name| name.map(|n| (banner, n)));
            Update::ProfileImage(result)
        });
    } else if reset {
        draft.values = draft.original.clone();
        app.settings_error = None;
    } else if save {
        app.save_profile_changes();
    }
}

impl App {
    fn save_profile_changes(&mut self) {
        let (Some(draft), Some(session)) = (&mut self.profile_draft, self.session.clone()) else {
            return;
        };
        let mut changes = Map::new();
        for (key, previous, current) in [
            ("displayName", &draft.original.name, &draft.values.name),
            ("avatar", &draft.original.avatar, &draft.values.avatar),
            ("banner", &draft.original.banner, &draft.values.banner),
            (
                "avatarColor",
                &draft.original.avatar_color,
                &draft.values.avatar_color,
            ),
            (
                "accentColor",
                &draft.original.accent_color,
                &draft.values.accent_color,
            ),
            ("bio", &draft.original.bio, &draft.values.bio),
            (
                "customStatus",
                &draft.original.custom_status,
                &draft.values.custom_status,
            ),
            ("status", &draft.original.status, &draft.values.status),
        ] {
            if previous != current {
                changes.insert(key.to_owned(), json!(current.trim()));
            }
        }
        if draft.saving || changes.is_empty() {
            return;
        }
        draft.saving = true;
        self.settings_error = None;
        let api = self.api.clone();
        self.launch(async move {
            let result = async {
                let request = api.authorized(&session, Method::PATCH, ["api", "users", "@me"])?;
                read_json(request.json(&Value::Object(changes))).await
            }
            .await;
            Update::ProfileSaved(result)
        });
    }

    pub(crate) fn apply_profile_change(&mut self, result: Result<User, ApiError>) {
        match result {
            Ok(user) => {
                self.account_presence = user
                    .status
                    .as_deref()
                    .map(|_| crate::social::presence(&user));
                self.updated_profiles.insert(user.id.clone(), user.clone());
                if let Some(session) = &mut self.session {
                    session.user = user;
                }
                self.profile_draft = None;
                self.settings_error = None;
            }
            Err(error) => {
                if let Some(draft) = &mut self.profile_draft {
                    draft.saving = false;
                }
                self.settings_error = Some(error.to_string());
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImageKind {
    Avatar,
    Banner,
    SpaceIcon,
    SpaceBanner,
}

pub(crate) async fn upload_image(
    api: &crate::api::Api,
    session: &crate::api::Session,
    kind: ImageKind,
) -> Result<Option<String>, String> {
    let prepared = tokio::task::spawn_blocking(move || select_image(kind))
        .await
        .map_err(|_| "Не удалось открыть изображение.".to_owned())??;
    let Some(file) = prepared else {
        return Ok(None);
    };
    upload_prepared(api, session, &file).await.map(Some)
}

pub(crate) async fn upload_prepared(
    api: &crate::api::Api,
    session: &crate::api::Session,
    file: &tempfile::NamedTempFile,
) -> Result<String, String> {
    let (_keep, cancel) = tokio::sync::oneshot::channel();
    api.upload_file(session, file.path(), cancel, |_| {})
        .await?
        .filename
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "Сервер не вернул имя файла.".to_owned())
}

fn select_image(kind: ImageKind) -> Result<Option<tempfile::NamedTempFile>, String> {
    let Some(path) = crate::attachments::select_files(None)?.into_iter().next() else {
        return Ok(None);
    };
    prepare_image(&path, kind).map(Some)
}

pub(crate) fn prepare_image(
    path: &std::path::Path,
    kind: ImageKind,
) -> Result<tempfile::NamedTempFile, String> {
    let invalid = |e: image::ImageError| format!("Не удалось прочитать изображение. {e}");
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(invalid)?;
    let (width, height) = match kind {
        ImageKind::Avatar => (512, 512),
        ImageKind::Banner => (1200, 400),
        ImageKind::SpaceIcon => (256, 256),
        ImageKind::SpaceBanner => (1280, 720),
    };
    let cropped = image.resize_to_fill(width, height, image::imageops::FilterType::Lanczos3);
    // On Windows libvips can keep a staged WebP file locked after probing
    // its dimensions. PNG retains transparency and permits the TUS rename.
    let mut file = tempfile::Builder::new()
        .suffix(".png")
        .tempfile()
        .map_err(|e| e.to_string())?;
    cropped
        .write_to(file.as_file_mut(), image::ImageFormat::Png)
        .map_err(invalid)?;
    Ok(file)
}

impl App {
    pub(crate) fn apply_profile_image(&mut self, result: Result<Option<(bool, String)>, String>) {
        if let Some(draft) = &mut self.profile_draft {
            draft.uploading = false;
            match result {
                Ok(Some((true, name))) => draft.values.banner = name,
                Ok(Some((false, name))) => draft.values.avatar = name,
                Ok(None) => {}
                Err(error) => self.settings_error = Some(error),
            }
        }
    }

    pub(crate) fn apply_privacy(&mut self, result: Result<User, ApiError>) {
        self.privacy_pending = false;
        match result {
            Ok(user) => {
                if let Some(session) = &mut self.session {
                    session.user.discoverable = user.discoverable;
                    session.user.show_activity = user.show_activity;
                }
            }
            Err(e) => self.settings_error = Some(e.to_string()),
        }
    }
}

pub(crate) fn privacy(ui: &mut Ui, app: &mut App) {
    let Some(session) = app.session.as_ref() else {
        return;
    };
    let mut change = None;
    let enabled =
        !app.privacy_pending && !app.profile_draft.as_ref().is_some_and(|draft| draft.saving);
    let controls = [
        (
            "ПОИСК",
            "discoverable",
            t("settings.privacy.discovery.label"),
            t("settings.privacy.discovery.description"),
            session.user.discoverable,
        ),
        (
            "СТАТУС АКТИВНОСТИ",
            "showActivity",
            t("settings.privacy.activity.label"),
            t("settings.privacy.activity.description"),
            session.user.show_activity,
        ),
    ];
    ui.add_enabled_ui(enabled, |ui| {
        ui.spacing_mut().item_spacing.y = 9.0;
        ui.add_space(5.0);
        for (section, key, label, description, current) in controls {
            ui.label(
                RichText::new(section)
                    .font(semibold(11.0))
                    .color(ui_style::MUTED),
            );
            crate::ui_settings::card(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                ui.add_space(5.0);
                let mut value = current.unwrap_or(true);
                if ui_style::toggle_detail(ui, label, Some(description), &mut value) {
                    change = Some(json!({(key):value}));
                }
                ui.add_space(5.0);
            });
            ui.add_space(11.0);
        }
    });
    if app.privacy_pending {
        ui.spinner();
    }
    if let Some(body) = change {
        save_privacy(app, body);
    }
}

fn save_privacy(app: &mut App, body: Value) {
    let Some(session) = app.session.clone() else {
        return;
    };
    if app.privacy_pending {
        return;
    }
    app.privacy_pending = true;
    app.settings_error = None;
    let api = app.api.clone();
    app.launch(async move {
        let result = async {
            read_json(
                api.authorized(&session, Method::PATCH, ["api", "users", "@me"])?
                    .json(&body),
            )
            .await
        }
        .await;
        Update::PrivacySaved(result)
    });
}

#[cfg(test)]
#[test]
fn profile_images_use_png_and_web_aspect_ratios() {
    let path = std::path::Path::new("assets/logo-mark.png");
    for (kind, expected) in [
        (ImageKind::Avatar, (512, 512)),
        (ImageKind::Banner, (1200, 400)),
        (ImageKind::SpaceIcon, (256, 256)),
        (ImageKind::SpaceBanner, (1280, 720)),
    ] {
        let file = prepare_image(path, kind).unwrap();
        assert_eq!(image::image_dimensions(file.path()).unwrap(), expected);
        assert_eq!(file.path().extension().unwrap(), "png");
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_profile_images_and_privacy() {
    use crate::server_smoke::{required_env, wait_for};
    use std::collections::HashSet;
    let mut app = App::new(&egui::Context::default()).unwrap();
    app.server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    assert!(app.server.starts_with("http://127.0.0.1:"));
    app.registering = true;
    app.username = "profile_fixture".into();
    app.password = "Local_Profile_Test_43".into();
    app.login();
    wait_for(
        &mut app,
        &mut HashSet::new(),
        "register separate profile",
        |a, _| a.socket_ready,
    );
    let original = ProfileValues::from(&app.session.as_ref().unwrap().user);
    app.profile_draft = Some(ProfileDraft {
        values: original.clone(),
        original,
        saving: false,
        uploading: false,
    });
    app.profile_draft.as_mut().unwrap().values.bio = "Сохранённый черновик".into();
    save_privacy(&mut app, json!({"showActivity":false,"discoverable":false}));
    wait_for(&mut app, &mut HashSet::new(), "privacy", |app, _| {
        !app.privacy_pending
    });
    let session = app.session.as_ref().unwrap();
    assert_eq!(
        session.user.discoverable,
        Some(false),
        "{:?}",
        app.settings_error
    );
    assert_eq!(session.user.show_activity, Some(false));
    let file = prepare_image(
        std::path::Path::new("assets/logo-mark.png"),
        ImageKind::Avatar,
    )
    .unwrap();
    let (_keep, cancel) = tokio::sync::oneshot::channel();
    let uploaded = app
        .runtime
        .block_on(app.api.upload_file(session, file.path(), cancel, |_| {}))
        .unwrap();
    let avatar = uploaded.filename.unwrap();
    app.apply_profile_image(Ok(Some((false, avatar.clone()))));
    let form = app.profile_draft.as_mut().unwrap();
    form.values.avatar_color = "rose".into();
    form.values.accent_color = "#be185d".into();
    app.save_profile_changes();
    wait_for(&mut app, &mut HashSet::new(), "profile", |app, _| {
        app.profile_draft.is_none() || app.settings_error.is_some()
    });
    assert!(app.settings_error.is_none(), "{:?}", app.settings_error);
    let user = &app.session.as_ref().unwrap().user;
    assert_eq!(user.avatar.as_ref(), Some(&avatar));
    assert_eq!(user.bio.as_deref(), Some("Сохранённый черновик"));
    assert_eq!(user.avatar_color.as_deref(), Some("rose"));
    assert_eq!(user.accent_color.as_deref(), Some("#be185d"));
    assert_eq!(user.show_activity, Some(false));
    save_privacy(&mut app, json!({"showActivity":true,"discoverable":true}));
    wait_for(&mut app, &mut HashSet::new(), "reset privacy", |app, _| {
        !app.privacy_pending
    });
    assert_eq!(app.session.as_ref().unwrap().user.show_activity, Some(true));
}
