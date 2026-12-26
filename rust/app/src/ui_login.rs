use crate::i18n::t;
use std::f32::consts::PI;

use eframe::egui::{
    self, Align, Button, Color32, Context, Event, FontId, Frame, Id, Key, Layout, Margin, Mesh,
    Rect, RichText, ScrollArea, Stroke, TextEdit, Ui, epaint::Shadow, pos2, vec2,
};

use crate::{App, ui::semibold};

const BASE: Color32 = Color32::from_rgb(11, 11, 16);
const SURFACE: Color32 = Color32::from_rgb(37, 37, 48);
const INPUT: Color32 = Color32::from_rgb(17, 17, 24);
const INK: Color32 = Color32::from_rgb(239, 239, 239);
const SECONDARY: Color32 = Color32::from_rgb(160, 160, 170);
const TERTIARY: Color32 = Color32::from_rgb(92, 92, 104);
const ACCENT: Color32 = Color32::from_rgb(124, 108, 246);
const DANGER: Color32 = Color32::from_rgb(252, 165, 165);
const CARD_WIDTH: f32 = 480.0;
const CARD_PADDING: i8 = 32;
const FIELD_HEIGHT: f32 = 40.0;

pub(crate) fn render(ctx: &Context, app: &mut App) {
    let frame_id = Id::new("login-last-frame");
    let frame_number = ctx.cumulative_frame_nr();
    let first_frame = ctx.data_mut(|data| {
        let first_frame = data
            .get_temp::<u64>(frame_id)
            .is_none_or(|previous| frame_number.saturating_sub(previous) > 1);
        data.insert_temp(frame_id, frame_number);
        first_frame
    });

    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(BASE))
        .show(ctx, |ui| {
            top_glow(ui, ui.max_rect());
            let available_height = ui.available_height();
            let height_id = Id::new("login-card-height");
            let card_height = ctx
                .data(|data| data.get_temp::<f32>(height_id))
                .unwrap_or(370.0);
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(((available_height - card_height) * 0.5).max(16.0));
                    ui.vertical_centered(|ui| {
                        let width = (ui.available_width() - 32.0).clamp(112.0, CARD_WIDTH);
                        ui.allocate_ui_with_layout(
                            vec2(width, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(width);
                                let card = Frame::NONE
                                    .fill(SURFACE)
                                    .corner_radius(6)
                                    .inner_margin(Margin::same(CARD_PADDING))
                                    .shadow(Shadow {
                                        offset: [0, 8],
                                        blur: 16,
                                        spread: 0,
                                        color: Color32::from_black_alpha(61),
                                    })
                                    .show(ui, |ui| login_card(ui, app, first_frame));
                                let measured = card.response.rect.height();
                                if (measured - card_height).abs() > 0.5 {
                                    ctx.data_mut(|data| data.insert_temp(height_id, measured));
                                    ctx.request_repaint();
                                }
                            },
                        );
                    });
                    ui.add_space(16.0);
                });
        });
}

fn top_glow(ui: &Ui, rect: Rect) {
    let mut mesh = Mesh::default();
    let center = pos2(rect.center().x, rect.top());
    let radius = vec2(rect.width() * 0.55, rect.height() * 0.64);
    mesh.colored_vertex(
        center,
        Color32::from_rgba_unmultiplied(ACCENT.r(), ACCENT.g(), ACCENT.b(), 15),
    );
    const STEPS: u32 = 32;
    for index in 0..=STEPS {
        let angle = PI * index as f32 / STEPS as f32;
        mesh.colored_vertex(
            center + vec2(radius.x * angle.cos(), radius.y * angle.sin()),
            Color32::TRANSPARENT,
        );
        if index > 0 {
            mesh.add_triangle(0, index, index + 1);
        }
    }
    ui.painter().add(mesh);
}

