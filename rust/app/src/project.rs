//! The Backspace page uses the primary instance, irrespective of the selected space.
use crate::{
    App, Update,
    api::{ApiError, InstanceInfo},
    i18n::t,
    navigation::Home,
    ui::{ACCENT, ONLINE, SECONDARY, TEXT, semibold},
    ui_assets,
    ui_style::{self, Icon},
};
use eframe::egui::{self, Align, Color32, Frame, Layout, Rect, RichText, Sense, Ui, vec2};

#[derive(Default)]
pub(crate) struct State {
    pub(crate) info: Option<InstanceInfo>,
    pub(crate) unseen: bool,
    updated: bool,
    failed: bool,
}

impl App {
    pub(crate) fn load_project_info(&self) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let origin = session.origin.clone();
        let api = self.api.clone();
        self.launch(async move { Update::ProjectInfo(api.instance_info(&origin).await) });
    }

    pub(crate) fn apply_project_info(&mut self, result: Result<InstanceInfo, ApiError>) {
        let Ok(info) = result else {
            self.project.failed = true;
            return;
        };
        let Some(session) = &self.session else { return };
        let key = format!("{}\n{}", session.origin, session.user.id);
        let seen = self.preferences.seen_versions.get(&key);
        self.project.unseen = seen.is_some_and(|version| version != &info.version);
        if seen.is_none() {
            self.preferences
                .seen_versions
                .insert(key, info.version.clone());
            self.save_preferences();
        }
        self.project.info = Some(info);
        self.project.failed = false;
        if self.home == Home::Project {
            self.mark_version_seen();
        }
    }

    fn mark_version_seen(&mut self) {
        let (Some(info), Some(session)) = (&self.project.info, &self.session) else {
            return;
        };
        self.project.updated = self.project.unseen;
        if self.project.unseen {
            self.project.unseen = false;
            let key = format!("{}\n{}", session.origin, session.user.id);
            self.preferences
                .seen_versions
                .insert(key, info.version.clone());
            self.save_preferences();
        }
    }

    pub(crate) fn show_project(&mut self) {
        self.show_friends();
        self.home = Home::Project;
        self.mark_version_seen();
    }
}

pub(crate) fn mark(ui: &Ui, center: egui::Pos2, color: Color32) {
    let texture = ui_assets::home_mark(ui.ctx());
    egui::Image::new(&texture)
        .tint(color)
        .paint_at(ui, Rect::from_center_size(center, vec2(16.0, 21.0)));
}

pub(crate) fn header(ui: &mut Ui, app: &mut App) {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 48.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            let (tile, _) = ui.allocate_exact_size(vec2(20.0, 24.0), Sense::hover());
            mark(ui, tile.center(), ui_style::MUTED);
            ui.label(RichText::new("Backspace").font(semibold(16.0)));
            if crate::ui::can_show_members(ui.ctx(), app) {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if crate::ui_chat::members_button(ui, app.preferences.members) {
                        app.preferences.members = !app.preferences.members;
                        app.save_preferences();
                    }
                });
            }
        },
    );
}

const SOURCE: &str = "https://github.com/TheZwiss/backspace";

fn source_url(value: Option<&str>) -> Option<String> {
    let url = url::Url::parse(value?).ok()?;
    (url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

pub(crate) fn source(ui: &mut Ui, info: &InstanceInfo) {
    if let Some(link) = source_url(info.source_code_url.as_deref()) {
        ui.hyperlink_to(
            RichText::new(format!(
                "{} · {}",
                t("common.sourceCode.label"),
                info.version
            ))
            .size(12.0),
            link,
        );
    }
}

pub(crate) fn body(ui: &mut Ui, app: &mut App) {
    egui::ScrollArea::vertical()
        .id_salt("project-hub")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let margin = ((ui.available_width() - 960.0) * 0.5).clamp(16.0, 127.0);
            Frame::NONE
                .inner_margin(egui::Margin::symmetric(margin as i8, 24))
                .show(ui, |ui| content(ui, app));
        });
}

const ISSUES: &str = "https://github.com/lorxray/backspace-revork/issues/new";

fn content(ui: &mut Ui, app: &mut App) {
    ui.set_width(ui.available_width());
    ui.spacing_mut().item_spacing.y = 18.0;
    ui.horizontal(|ui| {
        let (tile, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
        ui.painter().rect_filled(tile, 16, ACCENT);
        let texture = ui_assets::home_mark(ui.ctx());
        egui::Image::new(&texture)
            .paint_at(ui, Rect::from_center_size(tile.center(), vec2(24.0, 32.0)));
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(RichText::new("Backspace").font(semibold(24.0)));
            ui.label(
                RichText::new(t("project.header.tagline"))
                    .size(14.0)
                    .color(SECONDARY),
            );
        });
    });
    cards(ui, app);
    footer(ui, app);
}

