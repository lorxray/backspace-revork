//! Friend discovery and search on the user's connected instances.
use crate::{
    App, Update,
    api::{ApiError, User, read_json},
    federation::person_identity,
    i18n::{count, t},
    social::Change,
    ui::{ONLINE, SECONDARY, display_name, plain_enter, semibold, user_avatar},
    ui_settings::card,
    ui_style,
};
use eframe::egui::{self, RichText, Ui};
use serde::Deserialize;
use std::time::{Duration, Instant};
use url::Url;

#[derive(Default)]
pub(crate) struct State {
    generation: u64,
    origins: Vec<Url>,
    loading: bool,
    failed: bool,
    users: Vec<User>,
    deadline: Option<Instant>,
    offset: usize,
    more: bool,
}

#[derive(Deserialize)]
struct Page {
    users: Vec<User>,
    total: usize,
}

pub(crate) struct Results {
    generation: u64,
    sources: Vec<(Url, Result<Page, ApiError>)>,
}

impl State {
    pub(crate) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.origins.clear();
        self.users.clear();
        self.offset = 0;
        self.more = false;
        self.loading = false;
        self.failed = false;
        self.deadline = None;
    }

    pub(crate) fn apply(&mut self, results: Results) {
        if results.generation != self.generation {
            return;
        }
        self.loading = false;
        self.failed = results.sources.iter().all(|(_, page)| page.is_err());
        self.more = false;
        for (origin, page) in results.sources {
            let Ok(page) = page else { continue };
            self.more |= self.offset + page.users.len() < page.total && !page.users.is_empty();
            for mut user in page.users {
                let identity = person_identity(&user, &origin);
                if self.users.iter().any(|u| {
                    u.delivered_by
                        .as_ref()
                        .is_some_and(|host| person_identity(u, host) == identity)
                }) {
                    continue;
                }
                user.delivered_by = Some(origin.clone());
                self.users.push(user);
            }
        }
    }
}

impl App {
    pub(crate) fn discover_people(&mut self, more: bool) {
        let sessions = self
            .connected_origins()
            .filter_map(|origin| self.session_for_origin(origin).cloned())
            .collect::<Vec<_>>();
        let query = self.direct.social.username.trim().to_owned();
        let state = &mut self.direct.social.people;
        if more {
            state.offset += 24;
        } else {
            state.invalidate();
        }
        state.origins = sessions
            .iter()
            .map(|session| session.origin.clone())
            .collect();
        state.loading = true;
        let generation = state.generation;
        let offset = state.offset;
        let api = self.api.clone();
        self.launch(async move {
            let sources = futures_util::future::join_all(sessions.into_iter().map(|session| {
                let query = &query;
                let api = &api;
                async move {
                    let result = async {
                        let mut result = if query.is_empty() {
                            let request = api.authorized(
                                &session,
                                reqwest::Method::GET,
                                ["api", "social", "discover"],
                            )?;
                            read_json::<Page>(request.query(&[("limit", 24), ("offset", offset)]))
                                .await?
                        } else {
                            let users = api.search_direct_users(&session, query).await?;
                            Page {
                                total: users.len(),
                                users,
                            }
                        };
                        result.users.retain(|user| user.id != session.user.id);
                        Ok(result)
                    }
                    .await;
                    (session.origin, result)
                }
            }))
            .await;
            Update::People(Results {
                generation,
                sources,
            })
        });
    }
}

fn request_for(user: &User, origin: &Url, home: &Url) -> Change {
    if (home == origin && user.home_instance.is_none())
        || (user.home_instance.is_some() && user.home_user_id.is_none())
    {
        return Change::Send(user.username.clone());
    }
    let (host, id) = person_identity(user, origin);
    let username = format!(
        "{}@{}",
        user.username.split('@').next().unwrap_or_default(),
        host
    );
    Change::SendIdentity { username, host, id }
}

