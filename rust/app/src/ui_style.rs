use eframe::egui::{
    self, Button, Color32, CornerRadius, Frame, Pos2, Rect, Response, RichText, Stroke, StrokeKind,
    Ui, WidgetInfo, WidgetType, vec2,
};

use crate::ui::{ACCENT, SECONDARY, TEXT, semibold};

pub(crate) const PANEL: Color32 = Color32::from_rgb(18, 18, 25);
pub(crate) const CARD: Color32 = Color32::from_rgb(26, 26, 36);
pub(crate) const ELEVATED: Color32 = Color32::from_rgb(36, 36, 47);
pub(crate) const BORDER: Color32 = Color32::from_rgb(43, 43, 55);
pub(crate) const MUTED: Color32 = Color32::from_rgb(100, 100, 116);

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
    Edit,
    Trash,
    Up,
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
        Icon::Close => {
            painter.line_segment([p(-5.0, -5.0), p(5.0, 5.0)], stroke);
            painter.line_segment([p(5.0, -5.0), p(-5.0, 5.0)], stroke);
        }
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
