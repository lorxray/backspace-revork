use eframe::egui::{
    self, Button, Color32, CornerRadius, Frame, Pos2, Rect, Response, RichText, Stroke, StrokeKind,
    Ui, WidgetInfo, WidgetType, vec2,
};

use crate::ui::{ACCENT, SECONDARY, TEXT, semibold};

pub(crate) const PANEL: Color32 = Color32::from_rgb(18, 18, 25);
pub(crate) const CARD: Color32 = Color32::from_rgb(26, 26, 36);
pub(crate) const ELEVATED: Color32 = Color32::from_rgb(36, 36, 47);
pub(crate) const BORDER: Color32 = Color32::from_rgb(43, 43, 55);
pub(crate) const MUTED: Color32 = Color32::from_rgb(93, 93, 107);

pub(crate) fn modal_frame(ctx: &egui::Context) -> Frame {
    Frame::popup(&ctx.style())
        .fill(PANEL)
        .corner_radius(10)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .inner_margin(egui::Margin::same(18))
}

#[derive(Clone, Copy)]
pub(crate) enum Icon {
    Close,
    Search,
    Transfers,
    Bell,
    MutedBell,
    Add,
    Join,
    Compass,
    Smile,
    Reply,
    More,
    Menu,
    Edit,
    Trash,
    Up,
    Down,
    Right,
    Clock,
    Chat,
}

pub(crate) fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    size: [f32; 2],
    enabled: bool,
) -> Response {
    let response = ui.add_enabled(
        enabled,
        Button::new("")
            .frame(false)
            .min_size(vec2(size[0], size[1])),
    );
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(response.rect, 5, ELEVATED);
    }
    let color = if response.hovered() || response.has_focus() {
        TEXT
    } else if matches!(
        icon,
        Icon::Search | Icon::Bell | Icon::MutedBell | Icon::Transfers | Icon::Smile | Icon::Add
    ) {
        Color32::from_rgb(92, 92, 104)
    } else {
        SECONDARY
    };
    paint_icon(
        ui,
        response.rect.center(),
        icon,
        if enabled { color } else { MUTED },
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    response.on_hover_text(label)
}