pub(crate) fn render(ui: &mut Ui, app: &mut App) -> Option<Change> {
    let mut action = None;
    ui.label(RichText::new(t("social.add.title")).font(semibold(19.0)));
    ui.label(
        RichText::new(
            t("social.add.hint")
                .replace("<handle>", "")
                .replace("</handle>", ""),
        )
        .size(14.0)
        .color(SECONDARY),
    );
    let now = Instant::now();
    let host = app
        .social_session()
        .and_then(|session| session.origin.host_str())
        .unwrap_or_default()
        .to_owned();
    let social = &mut app.direct.social;
    let id = ui.make_persistent_id("friend-handle");
    let enter = ui.memory(|m| m.has_focus(id)) && plain_enter(ui);
    let field = ui.add_enabled(
        !social.busy,
        egui::TextEdit::singleline(&mut social.username)
            .id(id)
            .hint_text(t("social.add.placeholder"))
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(10, 9)),
    );
    if field.changed() {
        social.people.invalidate();
        social.notice = None;
        social.people.deadline = Some(now + Duration::from_millis(300));
    }
    let handle = social.username.trim();
    if !handle.is_empty() && !handle.starts_with('@') && !handle.ends_with('@') {
        let address = if handle.contains('@') {
            handle.to_owned()
        } else {
            format!("{handle}@{host}")
        };
        let label = t("social.add.direct")
            .replace("<handle>", "")
            .replace("</handle>", "")
            .replace("{{handle}}", &address);
        if (ui_style::primary(ui, &label, !social.busy).clicked() || enter) && !social.busy {
            action = Some(Change::Send(handle.to_owned()));
        }
    }
    if social.notice.is_some() {
        ui.colored_label(ONLINE, t("social.request.sent"));
    }
    if let Some(deadline) = social.people.deadline
        && deadline > now
    {
        ui.ctx().request_repaint_after(deadline - now);
        return action;
    }
    if app
        .connected_origins()
        .ne(app.direct.social.people.origins.iter())
    {
        app.discover_people(false);
    }
    let session = app.social_session()?;
    let social = &app.direct.social;
    let state = &social.people;
    let mut refresh = false;
    let mut more = false;
    let mut open = None;
    if state.failed {
        refresh = ui.button(t("common.actions.retry")).clicked();
    } else if state.users.is_empty() && !state.loading {
        ui.label(
            RichText::new(t(if social.username.trim().is_empty() {
                "social.add.noDiscoverable"
            } else {
                "social.add.noSearchResults"
            }))
            .color(SECONDARY),
        );
    }
    for user in &state.users {
        let Some(origin) = &user.delivered_by else {
            continue;
        };
        let identity = person_identity(user, origin);
        if identity == person_identity(&session.user, &session.origin) {
            continue;
        }
        let matches = |u: &User| person_identity(u, &session.origin) == identity;
        let friend = social.list.friends.iter().find(|f| matches(f));
        let request = social
            .list
            .requests
            .iter()
            .find(|r| r.user.as_ref().is_some_and(matches));
        ui.push_id(&identity, |ui| {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    user_avatar(ui, app, user, 38.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(ui.available_width().min(250.0));
                        ui.add(
                            egui::Label::new(
                                RichText::new(display_name(user)).font(semibold(15.0)),
                            )
                            .truncate(),
                        );
                        let label = if user.username.contains('@') {
                            format!("@{}", user.username)
                        } else {
                            format!("@{}@{}", user.username, identity.0)
                        };
                        ui.add(
                            egui::Label::new(RichText::new(label).size(12.0).color(SECONDARY))
                                .truncate(),
                        );
                        let mutual: Vec<_> = [
                            ("social.mutuals.friends", user.mutual_friend_count),
                            ("social.mutuals.spaces", user.mutual_space_count),
                        ]
                        .into_iter()
                        .filter(|(_, n)| *n > 0)
                        .map(|(key, n)| count(key, n))
                        .collect();
                        if !mutual.is_empty() {
                            ui.label(RichText::new(mutual.join(" · ")).size(12.).color(SECONDARY));
                        }
                    });
                    if let Some(friend) = friend {
                        if ui.button(t("social.friend.message")).clicked() {
                            open = Some(friend.id.clone());
                        }
                    } else if let Some(request) = request {
                        if request.from_id == session.user.id {
                            if ui
                                .add_enabled(
                                    !social.busy,
                                    egui::Button::new(t("social.request.cancel")),
                                )
                                .clicked()
                            {
                                action = Some(Change::Cancel(request.id.clone()));
                            }
                        } else if ui_style::primary(ui, t("common.actions.accept"), !social.busy)
                            .clicked()
                        {
                            action = Some(Change::Respond {
                                id: request.id.clone(),
                                accept: true,
                            });
                        }
                    } else if ui_style::primary(ui, t("social.add.sendRequest"), !social.busy)
                        .clicked()
                    {
                        action = Some(request_for(user, origin, &session.origin));
                    }
                });
            });
        });
    }
    if state.loading {
        ui.spinner();
    } else if state.more && social.username.trim().is_empty() {
        more = ui.button(t("spaces.explore.outer.showMore")).clicked();
    }
    if more || refresh {
        app.discover_people(more);
    }
    if let Some(user) = open {
        app.open_direct_chat(user);
    }
    action
}

