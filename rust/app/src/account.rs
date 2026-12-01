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
    bio: String,
    custom_status: String,
    status: String,
}

impl From<&User> for ProfileValues {
    fn from(user: &User) -> Self {
        Self {
            name: user.display_name.clone().unwrap_or_default(),
            bio: user.bio.clone().unwrap_or_default(),
            custom_status: user.custom_status.clone().unwrap_or_default(),
            status: user.status.clone().unwrap_or_else(|| "online".into()),
        }
    }
}

pub(crate) struct ProfileDraft {
    original: ProfileValues,
    values: ProfileValues,
    saving: bool,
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
        }
    });
    let values = &mut draft.values;
    let mut save = false;
    ui.add_enabled_ui(!draft.saving, |ui| {
        ui.label(RichText::new("Профиль").font(semibold(16.0)));
        ui.label("Отображаемое имя");
        ui.add(
            TextEdit::singleline(&mut values.name)
                .char_limit(32)
                .desired_width(f32::INFINITY),
        );
        ui.label("О себе");
        ui.add(
            TextEdit::multiline(&mut values.bio)
                .char_limit(500)
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.label("Текст статуса");
        ui.add(
            TextEdit::singleline(&mut values.custom_status)
                .char_limit(128)
                .desired_width(f32::INFINITY),
        );
        const STATUSES: [(&str, &str); 4] = [
            ("online", "В сети"),
            ("idle", "Неактивен"),
            ("dnd", "Не беспокоить"),
            ("offline", "Невидимка"),
        ];
        let label = STATUSES
            .iter()
            .find(|(value, _)| *value == values.status)
            .map_or("Статус", |(_, label)| *label);
        egui::ComboBox::from_id_salt("account-status")
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (status, label) in STATUSES {
                    ui.selectable_value(&mut values.status, status.to_owned(), label);
                }
            });
        ui.add_space(4.0);
        if ui_style::primary(ui, "Сохранить профиль", *values != draft.original).clicked()
        {
            save = true;
        }
    });
    if draft.saving {
        ui.label(RichText::new("Сохраняем профиль…").color(SECONDARY));
    }
    if save {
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
