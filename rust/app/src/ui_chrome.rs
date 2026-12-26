//! Windows chrome, navigation and the adjustable channel column.
use crate::i18n::t;
use crate::{
    App,
    ui::{BASE, BORDER, ONLINE, SECONDARY, TEXT},
    ui_navigation,
};
use eframe::egui::{
    self, Color32, Context, CursorIcon, Frame, Key, Rect, ResizeDirection as Edge, Sense, Stroke,
    StrokeKind, ViewportCommand as Cmd, WidgetInfo, WidgetType, vec2,
};

pub(crate) fn title_bar(ctx: &Context, app: &mut App) {
    // Match the desktop overlay. The app zoom must not scale Windows caption controls.
    let scale = 1.0 / ctx.zoom_factor();
    let height = 32.0 * scale;
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    egui::TopBottomPanel::top("desktop-titlebar")
        .exact_height(height)
        .show_separator_line(false)
        .frame(Frame::NONE.fill(BASE))
        .show(ctx, |ui| {
            let r = ui.max_rect();
            let stroke = Stroke::new(scale, BORDER);
            ui.painter()
                .hline(r.x_range(), r.bottom() - scale * 0.5, stroke);
            let area = Rect::from_min_max(
                r.left_top() + vec2(64.0 * scale, 0.0),
                r.right_bottom() - vec2(138.0 * scale, 0.0),
            );
            let drag = ui.interact(area, ui.id().with("drag"), Sense::click_and_drag());
            if drag.double_clicked() {
                ctx.send_viewport_cmd(Cmd::Maximized(!maximized));
            } else if drag.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(Cmd::StartDrag);
            }
            for (i, label, delta) in [
                (0, t("common.navigation.backTooltip"), -1),
                (1, t("common.navigation.forwardTooltip"), 1),
            ] {
                let center = r.left_center() + vec2((20.0 + i as f32 * 28.0) * scale, 0.0);
                let rect = Rect::from_center_size(center, vec2(24.0, 24.0) * scale);
                let enabled = app.can_navigate(delta);
                let response = ui.interact(
                    rect,
                    ui.id().with(label),
                    if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
                let color = if !enabled {
                    Color32::from_rgb(46, 46, 54)
                } else if response.hovered() || response.has_focus() {
                    ui.painter()
                        .rect_filled(rect, 4, Color32::from_white_alpha(20));
                    TEXT
                } else {
                    SECONDARY
                };
                let p = |x, y| center + vec2(x * delta as f32, y) * scale;
                for (from, to) in [
                    (p(-5.3, 0.0), p(5.3, 0.0)),
                    (p(0.7, -4.6), p(5.3, 0.0)),
                    (p(0.7, 4.6), p(5.3, 0.0)),
                ] {
                    ui.painter()
                        .line_segment([from, to], Stroke::new(1.45 * scale, color));
                }
                if enabled && response.on_hover_text(label).clicked() {
                    app.navigate(delta);
                }
            }
            for (i, label) in [
                t("native.minimize"),
                if maximized {
                    t("native.restore")
                } else {
                    t("native.maximize")
                },
                t("common.actions.close"),
            ]
            .into_iter()
            .enumerate()
            {
                let center = r.right_center() - vec2((115.0 - 46.0 * i as f32) * scale, 0.0);
                let rect = Rect::from_center_size(center, vec2(46.0 * scale, height));
                let response = ui.interact(rect, ui.id().with(i), Sense::click());
                response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
                if response.hovered() || response.has_focus() {
                    ui.painter().rect_filled(
                        rect,
                        0,
                        if i == 2 {
                            Color32::from_rgb(196, 43, 28)
                        } else {
                            Color32::from_white_alpha(22)
                        },
                    );
                }
                let stroke = Stroke::new(scale, TEXT);
                let p = |x, y| center + vec2(x, y) * scale;
                match i {
                    0 => {
                        ui.painter()
                            .line_segment([p(-5.0, 0.0), p(5.0, 0.0)], stroke);
                    }
                    1 if maximized => {
                        ui.painter().rect_stroke(
                            Rect::from_min_max(p(-3.0, -5.0), p(5.0, 3.0)),
                            0,
                            stroke,
                            StrokeKind::Middle,
                        );
                        ui.painter().rect(
                            Rect::from_min_max(p(-5.0, -3.0), p(3.0, 5.0)),
                            0,
                            BASE,
                            stroke,
                            StrokeKind::Middle,
                        );
                    }
                    1 => {
                        ui.painter().rect_stroke(
                            Rect::from_center_size(center, vec2(10.0, 10.0) * scale),
                            0,
                            stroke,
                            StrokeKind::Middle,
                        );
                    }
                    _ => {
                        ui.painter()
                            .line_segment([p(-5.0, -5.0), p(5.0, 5.0)], stroke);
                        ui.painter()
                            .line_segment([p(-5.0, 5.0), p(5.0, -5.0)], stroke);
                    }
                }
                if response.on_hover_text(label).clicked() {
                    match i {
                        0 => ctx.send_viewport_cmd(Cmd::Minimized(true)),
                        1 => ctx.send_viewport_cmd(Cmd::Maximized(!maximized)),
                        _ => app.close_desktop_window(ctx),
                    }
                }
            }
        });
    if !maximized {
        resize_edges(ctx, 5.0 * scale);
    }
}

