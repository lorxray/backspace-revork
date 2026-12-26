use crate::i18n::t;
use eframe::egui::{
    self, Align2, Button, Color32, Context, Event, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Key, Margin, Rect, RichText, Sense, Stroke, TextStyle, Ui, pos2, vec2,
};

use crate::{
    App, ChatKind, api::User, dm_call, ui_assets, ui_chat, ui_login, ui_navigation, ui_roster,
    ui_stream, ui_voice,
};

pub(crate) const BASE: Color32 = rgb(0x0b0b10);
pub(crate) const SIDEBAR: Color32 = rgb(0x1a1a23);
pub(crate) const ELEVATED: Color32 = rgb(0x252530);
pub(crate) const BORDER: Color32 = rgb(0x22222c);
pub(crate) const ACCENT: Color32 = rgb(0x7c6cf6);
pub(crate) const DANGER: Color32 = rgb(0xfca5a5);
pub(crate) const ONLINE: Color32 = rgb(0x86efac);
pub(crate) const SECONDARY: Color32 = rgb(0xa0a0aa);
pub(crate) const TEXT: Color32 = rgb(0xefefef);
pub(crate) const CHAT: Color32 = rgb(0x13131a);
const VOICE: Color32 = rgb(0x101015);
const INPUT: Color32 = rgb(0x111118);
const BORDER_SOFT: Color32 = rgb(0x2a2a36);
const INTER: &str = "Inter";
const INTER_SEMIBOLD: &str = "Inter Semibold";

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub(crate) fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(INTER_SEMIBOLD.into()))
}

pub(crate) fn configure(ctx: &Context) {
    ctx.options_mut(|options| options.zoom_with_keyboard = false);
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        (
            INTER,
            include_bytes!("../assets/Inter-Regular.ttf").as_slice(),
        ),
        (
            INTER_SEMIBOLD,
            include_bytes!("../assets/Inter-Semibold.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.to_owned(), FontData::from_static(bytes).into());
    }
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    if let Some(font) = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .and_then(|directory| std::fs::read(directory.join("Fonts").join("segoeui.ttf")).ok())
    {
        const FALLBACK: &str = "Segoe UI";
        fonts
            .font_data
            .insert(FALLBACK.to_owned(), FontData::from_owned(font).into());
        proportional.insert(0, FALLBACK.to_owned());
    }
    if let Some(directory) = std::env::var_os("WINDIR").map(std::path::PathBuf::from)
        && let Some(data) = ["msyh.ttc", "simsun.ttc"]
            .iter()
            .find_map(|file| std::fs::read(directory.join("Fonts").join(file)).ok())
    {
        fonts
            .font_data
            .insert("CJK".into(), FontData::from_owned(data).into());
        proportional.push("CJK".into());
    }
    let mut bold = proportional.clone();
    bold.insert(0, INTER_SEMIBOLD.to_owned());
    proportional.insert(0, INTER.to_owned());
    fonts
        .families
        .insert(FontFamily::Name(INTER_SEMIBOLD.into()), bold);
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = CHAT;
    visuals.window_fill = ELEVATED;
    visuals.extreme_bg_color = INPUT;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = rgb(0x29483a);
    visuals.selection.stroke = Stroke::new(1.0_f32, ONLINE);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SOFT);
    visuals.widgets.inactive.weak_bg_fill = ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SOFT);
    visuals.widgets.hovered.weak_bg_fill = rgb(0x31313e);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, rgb(0x555568));
    visuals.widgets.active.weak_bg_fill = rgb(0x3a354e);
    ctx.set_visuals(visuals);
    ctx.style_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.visuals.window_corner_radius = 10.into();
        style.visuals.menu_corner_radius = 8.into();
        for widget in [
            &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.hovered,
            &mut style.visuals.widgets.active,
        ] {
            widget.corner_radius = 6.into();
        }
        style.spacing.interact_size.y = 29.0;
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(15.0));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(14.0));
    });
}

