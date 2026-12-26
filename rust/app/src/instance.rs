use crate::i18n::t;
use crate::{
    App, Update,
    api::{ApiError, read_json},
    ui::{DANGER, ONLINE, semibold},
    ui_settings::card,
    ui_style,
};
use eframe::egui::{self, RichText, Ui};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Settings {
    instance_name: String,
    registration_open: bool,
    federated_registration_open: bool,
    discovery_enabled: bool,
    max_upload_size_mb: u64,
    federation_relay_enabled: bool,
    federation_relay_ttl_days: u16,
    default_auto_rotate_interval_days: u16,
    auto_accept_peering: bool,
    directory_browse_enabled: bool,
    support_card_enabled: bool,
}

impl Settings {
    fn changes(&self, original: &Self) -> Value {
        let baseline = serde_json::json!(original);
        let mut body = serde_json::json!(self);
        if let Some(fields) = body.as_object_mut() {
            fields.retain(|key, value| baseline[key] != *value);
        }
        body
    }
}

#[derive(Default)]
pub(crate) struct State {
    form: Option<(Settings, Settings)>,
    pending: bool,
    error: Option<String>,
    saved: bool,
}

impl State {
    pub(crate) fn apply(&mut self, result: Result<Settings, ApiError>) {
        self.pending = false;
        match result {
            Ok(settings) => {
                self.saved = self.form.is_some();
                self.form = Some((settings.clone(), settings));
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }
}

fn request(app: &mut App, patch: Option<Value>) {
    let Some(session) = app.session.clone().filter(|s| s.user.is_admin) else {
        return;
    };
    if app.instance.pending {
        return;
    }
    app.instance.pending = true;
    app.instance.error = None;
    let api = app.api.clone();
    app.launch(async move {
        let result = async {
            let method = if patch.is_some() {
                Method::PATCH
            } else {
                Method::GET
            };
            let request = api.authorized(&session, method, ["api", "settings", "instance"])?;
            read_json(if let Some(patch) = patch {
                request.json(&patch)
            } else {
                request
            })
            .await
        }
        .await;
        Update::Instance(result)
    });
}

pub(crate) fn render(ui: &mut Ui, app: &mut App) {
    if !app.session.as_ref().is_some_and(|s| s.user.is_admin) {
        return;
    }
    let state = &mut app.instance;
    if let Some(error) = &state.error {
        ui.colored_label(DANGER, error);
    }
    if state.pending {
        ui.spinner();
        return;
    }
    let Some((original, settings)) = &mut state.form else {
        if state.error.is_none() || ui.button(t("common.actions.retry")).clicked() {
            request(app, None);
        }
        return;
    };
    card(ui, |ui| {
        ui.label(RichText::new(t("admin.general.title")).font(semibold(15.0)));
        ui.label("Название сервера");
        ui.add(
            egui::TextEdit::singleline(&mut settings.instance_name)
                .char_limit(32)
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("Лимит загрузки, МБ");
            ui.add(
                egui::DragValue::new(&mut settings.max_upload_size_mb).range(1..=8589934591_u64),
            );
        });
        ui_style::toggle(
            ui,
            "Поиск пространств на этом сервере",
            &mut settings.discovery_enabled,
        );
        ui_style::toggle(
            ui,
            "Показывать внешний каталог",
            &mut settings.directory_browse_enabled,
        );
        ui_style::toggle(
            ui,
            "Показывать карточку поддержки",
            &mut settings.support_card_enabled,
        );
    });
    card(ui, |ui| {
        ui.label(RichText::new(t("admin.registration.title")).font(semibold(15.0)));
        ui_style::toggle(ui, "Открытая регистрация", &mut settings.registration_open);
        ui_style::toggle(
            ui,
            "Регистрация с других серверов",
            &mut settings.federated_registration_open,
        );
    });
    card(ui, |ui| {
        ui.label(RichText::new(t("admin.mobile.sections.federation")).font(semibold(15.0)));
        ui_style::toggle(
            ui,
            "Ретрансляция сообщений",
            &mut settings.federation_relay_enabled,
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("Хранить сообщения для доставки, дней");
            ui.add(egui::DragValue::new(&mut settings.federation_relay_ttl_days).range(1..=365));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Интервал смены ключей, дней");
            ui.add(
                egui::DragValue::new(&mut settings.default_auto_rotate_interval_days)
                    .range(1..=365),
            );
        });
        ui_style::toggle(
            ui,
            "Автоматически принимать запросы на соединение",
            &mut settings.auto_accept_peering,
        );
    });
    if original != settings {
        state.saved = false;
        let mut patch = None;
        ui.horizontal_wrapped(|ui| {
            if ui_style::primary(
                ui,
                t("admin.invites.editModal.submit"),
                !settings.instance_name.trim().is_empty(),
            )
            .clicked()
            {
                patch = Some(settings.changes(original));
            }
            if ui.button("Отменить").clicked() {
                *settings = original.clone();
            }
        });
        if patch.is_some() {
            request(app, patch);
        }
    } else {
        if state.saved {
            ui.colored_label(ONLINE, t("common.states.settingsSaved"));
        }
        if ui.button(t("common.actions.refresh")).clicked() {
            state.form = None;
            request(app, None);
        }
    }
}

#[cfg(test)]
pub(crate) fn enable_fixture_discovery(app: &mut App) {
    use crate::server_smoke::wait_for;
    use std::collections::HashSet;
    assert!(app.server.starts_with("http://127.0.0.1:"));
    assert!(app.session.as_ref().unwrap().user.is_admin);
    request(app, None);
    wait_for(
        app,
        &mut HashSet::new(),
        "read server settings",
        |app, _| !app.instance.pending,
    );
    assert!(app.instance.error.is_none(), "{:?}", app.instance.error);
    let (original, settings) = app.instance.form.as_mut().unwrap();
    settings.discovery_enabled = true;
    settings.instance_name = "Native smoke".into();
    let changes = settings.changes(original);
    assert!(changes.get("registrationOpen").is_none());
    request(app, Some(changes));
    wait_for(
        app,
        &mut HashSet::new(),
        "save server settings",
        |app, _| !app.instance.pending,
    );
    assert!(app.instance.saved, "{:?}", app.instance.error);
    let updated = &app.instance.form.as_ref().unwrap().0;
    assert!(updated.discovery_enabled);
    assert_eq!(updated.instance_name, "Native smoke");
}
