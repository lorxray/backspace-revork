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
use zeroize::Zeroizing;

#[derive(Default)]
pub(crate) struct Form {
    current: Zeroizing<String>,
    new: Zeroizing<String>,
    repeat: Zeroizing<String>,
    visible: bool,
    pending: bool,
    saved: bool,
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Change<'a> {
    current_password: &'a str,
    new_password: &'a str,
}

#[derive(Deserialize)]
pub(crate) struct Changed {
    token: String,
}

impl Form {
    fn valid(&self) -> bool {
        !self.current.is_empty() && self.new.encode_utf16().count() >= 8 && self.new == self.repeat
    }

    pub(crate) fn clear(&mut self) {
        *self = Self {
            pending: self.pending,
            ..Default::default()
        };
    }
}

pub(crate) fn render(ui: &mut Ui, app: &mut App) {
    ui.label(
        RichText::new("ПАРОЛЬ")
            .font(semibold(11.))
            .color(ui_style::MUTED),
    );
    let local = app
        .session
        .as_ref()
        .is_some_and(|s| s.user.home_instance.is_none() || s.user.federation_home_orphaned);
    let form = &mut app.password_change;
    let mut submit = false;
    card(ui, |ui| {
        if !local {
            ui.label("Пароль этого аккаунта можно изменить на домашнем сервере.");
            return;
        }
        if form.pending {
            ui.spinner();
            return;
        }
        let masked = !form.visible;
        for (title, field) in [
            (
                t("settings.account.password.current.label"),
                &mut form.current,
            ),
            (t("settings.account.password.new.label"), &mut form.new),
            (
                t("settings.account.password.confirm.label"),
                &mut form.repeat,
            ),
        ] {
            ui.label(RichText::new(title).size(12.).color(crate::ui::SECONDARY));
            if ui
                .add(
                    egui::TextEdit::singleline(&mut **field)
                        .password(masked)
                        .desired_width(f32::INFINITY),
                )
                .changed()
            {
                form.saved = false;
                form.error = None;
            }
        }
        ui.checkbox(&mut form.visible, "Показать пароли");
        if !form.new.is_empty() && form.new.encode_utf16().count() < 8 {
            ui.weak("Используйте не менее 8 символов.");
        } else if !form.repeat.is_empty() && form.repeat != form.new {
            ui.colored_label(DANGER, "Пароли не совпадают.");
        } else if let Some(error) = &form.error {
            ui.colored_label(DANGER, error);
        } else if form.saved {
            ui.colored_label(ONLINE, t("settings.account.password.changed"));
        }
        submit =
            ui_style::primary(ui, t("settings.account.password.submit"), form.valid()).clicked();
    });
    if submit {
        app.change_password();
    }
}

impl App {
    pub(crate) fn change_password(&mut self) {
        let Some(session) = self
            .session
            .clone()
            .filter(|s| s.user.home_instance.is_none() || s.user.federation_home_orphaned)
        else {
            return;
        };
        if self.password_change.pending || !self.password_change.valid() {
            return;
        }
        let Form { current, new, .. } = std::mem::take(&mut self.password_change);
        self.password_change.pending = true;
        let api = self.api.clone();
        self.launch(async move {
            let result = async {
                let request = api
                    .authorized(
                        &session,
                        Method::POST,
                        ["api", "users", "@me", "change-password"],
                    )?
                    .json(&Change {
                        current_password: &current,
                        new_password: &new,
                    });
                drop((current, new));
                read_json(request).await
            }
            .await;
            Update::PasswordChanged(result)
        });
    }

    pub(crate) fn password_changed(&mut self, result: Result<Changed, ApiError>) {
        self.password_change.pending = false;
        match result {
            Ok(change) if !change.token.is_empty() => {
                let Some(session) = self.session.as_mut() else {
                    return;
                };
                session.token = change.token;
                self.password_change.saved = true;
                self.update_remember_session();
                self.reconnect();
            }
            Ok(_) => {
                self.password_change.error =
                    Some("Сервер не вернул новую сессию. Войдите снова.".into())
            }
            Err(ApiError::Rejected { code, .. }) if code == "current_password_incorrect" => {
                self.password_change.error = Some("Текущий пароль неверен.".into())
            }
            Err(error) => self.password_change.error = Some(error.to_string()),
        }
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_password_rotation() {
    use crate::server_smoke::{required_env, wait_for};
    use std::collections::HashSet;
    let mut app = App::new(&egui::Context::default()).unwrap();
    app.server = required_env("BACKSPACE_NATIVE_TEST_ORIGIN");
    assert!(app.server.starts_with("http://127.0.0.1:"));
    app.registering = true;
    app.username = "password_fixture".into();
    app.password = "Local_Profile_Test_43".into();
    app.login();
    wait_for(
        &mut app,
        &mut HashSet::new(),
        "register separate local user",
        |a, _| a.socket_ready,
    );
    let revision = app.socket_revision;
    app.password_change
        .current
        .push_str("Local_Profile_Test_43");
    app.password_change.new.push_str("Native_Profile_Test_42");
    app.password_change
        .repeat
        .push_str("Native_Profile_Test_42");
    app.change_password();
    assert!(
        app.password_change.new.is_empty()
            && app.password_change.current.is_empty()
            && app.password_change.repeat.is_empty()
    );
    wait_for(&mut app, &mut HashSet::new(), "reauthenticate", |a, _| {
        a.password_change.saved && a.socket_ready && a.socket_revision > revision
    });
    app.runtime
        .block_on(app.api.spaces(app.session.as_ref().unwrap()))
        .unwrap();
}