pub(crate) fn render(ctx: &Context, app: &mut App) {
    if !app.stream_viewer.fullscreen {
        crate::ui_chrome::title_bar(ctx, app);
    }
    if app.session.is_none() {
        ui_login::render(ctx, app);
        return;
    }
    crate::federation::show(ctx, app);
    if app.stream_viewer.fullscreen {
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            app.set_stream_fullscreen(false);
        } else if app.watched_video.is_some() {
            egui::CentralPanel::default()
                .frame(Frame::NONE.fill(VOICE))
                .show(ctx, |ui| ui_stream::full(ui, app));
            return;
        } else if app.viewing_voice && app.voice_channel.is_some() {
            egui::TopBottomPanel::bottom("fullscreen-call-controls")
                .show_separator_line(false)
                .frame(Frame::NONE.fill(VOICE))
                .show(ctx, |ui| ui_voice::controls(ui, app));
            egui::CentralPanel::default()
                .frame(Frame::NONE.fill(VOICE))
                .show(ctx, |ui| ui_voice::participants(ui, app));
            crate::ui_share::render(ctx, app);
            incoming_call(ctx, app);
            return;
        } else {
            app.set_stream_fullscreen(false);
        }
    }
    let width = ctx.content_rect().width();
    let header_inset = if width < 820.0 || app.preferences.compact {
        12
    } else {
        20
    };
    let drawer = egui::Id::new("compact-navigation");
    if width < 420.0 {
        egui::TopBottomPanel::top("compact-menu")
            .frame(Frame::NONE.fill(BASE))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if crate::ui_style::icon_button(
                        ui,
                        crate::ui_style::Icon::Menu,
                        t("native.menu"),
                        [32.0, 30.0],
                        true,
                    )
                    .clicked()
                    {
                        ui.data_mut(|d| d.insert_temp(drawer, true));
                    }
                    ui.label(RichText::new("Backspace").font(semibold(14.0)));
                });
            });
        if ctx.data(|d| d.get_temp::<bool>(drawer).unwrap_or_default()) {
            let before = (
                app.channel_selection,
                app.space_selection,
                app.settings_page,
                app.home,
                app.space_action.is_some(),
                app.viewing_voice,
            );
            let area = ctx.available_rect();
            let dialog = egui::Modal::new(drawer)
                .frame(Frame::NONE.fill(BASE))
                .show(ctx, |ui| {
                    ui.set_width(area.width().min(312.0));
                    ui.set_height((area.height() - 10.0).max(64.0));
                    ui_navigation::render(ui, app);
                });
            if dialog.should_close()
                || before
                    != (
                        app.channel_selection,
                        app.space_selection,
                        app.settings_page,
                        app.home,
                        app.space_action.is_some(),
                        app.viewing_voice,
                    )
            {
                ctx.data_mut(|d| d.remove::<bool>(drawer));
            }
        }
    } else {
        crate::ui_chrome::sidebar(ctx, app, width);
    }

    let voice_page = app.viewing_voice && app.voice_channel.is_some();
    let friends_page = app.chat_kind == ChatKind::Direct && app.selected_channel.is_none();
    let content_fill = if voice_page { VOICE } else { CHAT };
    let side_voice_chat = app.voice_chat_visible() && ctx.available_rect().width() >= 620.0;
    if side_voice_chat {
        egui::SidePanel::right("backspace-voice-chat")
            .default_width(310.0)
            .width_range(268.0..=340.0)
            .frame(Frame::NONE.fill(CHAT).stroke(Stroke::new(1.0_f32, BORDER)))
            .show(ctx, |ui| voice_chat(ui, app));
    } else if app.preferences.members
        && !app.voice_chat_visible()
        && can_show_members(ctx, app)
        && (app.chat_kind == ChatKind::Direct || app.selected_space.is_some())
    {
        egui::SidePanel::right("backspace-members")
            .exact_width(ui_roster::WIDTH)
            .resizable(false)
            .frame(Frame::NONE.fill(SIDEBAR))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                ui.painter().vline(
                    rect.left() + 0.5,
                    rect.y_range(),
                    Stroke::new(1.0_f32, BORDER),
                );
                if app.chat_kind == ChatKind::Direct {
                    ui_roster::direct(ui, app);
                } else {
                    ui_roster::render(ui, app);
                }
            });
    }

    egui::TopBottomPanel::top("backspace-channel-header")
        .frame(
            Frame::NONE
                .fill(content_fill)
                .inner_margin(Margin::symmetric(header_inset, 0)),
        )
        .show(ctx, |ui| {
            let top = ui.cursor().top();
            let range = ui
                .max_rect()
                .expand2(vec2(f32::from(header_inset), 0.0))
                .x_range();
            if voice_page {
                ui_voice::header(ui, app);
            } else if app.home == crate::navigation::Home::Project {
                crate::project::header(ui, app);
            } else if app.home == crate::navigation::Home::Explore {
                crate::explore::header(ui, app);
            } else if friends_page {
                crate::ui_friends::header(ui, app);
            } else {
                ui_chat::header(ui, app);
            }
            ui.painter()
                .hline(range, top + 47.5, Stroke::new(1.0_f32, BORDER));
        });

    if voice_page {
        egui::TopBottomPanel::bottom("backspace-voice-controls")
            .show_separator_line(false)
            .frame(Frame::NONE.fill(VOICE))
            .show(ctx, |ui| ui_voice::controls(ui, app));
    } else if app.selected_channel.is_some() {
        egui::TopBottomPanel::bottom("backspace-composer")
            .show_separator_line(false)
            .frame(Frame::NONE.fill(CHAT))
            .show(ctx, |ui| ui_chat::composer(ui, app));
    }
    if app.voice_chat_visible() && !side_voice_chat {
        let height = (ctx.available_rect().height() * 0.48).min(282.0);
        egui::TopBottomPanel::bottom("backspace-voice-chat-compact")
            .exact_height(height)
            .frame(Frame::NONE.fill(CHAT).stroke(Stroke::new(1.0_f32, BORDER)))
            .show(ctx, |ui| voice_chat(ui, app));
    }
    let central = egui::CentralPanel::default()
        .frame(Frame::NONE.fill(content_fill))
        .show(ctx, |ui| {
            if voice_page && app.watched_video.is_some() {
                ui_stream::full(ui, app);
            } else if voice_page {
                ui_voice::participants(ui, app);
            } else if app.home == crate::navigation::Home::Project {
                crate::project::body(ui, app);
            } else if app.home == crate::navigation::Home::Explore {
                crate::explore::body(ui, app);
            } else if friends_page {
                crate::ui_friends::body(ui, app);
            } else {
                ui_chat::history(ui, app);
            }
        });
    if !voice_page && app.watched_video.is_some() {
        ui_stream::mini(ctx, app, central.response.rect);
    }

    crate::ui_share::render(ctx, app);
    ui_navigation::direct_search(ctx, app);
    crate::ui_friends::confirm_removal(ctx, app);
    crate::group_dm::render(ctx, app);
    incoming_call(ctx, app);
}