fn cards(ui: &mut Ui, app: &App) {
    let version = app.project.info.as_ref().map(|info| info.version.as_str());
    let notes = if let Some(version) = version {
        t(if app.project.updated {
            "project.whatsNew.updated"
        } else {
            "project.whatsNew.current"
        })
        .replace("{{version}}", version)
    } else {
        t("project.whatsNew.noVersion").to_owned()
    };
    let releases = match version {
        Some(v)
            if semver::Version::parse(v)
                .is_ok_and(|parsed| parsed.pre.is_empty() && parsed.build.is_empty()) =>
        {
            format!("{SOURCE}/releases/tag/v{v}")
        }
        _ => format!("{SOURCE}/releases"),
    };
    let mut cards = vec![(
        Icon::Clock,
        ONLINE,
        t("project.whatsNew.title"),
        notes.as_str(),
        t("project.whatsNew.action"),
        releases,
    )];
    if app
        .project
        .info
        .as_ref()
        .is_some_and(|info| info.support_card_enabled)
    {
        cards.push((
            Icon::Smile,
            Color32::from_rgb(253, 186, 116),
            t("project.support.title"),
            t("project.support.body"),
            t("project.support.action"),
            "https://ko-fi.com/backspacechat".into(),
        ));
    }
    cards.extend([
        (
            Icon::Compass,
            Color32::from_rgb(125, 211, 252),
            t("project.insights.title"),
            t("project.insights.body"),
            t("project.insights.action"),
            "https://backspacechat.com/insights/".into(),
        ),
        (
            Icon::Chat,
            Color32::from_rgb(196, 181, 253),
            t("project.report.title"),
            concat!(
                "Backspace Native · Windows x64 · ",
                env!("CARGO_PKG_VERSION")
            ),
            t("project.report.bug"),
            format!("{ISSUES}?template=bug_report.yml"),
        ),
        (
            Icon::Join,
            Color32::from_rgb(253, 164, 175),
            t("project.host.title"),
            t("project.host.body"),
            t("project.host.action"),
            format!("{SOURCE}#installation"),
        ),
    ]);
    let columns = (ui.available_width() / 282.0).floor().clamp(1.0, 3.0) as usize;
    for row in cards.chunks(columns) {
        ui.columns(columns, |cols| {
            for (col, (icon, accent, title, text, action, link)) in cols.iter_mut().zip(row) {
                col.with_layout(Layout::top_down(Align::Min), |col| {
                    crate::ui_settings::card(col, |ui| {
                        let (area, _) = ui.allocate_exact_size(vec2(38.0, 38.0), Sense::hover());
                        ui.painter()
                            .rect_filled(area, 10, accent.gamma_multiply(0.13));
                        ui_style::paint_icon(ui, area.center(), *icon, *accent);
                        ui.label(RichText::new(*title).font(semibold(16.0)).color(TEXT));
                        ui.label(RichText::new(*text).size(13.0).color(SECONDARY));
                        ui.hyperlink_to(RichText::new(*action).size(13.0).color(*accent), link);
                        if matches!(icon, Icon::Chat) {
                            ui.hyperlink_to(
                                RichText::new(t("project.report.feature"))
                                    .size(13.0)
                                    .color(*accent),
                                format!("{ISSUES}?template=feature_request.yml"),
                            );
                        }
                    })
                });
            }
        });
    }
}

fn footer(ui: &mut Ui, app: &mut App) {
    ui_style::rule(ui);
    ui.label(
        RichText::new(t("project.instance.title").to_uppercase())
            .font(semibold(12.0))
            .color(SECONDARY),
    );
    ui.horizontal_wrapped(|ui| {
        if let Some(info) = &app.project.info {
            ui.label(RichText::new(&info.name).font(semibold(14.0)));
        }
        if let Some(session) = &app.session {
            ui.label(
                RichText::new(session.origin.origin().ascii_serialization())
                    .size(14.0)
                    .color(SECONDARY),
            );
        }
        if let Some(info) = &app.project.info {
            source(ui, info);
        }
        if app.project.failed && ui.button(t("common.actions.retry")).clicked() {
            app.project.failed = false;
            app.load_project_info();
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (title, path) in [
            ("project.footer.license", "/blob/main/LICENSE"),
            ("project.footer.security", "/blob/main/SECURITY.md"),
            ("project.footer.contributors", "/graphs/contributors"),
            ("project.footer.source", ""),
        ] {
            ui.hyperlink_to(
                RichText::new(t(title)).size(12.0).color(SECONDARY),
                format!("{SOURCE}{path}"),
            );
        }
    });
}

#[cfg(test)]
#[test]
fn only_offer_https_source_links_without_credentials() {
    assert!(source_url(Some("https://example.org/repository")).is_some());
    for candidate in [
        "file:///C:/test",
        "javascript:alert(1)",
        "https://user@other.example/",
        "//example.org",
    ] {
        assert!(source_url(Some(candidate)).is_none());
    }
}

#[cfg(test)]
#[test]
fn release_badge_is_scoped_to_account_and_clears_on_open() {
    let mut app = crate::ui_preview::fixture(&egui::Context::default());
    let info =
        || serde_json::from_str::<InstanceInfo>(r#"{"name":"local","version":"2.0.0"}"#).unwrap();
    assert!(!app.project.unseen);
    app.apply_project_info(Ok(info()));
    assert!(app.project.unseen);
    app.mark_version_seen();
    assert!(app.project.updated && !app.project.unseen);
    app.apply_project_info(Ok(info()));
    assert!(!app.project.unseen);
    app.session.as_mut().unwrap().user.id = "other".into();
    let mut changed = info();
    changed.version = "3.0.0".into();
    app.apply_project_info(Ok(changed));
    assert!(!app.project.unseen);
    assert_eq!(app.preferences.seen_versions.len(), 2);
}
