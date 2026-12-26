//! Render the actual UI with local, synthetic data and no account or network.
use super::*;
use serde_json::json;
use std::path::PathBuf;
use winit::platform::windows::EventLoopBuilderExtWindows;

struct Preview {
    app: App,
    output: PathBuf,
    page: usize,
    frames: u32,
}

const PAGES: &[&str] = &[
    "login",
    "chat",
    "friends",
    "pending",
    "people",
    "project",
    "appearance",
    "account",
    "voice",
    "direct",
    "search",
    "filters",
    "english",
    "chinese",
    "german",
    "portuguese",
];

pub(crate) fn fixture(ctx: &egui::Context) -> App {
    let mut app = App::new(ctx).unwrap();
    let user = json!({"id":"one","username":"artem","displayName":"Артём","status":"online","avatarColor":"emerald"});
    let friend = json!({"id":"two","username":"lena","displayName":"Лена","status":"online","avatarColor":"violet","customStatus":"На связи"});
    app.session = Some(Session {
        origin: url::Url::parse("https://chat.example.org").unwrap(),
        token: String::new(),
        user: serde_json::from_value(user.clone()).unwrap(),
    });
    app.socket_ready = true;
    app.spaces = serde_json::from_value(
        json!([{"id":"studio","name":"Студия"},{"id":"friends","name":"Друзья"}]),
    )
    .unwrap();
    app.selected_space = Some("studio".to_owned());
    app.channels = serde_json::from_value(json!([
        {"id":"general","type":"text","name":"общий","topic":"Здесь обсуждаем планы","categoryId":"text"},
        {"id":"news","type":"text","name":"новости","categoryId":"text"},
        {"id":"music","type":"text","name":"музыка","categoryId":"text"},
        {"id":"room","type":"voice","name":"Гостиная","categoryId":"voice"}
    ])).unwrap();
    app.space_details = Some(serde_json::from_value(json!({"id":"studio","ownerId":"one",
        "members":[{"userId":"one","user":user},{"userId":"two","user":friend}],
        "categories":[{"id":"text","name":"Текстовые каналы","position":0},{"id":"voice","name":"Голосовые каналы","position":1}]})).unwrap());
    app.unread_counts.insert("news".into(), 2);
    app.selected_channel = Some("general".into());
    app.messages = serde_json::from_value(json!([
        {"id":"1","channelId":"general","content":"Всем привет! Во сколько сегодня встречаемся?", "userId":"two","user":friend,"createdAt":1766872800000_i64},
        {"id":"2","channelId":"general","content":"В 19:00, в **Гостиной**.", "userId":"one","user":user,"createdAt":1766872860000_i64},
        {"id":"3","channelId":"general","content":"Отлично, до вечера!", "userId":"two","user":friend,"createdAt":1766872980000_i64}
    ])).unwrap();
    app.direct.social.list.friends = serde_json::from_value(json!([friend])).unwrap();
    app.direct.channels = serde_json::from_value(
        json!([{"id":"dm","members":[user,friend],"createdAt":1766872860000_i64}]),
    )
    .unwrap();
    let info = json!({
        "name":"Студия","version":"1.12.0","supportCardEnabled":true,
        "sourceCodeUrl":"https://github.com/TheZwiss/backspace"
    });
    app.apply_project_info(Ok(serde_json::from_value(info).unwrap()));
    app
}

fn scene(app: &mut App, name: &str) {
    match name {
        "login" => app.session = None,
        "english" => {
            app.preferences.language = crate::i18n::Language::En;
            app.switch_channel(None, ChatKind::Direct);
        }
        "chinese" => {
            app.preferences.language = crate::i18n::Language::Zh;
            app.settings_page = Some(ui_settings::Page::Appearance);
        }
        "german" => {
            app.preferences.language = crate::i18n::Language::De;
        }
        "portuguese" => {
            app.preferences.language = crate::i18n::Language::Pt;
            app.session = None;
        }
        "chat" => {}
        "filters" => {
            app.open_chat_search();
            app.chat_search.as_mut().unwrap().filters_open = true;
        }
        "direct" => {
            app.chat_kind = ChatKind::Direct;
            app.selected_channel = Some("dm".into());
        }
        "friends" | "pending" | "project" | "search" | "people" => {
            app.switch_channel(None, ChatKind::Direct);
            if name == "people" {
                app.direct.social.tab = social::Tab::Add;
                people::preview(app);
            }
            if name == "pending" {
                app.direct.social.tab = social::Tab::Pending;
                app.direct.channels.clear();
            }
            if name == "search" {
                app.direct.start_search();
            }
            if name == "project" {
                app.home = navigation::Home::Project;
            }
        }
        "voice" => {
            app.voice_channel = Some("room".to_owned());
            app.voice_space = Some("studio".to_owned());
            app.viewing_voice = true;
        }
        "appearance" => app.settings_page = Some(ui_settings::Page::Appearance),
        "account" => app.settings_page = Some(ui_settings::Page::Account),
        _ => unreachable!(),
    }
}