fn voice_chat(ui: &mut Ui, app: &mut App) {
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.label(RichText::new(t("voice.chatPanel.title")).font(semibold(14.0)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button("×")
                .on_hover_text(t("voice.chatPanel.close"))
                .clicked()
            {
                app.voice_chat_open = false;
            }
        });
    });
    egui::TopBottomPanel::bottom("backspace-voice-chat-composer")
        .frame(Frame::NONE.fill(CHAT))
        .show_inside(ui, |ui| ui_chat::composer(ui, app));
    ui_chat::history(ui, app);
}

fn incoming_call(ctx: &Context, app: &mut App) {
    let dm_call::State::Incoming {
        caller_id,
        caller_name,
        dm_channel_id,
    } = &app.dm_call
    else {
        return;
    };
    let caller = app
        .direct
        .channels
        .iter()
        .find(|channel| &channel.id == dm_channel_id)
        .and_then(|channel| channel.members.iter().find(|user| &user.id == caller_id));
    let dialog = egui::Modal::new(egui::Id::new("incoming-direct-call")).show(ctx, |ui| {
        ui.set_max_width(360.0);
        ui.heading(t("voice.incomingCall.notificationTitle"));
        ui.horizontal(|ui| {
            if let Some(caller) = caller {
                user_avatar(ui, app, caller, 40.0);
            }
            ui.label(RichText::new(caller_name).font(semibold(17.0)));
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let decline = ui
                .button(RichText::new(t("common.actions.decline")).color(DANGER))
                .clicked();
            let accept = ui
                .add_enabled(
                    app.socket_ready,
                    Button::new(RichText::new(t("native.answer")).color(Color32::WHITE))
                        .fill(ACCENT),
                )
                .clicked();
            (decline, accept)
        })
        .inner
    });
    if dialog.inner.1 {
        app.accept_dm_call();
    } else if dialog.inner.0 || dialog.should_close() {
        app.decline_dm_call();
    }
}

