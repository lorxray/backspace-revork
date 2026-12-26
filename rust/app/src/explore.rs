//! Browse the connected servers. External listings come only from the home
//! server's directory proxy. A listing is never an authenticated destination.
use crate::i18n::t;
use crate::{
    App, Update as AppUpdate,
    api::{Api, ApiError, Session, Space, read_json},
    ui::{DANGER, SECONDARY, semibold},
    ui_style,
};
use eframe::egui::{self, RichText, Ui};
use reqwest::Method;
use serde::Deserialize;
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use url::Url;

const PAGE_SIZE: usize = 50;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    #[serde(flatten)]
    space: Space,
    description: Option<String>,
    member_count: usize,
    visibility: String,
    #[serde(default)]
    joined: bool,
    origin: Option<String>,
}

#[derive(Deserialize)]
struct Feed {
    spaces: Vec<Listing>,
    total: Option<usize>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Request {
    pub(crate) space_id: String,
}
#[derive(Deserialize)]
struct Requests {
    requests: Vec<Request>,
}

#[derive(Default)]
pub(crate) struct State {
    query: String,
    search_at: Option<Instant>,
    origins: Vec<Url>,
    generation: u64,
    results: Vec<(Url, Listing)>,
    pub(crate) pending: HashSet<String>,
    errors: Vec<String>,
    loading: usize,
    offset: usize,
    more: bool,
    joining: Option<String>,
    note: Option<(String, String)>,
}

pub(crate) enum Update {
    Results {
        generation: u64,
        origin: Url,
        result: Result<Results, ApiError>,
    },
    Joined {
        origin: Url,
        id: String,
        result: Result<Option<Space>, ApiError>,
    },
}

pub(crate) struct Results {
    feed: Feed,
    pending: Vec<Request>,
    directory: Vec<Listing>,
    directory_error: Option<ApiError>,
}

async fn browse(
    api: &Api,
    session: &Session,
    q: String,
    offset: usize,
    home: bool,
) -> Result<Results, ApiError> {
    let query = [
        ("q", q),
        ("limit", PAGE_SIZE.to_string()),
        ("offset", offset.to_string()),
    ];
    let feed = read_json(
        api.authorized(session, Method::GET, ["api", "spaces", "explore"])?
            .query(&query),
    );
    let pending = read_json::<Requests>(
        api.authorized(
            session,
            Method::GET,
            ["api", "users", "@me", "join-requests"],
        )?
        .query(&[("status", "pending")]),
    );
    let directory = async {
        if home && offset <= 1000 {
            let info: serde_json::Value =
                read_json(api.authorized(session, Method::GET, ["api", "instance", "info"])?)
                    .await?;
            if info["directoryAvailable"] == true {
                let feed: Feed = read_json(
                    api.authorized(session, Method::GET, ["api", "directory"])?
                        .query(&query),
                )
                .await?;
                return Ok(feed.spaces);
            }
        }
        Ok(Vec::new())
    };
    let (feed, pending, directory) = tokio::join!(feed, pending, directory);
    let (directory, directory_error) = match directory {
        Ok(entries) => (entries, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    Ok(Results {
        feed: feed?,
        pending: pending.map(|data| data.requests).unwrap_or_default(),
        directory,
        directory_error,
    })
}

impl State {
    fn insert(&mut self, origin: Url, entry: Listing) {
        if let Some((_, existing)) = self
            .results
            .iter_mut()
            .find(|(source, item)| source == &origin && item.space.id == entry.space.id)
        {
            *existing = entry;
        } else {
            self.results.push((origin, entry));
        }
    }
}

impl App {
    pub(crate) fn show_explore(&mut self) {
        self.show_friends();
        self.home = crate::navigation::Home::Explore;
        self.search_spaces();
    }

    fn search_spaces(&mut self) {
        self.explore.offset = 0;
        self.load_listings();
    }

    fn load_listings(&mut self) {
        let origins = self.connected_origins().cloned().collect::<Vec<_>>();
        let state = &mut self.explore;
        state.search_at = None;
        state.note = None;
        state.generation = state.generation.wrapping_add(1);
        let generation = state.generation;
        state.loading = origins.len();
        state.origins = origins.clone();
        state.errors.clear();
        let offset = state.offset;
        if offset == 0 {
            state.results.clear();
            state.pending.clear();
        }
        state.more = false;
        for (index, origin) in origins.into_iter().enumerate() {
            let Some(session) = self.session_for_origin(&origin).cloned() else {
                continue;
            };
            let api = self.api.clone();
            let query = self.explore.query.trim().to_owned();
            self.launch(async move {
                let result = browse(&api, &session, query, offset, index == 0).await;
                AppUpdate::Explore(Update::Results {
                    generation,
                    origin,
                    result,
                })
            });
        }
    }

    pub(crate) fn join_listing(&mut self, origin: Url, id: String, note: Option<String>) {
        if self.explore.joining.is_some() {
            return;
        }
        let Some(session) = self.session_for_origin(&origin).cloned() else {
            return;
        };
        self.explore.joining = Some(self.space_key(&origin, &id));
        self.explore.errors.clear();
        let api = self.api.clone();
        self.launch(async move {
            let result = async {
                if let Some(message) = note {
                    let request = api.authorized(
                        &session,
                        Method::POST,
                        ["api", "spaces", &id, "request-join"],
                    )?;
                    let _: Request =
                        read_json(request.json(&serde_json::json!({"message":message.trim()})))
                            .await?;
                    Ok(None)
                } else {
                    let request = api.authorized(
                        &session,
                        Method::POST,
                        ["api", "spaces", &id, "public-join"],
                    )?;
                    read_json(request).await.map(Some)
                }
            }
            .await;
            AppUpdate::Explore(Update::Joined { origin, id, result })
        });
    }

    pub(crate) fn apply_explore(&mut self, update: Update) {
        match update {
            Update::Results {
                generation,
                origin,
                result,
            } => {
                if generation != self.explore.generation {
                    return;
                }
                self.explore.loading = self.explore.loading.saturating_sub(1);
                match result {
                    Ok(data) => {
                        self.explore.more |= data.feed.total.is_some_and(|total| {
                            !data.feed.spaces.is_empty()
                                && total > self.explore.offset + data.feed.spaces.len()
                        });
                        self.explore.more |=
                            self.explore.offset < 1000 && data.directory.len() == PAGE_SIZE;
                        for req in data.pending {
                            let key = self.space_key(&origin, &req.space_id);
                            self.explore.pending.insert(key);
                        }
                        for listing in data.feed.spaces {
                            self.explore.insert(origin.clone(), listing);
                        }
                        for listing in data.directory {
                            if let Some(Ok(external)) =
                                listing.origin.as_deref().map(crate::api::normalize_address)
                                && !self.explore.origins.contains(&external)
                            {
                                self.explore.insert(external, listing);
                            }
                        }
                        if let Some(e) = data.directory_error {
                            self.explore.errors.push(format!("Внешний каталог · {e}"));
                        }
                    }
                    Err(e) => self.explore.errors.push(format!("{origin} · {e}")),
                }
            }
            Update::Joined { origin, id, result } => {
                self.explore.joining = None;
                if self.session_for_origin(&origin).is_none() {
                    return;
                }
                let key = self.space_key(&origin, &id);
                match result {
                    Ok(Some(mut space)) => {
                        space.id = key.clone();
                        if !self.spaces.iter().any(|item| item.id == key) {
                            self.spaces.push(space);
                        }
                        if self.home == crate::navigation::Home::Explore {
                            self.select_space(key);
                        }
                    }
                    Ok(None) => {
                        self.explore.pending.insert(key);
                        self.explore.note = None;
                    }
                    Err(e) => self.explore.errors.push(e.to_string()),
                }
            }
        }
    }
}

pub(crate) fn header(ui: &mut Ui, app: &mut App) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 48.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
            ui_style::paint_icon(ui, r.center(), ui_style::Icon::Compass, ui_style::MUTED);
            ui.label(RichText::new(t("spaces.explore.title")).font(semibold(16.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::can_show_members(ui.ctx(), app)
                    && crate::ui_chat::members_button(ui, app.preferences.members)
                {
                    app.preferences.members = !app.preferences.members;
                    app.save_preferences();
                }
            });
        },
    );
}

pub(crate) fn body(ui: &mut Ui, app: &mut App) {
    let now = Instant::now();
    if app.connected_origins().ne(app.explore.origins.iter())
        || app.explore.search_at.is_some_and(|at| at <= now)
    {
        app.search_spaces();
    }
    if let Some(at) = app.explore.search_at {
        ui.ctx()
            .request_repaint_after(at.saturating_duration_since(now));
    }
    let mut join = None;
    let mut open = None;
    let mut connect = None;
    let mut refresh = false;
    let mut more = false;
    let mut request_note = app.explore.note.take();
    egui::ScrollArea::vertical()
        .id_salt("explore-body")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE.inner_margin(20).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 12.0;
                let response = ui.add(
                    egui::TextEdit::singleline(&mut app.explore.query)
                        .desired_width(f32::INFINITY)
                        .margin(10)
                        .char_limit(100)
                        .hint_text(t("spaces.explore.searchPlaceholder")),
                );
                if response.changed() {
                    app.explore.search_at = Some(now + Duration::from_millis(300));
                    ui.ctx().request_repaint_after(Duration::from_millis(300));
                }
                if response.lost_focus() && crate::ui::plain_enter(ui) {
                    refresh = true;
                }
                ui.horizontal_wrapped(|ui| {
                    for origin in &app.explore.origins {
                        ui.label(
                            RichText::new(origin.host_str().unwrap_or_default())
                                .size(12.0)
                                .color(crate::ui::ONLINE),
                        )
                        .on_hover_text(origin.as_str());
                    }
                    if ui.small_button("Подключить сервер").clicked() {
                        app.federation.open = true;
                    }
                    if ui.small_button(t("common.actions.refresh")).clicked() {
                        refresh = true;
                    }
                });
                for error in &app.explore.errors {
                    ui.colored_label(DANGER, error);
                }
                if app.explore.loading > 0 {
                    ui.spinner();
                } else if app.explore.results.is_empty() {
                    ui.weak("Пространства не найдены. Можно присоединиться по приглашению.");
                }
                for external in [false, true] {
                    let mut first = true;
                    for (origin, item) in &app.explore.results {
                        if external == app.explore.origins.contains(origin) {
                            continue;
                        }
                        if first {
                            ui.label(
                                RichText::new(if external {
                                    "Внешний каталог"
                                } else {
                                    t("mobile.nav.spaces")
                                })
                                .font(semibold(18.0)),
                            );
                            first = false;
                        }
                        let id = app.space_key(origin, &item.space.id);
                        let joined = item.joined || app.spaces.iter().any(|space| space.id == id);
                        ui.push_id(&id, |ui| {
                            crate::ui_settings::card(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (r, _) = ui.allocate_exact_size(
                                        egui::vec2(40.0, 40.0),
                                        egui::Sense::hover(),
                                    );
                                    if let Some(image) = item
                                        .space
                                        .icon
                                        .as_ref()
                                        .filter(|_| !external)
                                        .and_then(|i| app.profile_image_at(origin, i))
                                    {
                                        crate::ui::paint_avatar_texture(ui, &image, r, 13);
                                    } else {
                                        crate::ui::gradient_avatar(
                                            ui,
                                            r,
                                            13,
                                            crate::ui::initials(&item.space.name),
                                            crate::ui::space_gradient(
                                                &item.space.id,
                                                item.space.avatar_color.as_deref(),
                                            ),
                                        );
                                    }
                                    ui.vertical(|ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&item.space.name)
                                                    .font(semibold(16.0)),
                                            )
                                            .truncate(),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!(
                                                    "{} · Участники: {}",
                                                    origin.as_str().trim_end_matches('/'),
                                                    item.member_count
                                                ))
                                                .size(12.0)
                                                .color(SECONDARY),
                                            )
                                            .truncate(),
                                        );
                                    });
                                });
                                if let Some(desc) = &item.description {
                                    ui.label(RichText::new(desc).size(14.0).color(SECONDARY));
                                }
                                let enabled = app.explore.joining.is_none();
                                if external {
                                    if ui.button("Подключить сервер…").clicked() {
                                        connect = Some(origin.to_string());
                                    }
                                } else if joined {
                                    if ui.button(t("admin.updates.badge.toastAction")).clicked() {
                                        open = Some(id.clone());
                                    }
                                } else if app.explore.pending.contains(&id) {
                                    ui.weak("Заявка отправлена");
                                } else if item.visibility == "request" {
                                    if let Some((_, note)) =
                                        request_note.as_mut().filter(|(key, _)| *key == id)
                                    {
                                        ui.add(
                                            egui::TextEdit::singleline(note)
                                                .hint_text("Сообщение (необязательно)")
                                                .char_limit(200),
                                        );
                                        if ui_style::primary(ui, "Отправить заявку", enabled)
                                            .clicked()
                                        {
                                            join = Some((
                                                origin.clone(),
                                                item.space.id.clone(),
                                                Some(note.clone()),
                                            ));
                                        }
                                    } else if ui.button(t("chat.invite.askToJoin")).clicked() {
                                        request_note = Some((id.clone(), String::new()));
                                    }
                                } else if item.visibility == "public"
                                    && ui_style::primary(ui, "Вступить", enabled).clicked()
                                {
                                    join = Some((origin.clone(), item.space.id.clone(), None));
                                }
                            })
                        });
                    }
                }
                if app.explore.more
                    && app.explore.loading == 0
                    && app.explore.search_at.is_none()
                    && ui.button(t("spaces.explore.outer.showMore")).clicked()
                {
                    more = true;
                }
            });
        });
    app.explore.note = request_note;
    if let Some(origin) = connect {
        app.remote_form(&origin);
    }
    if let Some(id) = open {
        app.select_space(id);
    }
    if let Some((origin, id, note)) = join {
        app.join_listing(origin, id, note);
    }
    if refresh {
        app.search_spaces();
    } else if more {
        app.explore.offset += PAGE_SIZE;
        app.load_listings();
    }
}

#[cfg(test)]
impl State {
    pub(crate) fn has_result(&self, id: &str) -> bool {
        assert!(self.errors.is_empty(), "{:?}", self.errors);
        self.results
            .iter()
            .any(|(_, item)| item.space.id == id && item.visibility == "request")
    }
}

#[cfg(test)]
#[test]
fn discovery_ignores_stale_pages_and_scopes_equal_ids() {
    let mut app = App::new(&egui::Context::default()).unwrap();
    let first = Url::parse("https://one.invalid").unwrap();
    let other = Url::parse("https://two.invalid").unwrap();
    let listing = || {
        serde_json::from_str::<Listing>(
            r#"{"id":"7","name":"One","visibility":"public","memberCount":4}"#,
        )
        .unwrap()
    };
    app.explore.generation = 3;
    app.explore.loading = 1;
    app.apply_explore(Update::Results {
        generation: 2,
        origin: first.clone(),
        result: Err(ApiError::InvalidAddress),
    });
    assert!(app.explore.errors.is_empty());
    assert_eq!(app.explore.loading, 1);
    app.explore.insert(first.clone(), listing());
    app.explore.insert(first, listing());
    app.explore.insert(other, listing());
    assert_eq!(app.explore.results.len(), 2);
}