fn login_card(ui: &mut Ui, app: &mut App, first_frame: bool) {
    ui.vertical_centered(|ui| {
        ui.label(
            RichText::new(if app.registering {
                t("auth.register.title")
            } else {
                t("auth.login.title")
            })
            .font(semibold(24.0))
            .color(INK),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(if app.registering {
                t("native.registerHint")
            } else {
                t("auth.login.subtitle")
            })
            .size(16.0)
            .color(TERTIARY),
        );
    });
    ui.add_space(24.0);
    if let Some(error) = &app.status {
        Frame::NONE
            .fill(Color32::from_rgba_unmultiplied(253, 164, 175, 26))
            .stroke(Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(253, 164, 175, 77),
            ))
            .corner_radius(4)
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(error).size(14.0).color(DANGER));
            });
        ui.add_space(16.0);
    }

    let enabled = !app.logging_in;
    let server_empty = app.server.trim().is_empty();
    let server = field(
        ui,
        t("native.server"),
        "https://backspace.example.org",
        &mut app.server,
        enabled,
        false,
    );
    let username = field(
        ui,
        t("common.labels.username"),
        "",
        &mut app.username,
        enabled,
        false,
    );
    let password = field(
        ui,
        t("common.labels.password"),
        "",
        &mut app.password,
        enabled,
        true,
    );
    if app.registering {
        ui.label(
            RichText::new(t("native.invite"))
                .size(12.0)
                .color(SECONDARY),
        );
        ui.add_enabled(
            enabled,
            TextEdit::singleline(&mut app.registration_invite)
                .hint_text(t("auth.register.invite.placeholder"))
                .desired_width(f32::INFINITY),
        );
        ui.add_space(12.0);
    }
    if first_frame && enabled {
        if server_empty {
            server.request_focus();
        } else {
            username.request_focus();
        }
    }

    let valid = enabled
        && !app.server.trim().is_empty()
        && !app.username.trim().is_empty()
        && !app.password.is_empty();
    let submit = ui
        .scope(|ui| {
            let visuals = &mut ui.style_mut().visuals.widgets;
            visuals.inactive.weak_bg_fill = ACCENT;
            visuals.hovered.weak_bg_fill = Color32::from_rgb(107, 92, 224);
            visuals.active.weak_bg_fill = Color32::from_rgb(95, 79, 208);
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                ui.add_enabled(
                    valid,
                    Button::new(
                        RichText::new(if app.logging_in {
                            if app.registering {
                                t("auth.register.submitting")
                            } else {
                                t("auth.login.submitting")
                            }
                        } else if app.registering {
                            t("native.register")
                        } else {
                            t("common.actions.logIn")
                        })
                        .font(semibold(16.0))
                        .color(Color32::WHITE),
                    )
                    .stroke(Stroke::NONE)
                    .corner_radius(4)
                    .min_size(vec2(ui.available_width(), FIELD_HEIGHT)),
                )
            })
            .inner
        })
        .inner;
    let keyboard_submit = [server, username, password]
        .iter()
        .any(|field| field.has_focus() || field.lost_focus())
        && ui.input(|input| {
            !input
                .events
                .iter()
                .any(|event| matches!(event, Event::Ime(_)))
                && input.events.iter().any(|event| {
                    matches!(
                        event,
                        Event::Key {
                            key: Key::Enter,
                            pressed: true,
                            repeat: false,
                            modifiers,
                            ..
                        } if modifiers.is_none()
                    )
                })
        });
    if valid && (submit.clicked() || keyboard_submit) {
        app.login();
    }
    ui.add_space(12.0);
    if ui
        .add_enabled(
            enabled,
            Button::new(
                RichText::new(if app.registering {
                    t("native.signInPrompt")
                } else {
                    t("auth.register.title")
                })
                .color(ACCENT),
            )
            .frame(false),
        )
        .clicked()
    {
        app.registering = !app.registering;
        app.status = None;
    }
}

fn field(
    ui: &mut Ui,
    label: &str,
    placeholder: &str,
    value: &mut String,
    enabled: bool,
    password: bool,
) -> egui::Response {
    let label = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let field_label = ui.label(
                RichText::new(label.to_uppercase())
                    .font(semibold(12.0))
                    .color(SECONDARY),
            );
            ui.label(RichText::new("*").size(12.0).strong().color(DANGER));
            field_label
        })
        .inner;
    ui.add_space(8.0);
    let field = ui
        .scope(|ui| {
            let visuals = &mut ui.style_mut().visuals;
            visuals.selection.stroke = Stroke::new(2.0_f32, ACCENT);
            for widget in [
                &mut visuals.widgets.inactive,
                &mut visuals.widgets.hovered,
                &mut visuals.widgets.active,
            ] {
                widget.corner_radius = 4.into();
                widget.expansion = 0.0;
                widget.bg_stroke = Stroke::new(1.0_f32, Color32::from_white_alpha(15));
            }
            ui.add_enabled(
                enabled,
                TextEdit::singleline(value)
                    .password(password)
                    .hint_text(RichText::new(placeholder).size(14.0).color(TERTIARY))
                    .font(FontId::proportional(14.0))
                    .text_color(INK)
                    .background_color(INPUT)
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(12, 10))
                    .min_size(vec2(0.0, FIELD_HEIGHT)),
            )
        })
        .inner
        .labelled_by(label.id);
    ui.add_space(20.0);
    field
}