pub(crate) fn can_show_members(ctx: &Context, app: &App) -> bool {
    let width = ctx.content_rect().width();
    let sidebar = f32::from(app.preferences.sidebar_width);
    width >= 940.0 && width - sidebar - ui_roster::WIDTH >= 340.0
}

#[cfg(test)]
#[test]
fn navigation_keeps_the_video_subscription_and_voice_chat_uses_the_room() {
    let ctx = Context::default();
    let mut app = App::new(&ctx).unwrap();
    app.voice_channel = Some("voice".to_owned());
    app.voice_space = Some("space".to_owned());
    app.viewing_voice = true;
    let (control, request) = tokio::sync::watch::channel(None);
    app.videos_control = Some(control);
    app.watch_video(Some(crate::voice::VideoTarget {
        identity: "sharer".into(),
        source: livekit::prelude::TrackSource::Screenshare,
    }));

    app.toggle_voice_chat();
    assert!(app.voice_chat_visible());
    assert_eq!(app.selected_channel.as_deref(), Some("voice"));
    app.show_text_view();
    assert!(!app.voice_chat_visible());
    assert!(app.watched_video.is_some());
    assert!(request.borrow().is_some());

    app.stream_viewer.playback.mute_stream = true;
    app.sync_video_playback();
    assert!(request.borrow().as_ref().unwrap().playback.mute_stream);
    app.leave_voice();
    assert!(app.watched_video.is_none());
    assert!(!app.voice_chat_open);
}

#[cfg(test)]
#[test]
fn sidebar_reserves_chat_space_at_supported_window_sizes_and_zoom() {
    use egui::{Id, RawInput, containers::panel::PanelState};

    for (width, height, zoom) in [
        (640.0, 420.0, 1.5),
        (960.0, 600.0, 1.25),
        (1200.0, 800.0, 1.0),
    ] {
        let ctx = Context::default();
        let mut app = App::new(&ctx).unwrap();
        app.session = Some(crate::api::Session {
            origin: url::Url::parse("http://127.0.0.1").unwrap(),
            token: String::new(),
            user: serde_json::from_str(r#"{"id":"1","username":"fixture"}"#).unwrap(),
        });
        app.selected_space = Some("space".into());
        app.selected_channel = Some("channel".into());
        app.settings_page = Some(crate::ui_settings::Page::Appearance);
        app.preferences.zoom = (zoom * 100.0) as u16;
        ctx.set_zoom_factor(zoom);
        for _ in 0..2 {
            let output = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, height))),
                    ..Default::default()
                },
                |ctx| {
                    render(ctx, &mut app);
                    crate::ui_settings::render(ctx, &mut app);
                },
            );
            assert!(!output.shapes.is_empty());
        }
        let bounds = ctx.content_rect().width();
        let nav = PanelState::load(&ctx, Id::new("backspace-navigation"))
            .unwrap()
            .size()
            .x;
        assert!(
            nav <= bounds * 0.48,
            "navigation width {nav} in {bounds} at {zoom}"
        );
        assert!(bounds - nav >= 230.0, "the chat remains usable after zoom");
        let composer = PanelState::load(&ctx, Id::new("backspace-composer"))
            .unwrap()
            .size()
            .y;
        assert!(
            composer <= 58.0,
            "empty composer takes {composer} points at {zoom}"
        );
    }
}

