//! The primary session owns the saved rail. Preserve items for spaces that are
//! temporarily offline, and resolve wire IDs only for presentation.
use crate::i18n::t;
use crate::{
    App, Update,
    api::{ApiError, Space, read_json},
    federation::wire_id,
    ui_navigation::{rail_item, space_icon},
};
use eframe::egui::{self, Color32, Rect, Ui, vec2};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize, Debug)]
#[serde(tag = "t", content = "id")]
enum Item {
    #[serde(rename = "s")]
    Space(String),
    #[serde(rename = "f")]
    Folder(String),
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Folder {
    #[serde(skip_serializing)]
    id: String,
    name: Option<String>,
    color: Option<String>,
    space_ids: Vec<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Layout {
    #[serde(alias = "spaceLayout", alias = "layout")]
    items: Option<Vec<Item>>,
    #[serde(default)]
    folders: Vec<Folder>,
    #[serde(alias = "layoutUpdatedAt")]
    updated_at: Option<i64>,
}

#[derive(Default)]
pub(crate) struct State {
    layout: Layout,
    pending: bool,
    expanded: HashSet<String>,
}

impl State {
    pub(crate) fn receive(&mut self, layout: Layout) {
        if self.layout.updated_at <= layout.updated_at {
            self.expanded
                .retain(|id| layout.folders.iter().any(|f| &f.id == id));
            self.layout = layout;
        }
    }
}

enum Change {
    New(String),
    Move(String, Option<String>),
    Reorder(Item, isize),
    Edit(String, String, Option<String>),
    Ungroup(String),
}

impl Layout {
    fn with_missing(&self, spaces: &[Space]) -> Vec<Item> {
        let mut items = self.items.clone().unwrap_or_default();
        let mut known = HashSet::new();
        for item in &items {
            match item {
                Item::Space(id) => {
                    known.insert(id.as_str());
                }
                Item::Folder(id) => {
                    if let Some(folder) = self.folders.iter().find(|f| &f.id == id) {
                        known.extend(folder.space_ids.iter().map(String::as_str));
                    }
                }
            }
        }
        let extra = spaces
            .iter()
            .filter_map(|s| {
                let id = wire_id(&s.id);
                known.insert(id).then(|| Item::Space(id.into()))
            })
            .collect::<Vec<_>>();
        items.extend(extra);
        items
    }

    fn change(&mut self, spaces: &[Space], change: Change) {
        let mut items = self.with_missing(spaces);
        match change {
            Change::New(id) => {
                let key = "new:folder".to_owned();
                let Some(slot) = items
                    .iter_mut()
                    .find(|item| **item == Item::Space(id.clone()))
                else {
                    return;
                };
                *slot = Item::Folder(key.clone());
                self.folders.push(Folder {
                    id: key,
                    name: None,
                    color: None,
                    space_ids: vec![id],
                });
            }
            Change::Move(id, target) => {
                let mut index = items.len();
                for f in &mut self.folders {
                    if f.space_ids.contains(&id) {
                        if let Some(i) = items
                            .iter()
                            .position(|it| it == &Item::Folder(f.id.clone()))
                        {
                            index = i + 1;
                        }
                        f.space_ids.retain(|s| s != &id);
                    }
                }
                items.retain(|it| !matches!(it,Item::Space(s) if s==&id));
                if let Some(folder) = self
                    .folders
                    .iter_mut()
                    .find(|f| Some(&f.id) == target.as_ref())
                {
                    folder.space_ids.push(id);
                } else {
                    items.insert(index.min(items.len()), Item::Space(id));
                }
                self.folders.retain(|f| {
                    if !f.space_ids.is_empty() {
                        return true;
                    }
                    items.retain(|it| it != &Item::Folder(f.id.clone()));
                    false
                });
            }
            Change::Reorder(item, delta) => {
                let Some(index) = items.iter().position(|it| it == &item) else {
                    return;
                };
                let other = index.saturating_add_signed(delta).min(items.len() - 1);
                items.swap(index, other);
            }
            Change::Edit(id, name, color) => {
                if let Some(f) = self.folders.iter_mut().find(|f| f.id == id) {
                    f.name = (!name.trim().is_empty()).then(|| name.trim().into());
                    f.color = color;
                }
            }
            Change::Ungroup(id) => {
                if let Some(i) = items.iter().position(|it| it == &Item::Folder(id.clone()))
                    && let Some(f) = self.folders.iter().find(|f| f.id == id)
                {
                    items.splice(i..=i, f.space_ids.iter().cloned().map(Item::Space));
                    self.folders.retain(|f| f.id != id);
                }
            }
        }
        self.items = Some(items);
    }
}

impl App {
    fn save_layout(&mut self, change: Change) {
        if self.space_layout.pending || !self.socket_ready {
            return;
        }
        let Some(session) = self.session.clone() else {
            return;
        };
        let mut layout = self.space_layout.layout.clone();
        layout.change(&self.spaces, change);
        self.space_layout.pending = true;
        let api = self.api.clone();
        self.launch(async move{
            let result=async{
                let folders=layout.folders.iter().map(|f|(&f.id,f)).collect::<HashMap<_,_>>();
                let request=api.authorized(&session,Method::PUT,["api","users","@me","space-layout"])?
                    .json(&serde_json::json!({"items":layout.items,"folders":folders,"updatedAt":chrono::Utc::now().timestamp_millis()}));
                read_json(request).await
            }.await;
            Update::SpaceLayout(result)
        });
    }

    pub(crate) fn apply_layout(&mut self, result: Result<Layout, ApiError>) {
        self.space_layout.pending = false;
        match result {
            Ok(layout) => self.space_layout.receive(layout),
            Err(error) => self.report(error),
        }
    }
}

fn order_menu(ui: &mut Ui, item: &Item, change: &mut Option<Change>) {
    ui.separator();
    for (delta, label) in [(-1, "Переместить выше"), (1, "Переместить ниже")]
    {
        if ui.button(label).clicked() {
            *change = Some(Change::Reorder(item.clone(), delta));
            ui.close();
        }
    }
}

fn space_menu(
    ui: &mut Ui,
    id: &str,
    parent: Option<&str>,
    layout: &Layout,
    change: &mut Option<Change>,
) {
    ui.label("Папки");
    if parent.is_some() {
        if ui.button(t("spaces.sidebar.folder.removeFrom")).clicked() {
            *change = Some(Change::Move(id.into(), None));
            ui.close();
        }
    } else if ui.button(t("spaces.sidebar.folder.create")).clicked() {
        *change = Some(Change::New(id.into()));
        ui.close();
    }
    for folder in &layout.folders {
        if parent != Some(&folder.id)
            && ui
                .button(format!(
                    "В папку «{}»",
                    folder.name.as_deref().unwrap_or("Без названия")
                ))
                .clicked()
        {
            *change = Some(Change::Move(id.into(), Some(folder.id.clone())));
            ui.close();
        }
    }
    if parent.is_none() {
        order_menu(ui, &Item::Space(id.into()), change);
    }
}

fn folder_menu(ui: &mut Ui, folder: &Folder, change: &mut Option<Change>) {
    ui.set_min_width(188.);
    let key = ui.make_persistent_id(("folder-editor", &folder.id));
    let (mut name, mut color) = ui
        .data(|d| d.get_temp::<(String, Option<String>)>(key))
        .unwrap_or_else(|| {
            (
                folder.name.clone().unwrap_or_default(),
                folder.color.clone(),
            )
        });
    ui.add(
        egui::TextEdit::singleline(&mut name)
            .hint_text("Название папки")
            .char_limit(64)
            .desired_width(180.),
    );
    ui.horizontal(|ui| {
        ui.label("Цвет");
        let rgb = color
            .as_deref()
            .and_then(crate::ui_roster::hex_color)
            .unwrap_or(crate::ui::ACCENT)
            .to_array();
        let mut value = [rgb[0], rgb[1], rgb[2]];
        if ui.color_edit_button_srgb(&mut value).changed() {
            color = Some(format!("#{:02X}{:02X}{:02X}", value[0], value[1], value[2]));
        }
        if ui.small_button(t("common.actions.reset")).clicked() {
            color = None;
        }
    });
    if ui.button(t("common.actions.save")).clicked() {
        ui.data_mut(|d| d.remove::<(String, Option<String>)>(key));
        *change = Some(Change::Edit(folder.id.clone(), name, color));
        ui.close();
    } else {
        ui.data_mut(|d| d.insert_temp(key, (name, color)));
    }
    order_menu(ui, &Item::Folder(folder.id.clone()), change);
    ui.separator();
    if ui.button("Расформировать папку").clicked() {
        *change = Some(Change::Ungroup(folder.id.clone()));
        ui.close();
    }
}

pub(crate) fn render(ui: &mut Ui, app: &mut App, counts: &[u32]) {
    let mut next = None;
    let mut change = None;
    let mut toggle = None;
    let layout = &app.space_layout.layout;
    let mut remaining = HashMap::<&str, Vec<usize>>::new();
    for (i, s) in app.spaces.iter().enumerate() {
        remaining.entry(wire_id(&s.id)).or_default().push(i);
    }
    let active = |i: usize| {
        app.chat_kind == crate::ChatKind::Channel
            && app.selected_space.as_ref() == Some(&app.spaces[i].id)
    };
    let enabled = app.socket_ready && !app.space_layout.pending;
    let draw = |ui: &mut Ui,
                i: usize,
                parent: Option<&str>,
                next: &mut Option<String>,
                change: &mut Option<Change>| {
        let space = &app.spaces[i];
        let response = ui
            .push_id(&space.id, |ui| {
                rail_item(
                    ui,
                    &space.name,
                    active(i),
                    counts[i],
                    app.notifications.muted(Some(&space.id), "", ui.ctx()),
                    |ui, rect, corner, _| space_icon(ui, app, space, rect, corner),
                )
            })
            .inner;
        if response.clicked() && !active(i) {
            *next = Some(space.id.clone());
        }
        response.context_menu(|ui| {
            if ui.button("Копировать ID").clicked() {
                ui.ctx().copy_text(wire_id(&space.id).into());
                ui.close();
            }
            ui.add_enabled_ui(enabled, |ui| {
                space_menu(ui, wire_id(&space.id), parent, layout, change)
            });
        });
    };
    for item in layout.with_missing(&app.spaces) {
        match item {
            Item::Space(id) => {
                for i in remaining.remove(id.as_str()).unwrap_or_default() {
                    draw(ui, i, None, &mut next, &mut change);
                }
            }
            Item::Folder(id) => {
                let Some(folder) = layout.folders.iter().find(|f| f.id == id) else {
                    continue;
                };
                let ids = folder
                    .space_ids
                    .iter()
                    .flat_map(|key| remaining.remove(key.as_str()).unwrap_or_default())
                    .collect::<Vec<_>>();
                if ids.is_empty() {
                    continue;
                }
                let open = app.space_layout.expanded.contains(&id);
                let unread = if open {
                    0
                } else {
                    ids.iter().fold(0u32, |a, &i| a.saturating_add(counts[i]))
                };
                let color = folder
                    .color
                    .as_deref()
                    .and_then(crate::ui_roster::hex_color)
                    .unwrap_or(Color32::from_rgb(70, 70, 89));
                let label = folder.name.as_deref().unwrap_or("Без названия");
                let response = ui
                    .push_id(("folder", &id), |ui| {
                        rail_item(
                            ui,
                            label,
                            !open && ids.iter().any(|&i| active(i)),
                            unread,
                            ids.iter().all(|&i| {
                                app.notifications
                                    .muted(Some(&app.spaces[i].id), "", ui.ctx())
                            }),
                            |ui, rect, _, _| {
                                ui.painter()
                                    .rect_filled(rect, 13, color.gamma_multiply(0.65));
                                if open {
                                    let shape = rect.shrink(9.);
                                    ui.painter()
                                        .rect_filled(shape.shrink2(vec2(0., 3.)), 3, color);
                                    ui.painter().rect_filled(
                                        Rect::from_min_size(shape.min, vec2(10., 7.)),
                                        2,
                                        color,
                                    );
                                } else {
                                    for (pos, &i) in ids.iter().take(4).enumerate() {
                                        let tile = Rect::from_min_size(
                                            rect.min
                                                + vec2(
                                                    3. + 18. * (pos % 2) as f32,
                                                    3. + 18. * (pos / 2) as f32,
                                                ),
                                            vec2(16., 16.),
                                        );
                                        space_icon(ui, app, &app.spaces[i], tile, 8);
                                    }
                                }
                            },
                        )
                    })
                    .inner;
                response.context_menu(|ui| {
                    ui.add_enabled_ui(enabled, |ui| folder_menu(ui, folder, &mut change));
                });
                if response.clicked() {
                    toggle = Some(id.clone());
                }
                if open {
                    for i in ids {
                        draw(ui, i, Some(&id), &mut next, &mut change);
                    }
                }
            }
        }
    }
    if let Some(id) = toggle
        && !app.space_layout.expanded.remove(&id)
    {
        app.space_layout.expanded.insert(id);
    }
    if let Some(change) = change {
        app.save_layout(change);
    }
    if let Some(id) = next {
        app.select_space(id);
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an isolated Backspace fixture"]
fn isolated_server_native_space_folders() {
    use crate::server_smoke::{fixture_user, required_env, wait_for};
    use std::collections::HashSet;
    let mut app = fixture_user(false);
    let space = required_env("BACKSPACE_NATIVE_TEST_SPACE");
    wait_for(&mut app, &mut HashSet::new(), "space list", |a, _| {
        a.spaces.iter().any(|s| s.id == space)
    });
    app.save_layout(Change::New(space.clone()));
    wait_for(&mut app, &mut HashSet::new(), "save folder", |a, _| {
        !a.space_layout.pending
    });
    let folder = &app.space_layout.layout.folders[0];
    assert_eq!(folder.space_ids, std::slice::from_ref(&space));
    let id = folder.id.clone();
    app.save_layout(Change::Edit(
        id.clone(),
        "Команда".into(),
        Some("#4338ca".into()),
    ));
    wait_for(&mut app, &mut HashSet::new(), "rename folder", |a, _| {
        !a.space_layout.pending
    });
    let mut other = fixture_user(false);
    let saved = &other.space_layout.layout.folders[0];
    assert_eq!(saved.name.as_deref(), Some("Команда"));
    assert_eq!(saved.color.as_deref(), Some("#4338ca"));
    app.save_layout(Change::Ungroup(id));
    wait_for(&mut other, &mut HashSet::new(), "remote update", |a, _| {
        a.space_layout.layout.folders.is_empty()
    });
    assert!(
        other
            .space_layout
            .layout
            .items
            .unwrap()
            .contains(&Item::Space(space))
    );
}

#[cfg(test)]
#[test]
fn moving_spaces_preserves_offline_items_and_unwraps_empty_folders() {
    let mut layout:Layout=serde_json::from_str(r##"{"spaceLayout":[{"t":"s","id":"offline"},{"t":"f","id":"folder"}],"folders":[{"id":"folder","spaceIds":["one"],"color":"#003300","name":"Folder"}],"layoutUpdatedAt":20}"##).unwrap();
    let spaces: Vec<Space> =
        serde_json::from_str(r#"[{"id":"one","name":"One"},{"id":"two","name":"Two"}]"#).unwrap();
    layout.change(&spaces, Change::Move("two".into(), Some("folder".into())));
    assert_eq!(layout.folders[0].space_ids, ["one", "two"]);
    layout.change(&spaces, Change::Move("two".into(), None));
    layout.change(&spaces, Change::Move("one".into(), None));
    assert!(layout.folders.is_empty());
    assert_eq!(
        layout.items.as_ref().unwrap(),
        &vec![
            Item::Space("offline".into()),
            Item::Space("one".into()),
            Item::Space("two".into())
        ]
    );
    let mut state = State::default();
    state.receive(layout);
    state.receive(Layout {
        updated_at: Some(19),
        ..Default::default()
    });
    assert_eq!(state.layout.updated_at, Some(20));
}