#[cfg(test)]
pub(crate) fn check_discovery(app: &mut App, target: &crate::api::Session) {
    for query in ["", target.user.username.as_str()] {
        app.direct.social.username = query.to_owned();
        app.discover_people(false);
        crate::server_smoke::wait_for(
            app,
            &mut Default::default(),
            "find connected users",
            |app, _| !app.direct.social.people.loading,
        );
        let state = &app.direct.social.people;
        assert!(!state.failed);
        assert!(
            state
                .users
                .iter()
                .any(|u| u.id == target.user.id && u.delivered_by.as_ref() == Some(&target.origin))
        );
        assert!(state.users.iter().all(|u| {
            u.delivered_by
                .as_ref()
                .and_then(|origin| app.session_for_origin(origin))
                .is_some_and(|s| s.user.id != u.id)
        }));
    }
    app.direct.social.username.clear();
    app.direct.social.people.invalidate();
}

#[cfg(test)]
#[test]
fn discovery_ignores_outdated_requests_and_matches_replicated_users() {
    let home = Url::parse("https://home.example").unwrap();
    let origin = Url::parse("https://remote.example").unwrap();
    let user: User = serde_json::from_str(r#"{"id":"one","username":"neighbor"}"#).unwrap();
    let replica:User=serde_json::from_str(r#"{"id":"copy","username":"neighbor@remote.example","homeInstance":"remote.example","homeUserId":"one"}"#).unwrap();
    let reply = |generation| Results {
        generation,
        sources: vec![
            (
                origin.clone(),
                Ok(Page {
                    users: vec![user.clone()],
                    total: 2,
                }),
            ),
            (
                home.clone(),
                Ok(Page {
                    users: vec![replica.clone()],
                    total: 1,
                }),
            ),
        ],
    };
    let mut state = State::default();
    let stale = reply(state.generation);
    state.invalidate();
    state.apply(stale);
    assert!(state.users.is_empty());
    state.apply(reply(state.generation));
    assert_eq!(state.users.len(), 1);
    assert!(state.more);
    assert!(
        matches!(request_for(&user,&origin,&home), Change::SendIdentity {host,id,username} if host=="remote.example" && id=="one" && username=="neighbor@remote.example")
    );
    assert!(matches!(request_for(&user,&home,&home),Change::Send(name) if name=="neighbor"));
}

#[cfg(test)]
pub(crate) fn preview(app: &mut App) {
    let origin = app.session.as_ref().unwrap().origin.clone();
    let users = serde_json::from_str(r#"[
        {"id":"two","username":"lena","displayName":"Лена","mutualSpaceCount":1},
        {"id":"three","username":"alex","displayName":"Саша","mutualFriendCount":2,"mutualSpaceCount":1}
    ]"#).unwrap();
    let state = &mut app.direct.social.people;
    state.origins.push(origin.clone());
    state.apply(Results {
        generation: state.generation,
        sources: vec![(origin, Ok(Page { users, total: 2 }))],
    });
}