#[cfg(test)]
#[test]
fn voice_gif_is_visible_only_after_joining_its_voice_channel() {
    let mut app = App::new(&Context::default()).unwrap();
    app.voice_channel = Some("voice-room".into());
    app.voice_space = Some("space".into());
    assert!(!app.show_channel_gif("voice-room"));
    app.voice_active = true;
    assert!(app.show_channel_gif("voice-room"));
    assert!(!app.show_channel_gif("other-room"));
    app.leave_voice();
    assert!(!app.show_channel_gif("voice-room"));
}

#[cfg(test)]
#[test]
fn voice_settings_and_vibe_dialogs_fit_the_client_at_larger_zoom() {
    use egui::{Id, RawInput};

    for (width, height, zoom) in [
        (640.0, 420.0, 1.5),
        (960.0, 600.0, 1.25),
        (1200.0, 800.0, 1.0),
    ] {
        let ctx = Context::default();
        let mut app = App::new(&ctx).unwrap();
        ctx.set_zoom_factor(zoom);
        app.gif_picker.enabled = true;
        app.gif_picker.category_previews = Some(Vec::new());
        app.preferences.recent_voice_gifs = vec!["https://static.klipy.com/test.gif".into(); 9];

        for (settings, link_tab) in [(true, false), (false, false), (false, true)] {
            app.settings_page = settings.then_some(crate::ui_settings::Page::Voice);
            app.gif_picker.link_tab = link_tab;
            app.gif_picker.link = "https://static.klipy.com/test.gif".into();
            for _ in 0..3 {
                let _ = ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(width / zoom, height / zoom),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        if settings {
                            crate::ui_settings::render(ctx, &mut app);
                        } else {
                            crate::ui_vibe::render(ctx, &mut app);
                        }
                    },
                );
            }
            let id = Id::new(if settings {
                "native-user-settings"
            } else {
                "voice-vibe"
            });
            let panel = ctx
                .memory(|memory| memory.area_rect(id))
                .expect("the modal is laid out");
            let screen = ctx.content_rect().expand(1.0);
            assert!(
                screen.contains_rect(panel),
                "{panel:?} overflows {screen:?} at {zoom}, settings={settings}, link={link_tab}"
            );
            if height >= 800.0 && !settings && !link_tab {
                assert!(
                    panel.height() >= 550.0,
                    "the GIF gallery is too short: {panel:?}"
                );
            }
        }
    }
}

pub(crate) fn display_name(user: &User) -> &str {
    user.display_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&user.username)
}

pub(crate) fn initials(name: &str) -> String {
    let initials: String = name
        .split_whitespace()
        .take(2)
        .filter_map(|word| word.chars().next())
        .flat_map(char::to_uppercase)
        .collect();
    if initials.is_empty() {
        "?".into()
    } else {
        initials
    }
}

pub(crate) fn user_avatar(ui: &mut Ui, app: &App, user: &User, size: f32) -> egui::Response {
    let origin = user.delivered_by.as_ref();
    let user = app.current_profile(user);
    avatar_at(ui, app, user, size, origin)
}

pub(crate) fn avatar_at(
    ui: &mut Ui,
    app: &App,
    user: &User,
    size: f32,
    origin: Option<&url::Url>,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    if ui.is_rect_visible(rect) {
        let corner = (size / 2.0) as u8;
        if let Some(texture) = user.avatar.as_deref().and_then(|url| match origin {
            Some(origin) => app.profile_image_at(origin, url),
            None => app.profile_image(url),
        }) {
            paint_avatar_texture(ui, &texture, rect, corner);
        } else {
            let colors = avatar_gradient(&user.id, user.avatar_color.as_deref());
            gradient_avatar(ui, rect, corner, initials(display_name(user)), colors);
        }
    }
    response
}

pub(crate) fn avatar_gradient(id: &str, color: Option<&str>) -> [Color32; 2] {
    const PALETTE: [[u32; 2]; 7] = [
        [0x059669, 0x10b981],
        [0x3b82f6, 0x6366f1],
        [0xa78bfa, 0xc084fc],
        [0xf97316, 0xef4444],
        [0xf43f5e, 0xec4899],
        [0x14b8a6, 0x06b6d4],
        [0xf59e0b, 0xeab308],
    ];
    PALETTE[color_index(id, color)].map(rgb)
}