pub(crate) fn paint_icon(ui: &Ui, center: Pos2, icon: Icon, color: Color32) {
    let p = |x, y| center + vec2(x, y);
    let stroke = Stroke::new(1.45_f32, color);
    let painter = ui.painter();
    let line = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            points.iter().map(|&(x, y)| p(x, y)).collect(),
            stroke,
        ));
    };
    match icon {
        Icon::Transfers => {
            line(&[(0.0, -7.0), (0.0, 3.0)]);
            line(&[(-3.6, -0.5), (0.0, 3.0), (3.6, -0.5)]);
            line(&[(-7.0, 5.0), (-7.0, 7.0), (7.0, 7.0), (7.0, 5.0)]);
        }
        Icon::Search => {
            painter.circle_stroke(p(-1.6, -1.6), 5.5, Stroke::new(1.9_f32, color));
            painter.line_segment([p(2.4, 2.4), p(7.5, 7.5)], Stroke::new(2.2_f32, color));
        }
        Icon::Add => {
            painter.circle_filled(center, 8.5, color);
            let cut = Stroke::new(1.8_f32, crate::ui::SIDEBAR);
            painter.line_segment([p(-4.3, 0.0), p(4.3, 0.0)], cut);
            painter.line_segment([p(0.0, -4.3), p(0.0, 4.3)], cut);
        }
        Icon::Join => {
            for x in [-1.0, 1.0] {
                painter.add(egui::Shape::convex_polygon(
                    vec![p(0.0, -8.5), p(x * 6.4, 7.5), p(0.0, 5.0)],
                    color,
                    Stroke::NONE,
                ));
            }
        }
        Icon::Compass => {
            painter.circle_stroke(center, 7.7, stroke);
            painter.add(egui::Shape::convex_polygon(
                vec![p(-4.6, 4.6), p(-1.5, -1.5), p(4.6, -4.6), p(1.5, 1.5)],
                color,
                Stroke::NONE,
            ));
            painter.circle_filled(center, 1.0, crate::ui::SIDEBAR);
        }
        Icon::Bell | Icon::MutedBell => {
            painter.circle_filled(p(0.0, -7.0), 1.6, color);
            painter.rect_filled(
                Rect::from_min_max(p(-5.3, -6.5), p(5.3, 4.0)),
                CornerRadius {
                    nw: 5,
                    ne: 5,
                    sw: 0,
                    se: 0,
                },
                color,
            );
            painter.add(egui::Shape::convex_polygon(
                vec![p(-5.3, 1.0), p(5.3, 1.0), p(7.4, 5.0), p(-7.4, 5.0)],
                color,
                Stroke::NONE,
            ));
            painter.circle_filled(p(0.0, 7.0), 1.65, color);
            if matches!(icon, Icon::MutedBell) {
                for (width, ink) in [(4.0_f32, crate::ui::SIDEBAR), (1.6_f32, color)] {
                    painter.line_segment([p(-8.0, -8.0), p(8.0, 8.0)], Stroke::new(width, ink));
                }
            }
        }
        Icon::Smile => {
            painter.circle_stroke(center, 8.0, stroke);
            for x in [-2.7, 2.7] {
                painter.circle_filled(p(x, -2.0), 1.1, color);
            }
            line(&[(-3.7, 1.6), (-2.0, 3.3), (0.0, 3.8), (2.0, 3.3), (3.7, 1.6)]);
        }
        Icon::Reply => line(&[
            (-1.0, -6.0),
            (-7.0, -1.0),
            (-1.0, 4.0),
            (-1.0, 1.0),
            (3.0, 2.0),
            (6.0, 5.0),
            (5.0, 0.0),
            (3.0, -2.0),
            (-1.0, -3.0),
            (-1.0, -6.0),
        ]),
        Icon::More => {
            for x in [-5.0, 0.0, 5.0] {
                painter.circle_filled(p(x, 0.0), 1.6, color);
            }
        }
        Icon::Menu => {
            for y in [-5.0, 0.0, 5.0] {
                painter.line_segment([p(-7.0, y), p(7.0, y)], stroke);
            }
        }
        Icon::Close => {
            painter.line_segment([p(-5.0, -5.0), p(5.0, 5.0)], stroke);
            painter.line_segment([p(5.0, -5.0), p(-5.0, 5.0)], stroke);
        }
        Icon::Down => line(&[(-3.0, -1.5), (0.0, 1.5), (3.0, -1.5)]),
        Icon::Up => line(&[(-2.7, 1.0), (0.0, -1.7), (2.7, 1.0)]),
        Icon::Right => line(&[(-1.4, -3.3), (2.0, 0.0), (-1.4, 3.3)]),
        Icon::Edit => {
            line(&[
                (-6.0, 6.0),
                (-5.0, 1.7),
                (2.7, -5.9),
                (5.9, -2.7),
                (-1.7, 5.0),
                (-6.0, 6.0),
            ]);
            painter.line_segment([p(0.6, -3.8), p(3.8, -0.6)], stroke);
        }
        Icon::Trash => {
            line(&[(-5.0, -3.6), (5.0, -3.6)]);
            line(&[(-2.2, -4.5), (-2.2, -6.0), (2.2, -6.0), (2.2, -4.5)]);
            line(&[(-3.7, -2.2), (-2.9, 5.8), (2.9, 5.8), (3.7, -2.2)]);
            for x in [-1.1, 1.1] {
                painter.line_segment([p(x, -1.1), p(x, 3.6)], stroke);
            }
        }
        Icon::Clock => {
            painter.circle_stroke(center, 5.0, stroke);
            line(&[(0.0, -3.0), (0.0, 0.0), (2.4, 1.2)]);
        }
        Icon::Chat => {
            painter.circle_filled(p(0.4, -0.5), 5.8, color);
            painter.add(egui::Shape::convex_polygon(
                vec![p(-4.4, 2.6), p(-5.8, 5.9), p(-1.8, 4.7)],
                color,
                Stroke::NONE,
            ));
        }
    }
}

pub(crate) fn tab(ui: &mut Ui, text: &str, selected: bool) -> Response {
    ui.add(
        Button::new(RichText::new(text).font(semibold(14.0)).color(if selected {
            TEXT
        } else {
            SECONDARY
        }))
        .fill(ELEVATED)
        .stroke(Stroke::NONE)
        .frame_when_inactive(selected)
        .corner_radius(6)
        .min_size(vec2(0.0, 36.0)),
    )
}