fn resize_edges(ctx: &Context, margin: f32) {
    let Some(pointer) = ctx.pointer_hover_pos() else {
        return;
    };
    let r = ctx.content_rect().shrink(margin);
    let direction = match (
        pointer.x < r.left(),
        pointer.x > r.right(),
        pointer.y < r.top(),
        pointer.y > r.bottom(),
    ) {
        (true, _, true, _) => (Edge::NorthWest, CursorIcon::ResizeNwSe),
        (true, _, _, true) => (Edge::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, true, _) => (Edge::NorthEast, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (Edge::SouthEast, CursorIcon::ResizeNwSe),
        (true, _, _, _) => (Edge::West, CursorIcon::ResizeHorizontal),
        (_, true, _, _) => (Edge::East, CursorIcon::ResizeHorizontal),
        (_, _, true, _) => (Edge::North, CursorIcon::ResizeVertical),
        (_, _, _, true) => (Edge::South, CursorIcon::ResizeVertical),
        _ => return,
    };
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(Cmd::BeginResize(direction.0));
    }
    ctx.set_cursor_icon(direction.1);
}

fn bounds(width: f32) -> (f32, f32) {
    if width >= 680.0 {
        (280.0, (width - 400.0).min(520.0))
    } else {
        (
            (width * 0.33).clamp(156.0, 248.0),
            (width * 0.43).min(280.0),
        )
    }
}

pub(crate) fn sidebar(ctx: &Context, app: &mut App, width: f32) {
    let (min, max) = bounds(width);
    let preferred = f32::from(app.preferences.sidebar_width);
    let actual = preferred.clamp(min, max);
    let panel = egui::SidePanel::left("backspace-navigation")
        .resizable(false)
        .exact_width(actual)
        .show_separator_line(false)
        .frame(Frame::NONE.fill(BASE))
        .show(ctx, |ui| ui_navigation::render(ui, app));
    if max <= min || max < 280.0 {
        return;
    }
    let rect = panel.response.rect;
    let handle = Rect::from_center_size(rect.right_center(), vec2(7.0, rect.height()));
    let response = egui::Area::new(egui::Id::new("sidebar-resizer"))
        .order(egui::Order::Middle)
        .fixed_pos(handle.min)
        .constrain(false)
        .movable(false)
        .show(ctx, |ui| {
            ui.set_min_size(handle.size());
            ui.spacing_mut().interact_size = handle.size();
            let (r, response) = ui.allocate_exact_size(handle.size(), Sense::click_and_drag());
            if response.hovered() || response.dragged() || response.has_focus() {
                ui.painter()
                    .vline(r.center().x, r.y_range(), Stroke::new(1.5_f32, ONLINE));
            }
            response
                .on_hover_cursor(CursorIcon::ResizeHorizontal)
                .on_hover_text(t("common.chrome.resizeSidebarHint"))
        })
        .inner;
    let mut next = None;
    if response.double_clicked() {
        next = Some(ui_navigation::DEFAULT_WIDTH);
    } else if response.dragged() {
        next = response
            .interact_pointer_pos()
            .map(|pos| pos.x.clamp(min, max));
    } else if response.has_focus() {
        next = ctx.input_mut(|i| {
            let step = if i.modifiers.shift { 40.0 } else { 10.0 };
            let modifiers = i.modifiers;
            if modifiers.alt || modifiers.command {
                return None;
            }
            for (key, value) in [
                (Key::ArrowLeft, actual - step),
                (Key::ArrowRight, actual + step),
                (Key::Home, min),
                (Key::End, max),
            ] {
                if i.consume_key(modifiers, key) {
                    return Some(value.clamp(min, max));
                }
            }
            None
        });
    }
    if let Some(value) = next {
        app.preferences.sidebar_width = value.round() as u16;
        ctx.request_repaint();
    }
    if response.drag_stopped() || (next.is_some() && !response.dragged()) {
        app.save_preferences();
    }
}