pub(crate) fn space_gradient(id: &str, color: Option<&str>) -> [Color32; 2] {
    const SPACE_COLORS: [[u32; 2]; 7] = [
        [0xef4444, 0xf97316],
        [0xec4899, 0xf472b6],
        [0x14b8a6, 0x06b6d4],
        [0xf59e0b, 0xeab308],
        [0x3b82f6, 0x6366f1],
        [0xa78bfa, 0xc084fc],
        [0x059669, 0x10b981],
    ];
    const USER_TO_SPACE: [usize; 7] = [6, 4, 5, 0, 1, 2, 3];
    SPACE_COLORS[color_slot(color).map_or_else(|| color_hash(id), |index| USER_TO_SPACE[index])]
        .map(rgb)
}

fn color_slot(color: Option<&str>) -> Option<usize> {
    ["mint", "sky", "lavender", "coral", "rose", "teal", "amber"]
        .iter()
        .position(|name| color == Some(name))
}

fn color_index(id: &str, color: Option<&str>) -> usize {
    color_slot(color).unwrap_or_else(|| color_hash(id))
}

fn color_hash(id: &str) -> usize {
    id.encode_utf16().fold(5381_u32, |hash, char| {
        hash.wrapping_mul(33).wrapping_add(u32::from(char))
    }) as usize
        % 7
}

pub(crate) fn gradient_avatar(
    ui: &Ui,
    rect: Rect,
    corner: u8,
    label: String,
    colors: [Color32; 2],
) {
    let texture = ui_assets::gradient(ui.ctx(), colors);
    paint_avatar_texture(ui, &texture, rect, corner);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        semibold(rect.height() * 0.4),
        Color32::WHITE,
    );
}

pub(crate) fn paint_avatar_texture(ui: &Ui, texture: &egui::TextureHandle, rect: Rect, corner: u8) {
    let size = texture.size_vec2();
    let crop = size.x.min(size.y);
    let half = vec2(crop / size.x, crop / size.y) * 0.5;
    let uv = Rect::from_min_max(pos2(0.5, 0.5) - half, pos2(0.5, 0.5) + half);
    egui::Image::new(texture)
        .uv(uv)
        .corner_radius(corner)
        .paint_at(ui, rect);
}

pub(crate) fn plain_enter(ui: &Ui) -> bool {
    ui.input(|input| {
        !input
            .events
            .iter()
            .any(|event| matches!(event, Event::Ime(_)))
            && input.events.iter().any(|event| {
                matches!(
                    event,
                    Event::Key { key: Key::Enter, pressed: true, repeat: false, modifiers, .. }
                        if modifiers.is_none()
                )
            })
    })
}

#[cfg(test)]
#[test]
fn settings_and_navigation_stay_inside_narrow_windows() {
    use crate::ui_settings::Page;
    for (width, height) in [
        (256., 168.),
        (390., 360.),
        (640., 420.),
        (940., 630.),
        (1200., 800.),
    ] {
        let ctx = Context::default();
        let mut app = App::new(&ctx).unwrap();
        app.session = Some(crate::api::Session {
            origin: url::Url::parse("http://127.0.0.1").unwrap(),
            token: String::new(),
            user: serde_json::from_str(r#"{"id":"1","username":"fixture"}"#).unwrap(),
        });
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, height));
        for page in [
            Page::Account,
            Page::Privacy,
            Page::Appearance,
            Page::Keybinds,
        ] {
            app.settings_page = Some(page);
            for _ in 0..3 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| {
                        render(ctx, &mut app);
                        crate::ui_settings::render(ctx, &mut app);
                    },
                );
            }
            let modal = ctx
                .memory(|m| m.area_rect(egui::Id::new("native-user-settings")))
                .unwrap();
            assert!(
                screen.expand(2.).contains_rect(modal),
                "settings {modal:?} overflow {screen:?}"
            );
        }
    }
}