impl eframe::App for Preview {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.page >= PAGES.len() {
            return;
        }
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|ev| {
                if let egui::Event::Screenshot { image, .. } = ev {
                    Some(image.clone())
                } else {
                    None
                }
            })
        });
        if let Some(image) = shot {
            let rgba: Vec<_> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
            image::save_buffer(
                self.output.join(format!("{}.png", PAGES[self.page])),
                &rgba,
                image.width() as u32,
                image.height() as u32,
                image::ColorType::Rgba8,
            )
            .unwrap();
            self.page += 1;
            self.frames = 0;
            if self.page == PAGES.len() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }
        if self.frames == 0 {
            self.app = fixture(ctx);
            scene(&mut self.app, PAGES[self.page]);
        }
        self.frames += 1;
        self.app.preferences.language.activate();
        ui::render(ctx, &mut self.app);
        ui_settings::render(ctx, &mut self.app);
        chat_search::render(ctx, &mut self.app);
        if self.frames == 12 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        assert!(self.frames < 160, "no screenshot received");
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}

#[test]
#[ignore = "runs the native window renderer on an interactive Windows desktop"]
fn render_desktop_screens() {
    let output = PathBuf::from("target/ui-preview");
    std::fs::create_dir_all(&output).unwrap();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 800.0])
            .with_decorations(false)
            .with_active(false),
        event_loop_builder: Some(Box::new(|builder| {
            builder.with_any_thread(true);
        })),
        ..Default::default()
    };
    eframe::run_native(
        "Backspace UI preview",
        options,
        Box::new(move |cc| {
            Ok(Box::new(Preview {
                app: fixture(&cc.egui_ctx),
                output,
                page: 0,
                frames: 0,
            }))
        }),
    )
    .unwrap();
}

fn render_frame(ctx: &egui::Context, app: &mut App, screen: egui::Rect, events: Vec<egui::Event>) {
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        },
        |ctx| {
            ui::render(ctx, app);
            chat_search::render(ctx, app);
        },
    );
    assert!(!output.shapes.is_empty());
}

#[test]
fn drag_sidebar_and_collapse_a_category_with_pointer() {
    use egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
    let ctx = egui::Context::default();
    let mut app = fixture(&ctx);
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1200., 800.));
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let start = pos2(312., 260.);
    let end = pos2(408., 260.);
    let category = pos2(133., 101.);
    for events in [
        vec![],
        vec![],
        vec![Event::PointerMoved(start)],
        vec![button(start, true)],
        vec![Event::PointerMoved(end)],
        vec![button(end, false)],
    ] {
        render_frame(&ctx, &mut app, screen, events);
    }
    assert_eq!(app.preferences.sidebar_width, 408);
    for events in [
        vec![Event::PointerMoved(category)],
        vec![button(category, true)],
        vec![button(category, false)],
    ] {
        render_frame(&ctx, &mut app, screen, events);
    }
    assert_eq!(app.preferences.collapsed_categories.len(), 1);
    assert_eq!(app.selected_channel.as_deref(), Some("general"));
}

#[test]
fn search_dialogs_fit_at_high_zoom_and_small_window_sizes() {
    for (name, id) in [("search", "new-direct-message"), ("filters", "chat-search")] {
        for (w, h) in [
            (256., 168.),
            (390., 360.),
            (640., 420.),
            (940., 630.),
            (1200., 800.),
        ] {
            let ctx = egui::Context::default();
            let mut app = fixture(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h));
            scene(&mut app, name);
            for _ in 0..4 {
                render_frame(&ctx, &mut app, screen, vec![]);
            }
            let modal = ctx.memory(|m| m.area_rect(egui::Id::new(id))).unwrap();
            assert!(
                screen.expand(2.).contains_rect(modal),
                "{name} {modal:?} overflow {screen:?}"
            );
        }
    }
}

#[test]
fn caption_buttons_and_edge_drag_issue_windows_commands() {
    use egui::{
        Event, Modifiers, PointerButton, Pos2, Rect, ViewportCommand, ViewportId, pos2, vec2,
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    for (x, y, expected) in [
        (1085., 16., ViewportCommand::Minimized(true)),
        (1131., 16., ViewportCommand::Maximized(true)),
        (1177., 16., ViewportCommand::Close),
        (
            1.,
            300.,
            ViewportCommand::BeginResize(egui::ResizeDirection::West),
        ),
        (502., 16., ViewportCommand::StartDrag),
    ] {
        let ctx = egui::Context::default();
        let mut app = fixture(&ctx);
        let start = pos2(x, y);
        let end = if x == 502. { pos2(x + 42., y) } else { start };
        let mut commands = Vec::new();
        for events in [
            vec![],
            vec![Event::PointerMoved(start)],
            vec![button(start, true)],
            vec![Event::PointerMoved(end)],
            vec![button(end, false)],
        ] {
            let frame = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 800.))),
                    events,
                    ..Default::default()
                },
                |ctx| ui_chrome::title_bar(ctx, &mut app),
            );
            commands.extend_from_slice(&frame.viewport_output[&ViewportId::ROOT].commands);
        }
        assert!(
            commands.contains(&expected),
            "{expected:?} missing in {commands:?}"
        );
    }
}

#[test]
fn preview_scenes_render_with_all_desktop_languages() {
    for name in PAGES {
        let ctx = egui::Context::default();
        let mut app = fixture(&ctx);
        scene(&mut app, name);
        for language in i18n::Language::ALL {
            app.preferences.language = language;
            language.activate();
            let frame = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960., 600.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    ui::render(ctx, &mut app);
                    ui_settings::render(ctx, &mut app);
                    chat_search::render(ctx, &mut app);
                },
            );
            assert!(!frame.shapes.is_empty(), "{name} in {}", language.label());
            assert!(!i18n::count("spaces.main.voice.inCall", 3).is_empty());
        }
    }
    i18n::Language::Ru.activate();
}