pub(crate) fn primary(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    ui.add_enabled(
        enabled,
        Button::new(
            RichText::new(text)
                .font(semibold(14.0))
                .color(Color32::WHITE),
        )
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(6)
        .min_size(vec2(84.0, 34.0)),
    )
}

pub(crate) fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0_f32, BORDER),
    );
}

pub(crate) fn outline(ui: &Ui, rect: Rect, rounding: CornerRadius, color: Color32) {
    ui.painter().rect_stroke(
        rect,
        rounding,
        Stroke::new(1.0_f32, color),
        StrokeKind::Inside,
    );
}

pub(crate) fn percent_slider(ui: &mut Ui, value: &mut u16, max: u16) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = ui.available_width();
        let visuals = ui.visuals_mut();
        for state in [
            &mut visuals.widgets.noninteractive,
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
        ] {
            state.bg_fill = Color32::TRANSPARENT;
            state.fg_stroke = Stroke::NONE;
        }
        let response = ui.add(
            egui::Slider::new(value, 0..=max)
                .handle_shape(egui::style::HandleShape::Circle)
                .trailing_fill(false)
                .show_value(false),
        );
        let rect = response.rect;
        let rail = Rect::from_center_size(rect.center(), vec2(rect.width(), 7.0));
        // egui leaves one handle radius at each end of the slider's value range.
        let radius = rect.height() / 2.5;
        let x = egui::lerp(
            rect.x_range().shrink(radius),
            f32::from(*value) / f32::from(max),
        );
        ui.painter().rect_filled(rail, 3, BORDER);
        if *value > 0 {
            let fill = Rect::from_min_max(
                rail.min,
                egui::pos2((x + 3.0).min(rail.right()), rail.bottom()),
            );
            ui.painter().rect_filled(fill, 3, ACCENT);
        }
        ui.painter()
            .circle_filled(egui::pos2(x, rect.center().y), 6.0, Color32::WHITE);
        if response.has_focus() {
            outline(ui, rect, 4.into(), ACCENT);
        }
        response
    })
    .inner
}

pub(crate) fn toggle(ui: &mut Ui, label: &str, value: &mut bool) -> bool {
    toggle_detail(ui, label, None, value)
}

pub(crate) fn toggle_detail(
    ui: &mut Ui,
    label: &str,
    description: Option<&str>,
    value: &mut bool,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        if description.is_some() {
            ui.spacing_mut().item_spacing.x = 16.0;
        }
        let text_width = (ui.available_width() - ui.spacing().item_spacing.x - 44.0).max(1.0);
        let title = ui
            .allocate_ui_with_layout(
                vec2(text_width, 24.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(text_width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let response = ui.add(
                        egui::Label::new(RichText::new(label).font(semibold(14.0)))
                            .wrap()
                            .sense(egui::Sense::click()),
                    );
                    if let Some(description) = description {
                        ui.label(RichText::new(description).size(12.0).color(MUTED));
                    }
                    response
                },
            )
            .inner;
        let (rect, mut response) = ui.allocate_exact_size(vec2(44.0, 24.0), egui::Sense::click());
        if response.clicked() || title.clicked() {
            *value = !*value;
            response.mark_changed();
            changed = true;
        }
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *value, label)
        });
        let p = ui.ctx().animate_bool(response.id, *value);
        ui.painter().rect_filled(
            rect,
            12,
            if *value {
                ACCENT
            } else {
                Color32::from_rgb(58, 58, 68)
            },
        );
        ui.painter().circle_filled(
            rect.left_center() + vec2(12.0 + 20.0 * p, 0.0),
            8.0,
            Color32::WHITE,
        );
        if response.has_focus() {
            outline(ui, rect.expand(2.0), 12.into(), TEXT);
        }
    });
    changed
}

pub(crate) fn hash_glyph(ui: &Ui, center: Pos2, size: f32, color: Color32) {
    let point = |x: f32, y: f32| center + vec2(x, y) * (size / 18.);
    let stroke = Stroke::new(size / 9., color);
    for side in [-1., 1.] {
        let d = side * 4.;
        ui.painter()
            .line_segment([point(d + 1.5, -8.), point(d - 1.5, 8.)], stroke);
        ui.painter()
            .line_segment([point(-8. - d * 0.17, d), point(8. - d * 0.17, d)], stroke);
    }
}
