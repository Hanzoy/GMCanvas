use crate::{
    glass,
    settings::segmented::{self, ToolbarIcons},
    theme::Palette,
};
use eframe::egui::{
    self, vec2, Align2, Area, Color32, CursorIcon, FontId, Order, Painter, Rect, Sense, Shape,
    Stroke, Ui, UiBuilder, WidgetInfo, WidgetType,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    ZoomOut,
    ResetZoom,
    ZoomIn,
    Select,
    Hand,
    Home,
}

const BUTTON: f32 = 38.0;
const PERCENT_WIDTH: f32 = 54.0;
const DIVIDER: f32 = 10.0;
const INSET: f32 = 4.0;
pub(super) const EDGE_INSET: f32 = 16.0;

const VIEW_WIDTH: f32 = 3.0 * BUTTON + PERCENT_WIDTH + DIVIDER + 2.0 * INSET;

pub(super) fn tool_controls_rect(board: Rect, available: Rect) -> Rect {
    let size = vec2(2.0 * (BUTTON + INSET), BUTTON + 2.0 * INSET)
        .min(available.size().max(egui::Vec2::ZERO));
    let left = (board.center().x - size.x * 0.5)
        .max(available.left() + EDGE_INSET)
        .min(available.right() - size.x);
    let top = (board.top() + crate::shell::HEADER_HEIGHT).min(board.bottom() - size.y);
    Rect::from_min_size(egui::pos2(left, top), size)
}

pub(super) fn view_controls_rect(board: Rect) -> Rect {
    let size = vec2(VIEW_WIDTH, BUTTON + 2.0 * INSET).min(board.size().max(egui::Vec2::ZERO));
    let margin = (board.size() - size)
        .max(egui::Vec2::ZERO)
        .min(vec2(EDGE_INSET, EDGE_INSET));
    Rect::from_min_size(board.max - margin - size, size)
}

pub fn show(
    parent: &Ui,
    available: Rect,
    zoom: f64,
    hand: bool,
    glass: Option<&glass::Glass>,
    settings_open: bool,
) -> Option<Action> {
    let board = parent.max_rect();
    if !available.is_positive() {
        return None;
    }
    let tools = tool_controls_rect(board, available);
    let area = |id, bounds: Rect| {
        Area::new(id)
            .order(Order::Middle)
            .fixed_pos(bounds.min)
            .default_size(bounds.size())
            .constrain_to(available)
            .fade_in(false)
            .movable(false)
            .interactable(!settings_open)
            .enabled(!settings_open)
            .sense(Sense::click_and_drag() - Sense::focusable_noninteractive())
    };
    let current = if hand { Action::Hand } else { Action::Select };
    let tool_id = parent.id().with("canvas_tools");
    let next = area(tool_id, tools)
        .show(parent.ctx(), |ui| {
            let (track, _) = ui.allocate_exact_size(tools.size(), Sense::hover());
            segmented::show(
                ui,
                tool_id.with("segment"),
                track,
                &[(Action::Select, "选择工具"), (Action::Hand, "平移工具")],
                current,
                Palette::from_visuals(ui.visuals()),
                glass,
                Some(ToolbarIcons {
                    draw: draw_icon,
                    help: help_text,
                }),
            )
        })
        .inner;
    let view = view_controls_rect(available);
    let zoom_action = area(parent.id().with("canvas_view"), view)
        .show(parent.ctx(), |ui| {
            let (bounds, _) = ui.allocate_exact_size(view.size(), Sense::hover());
            glass::surface(ui, bounds, 23, glass);
            zoom_controls(ui, bounds, zoom, Palette::from_visuals(ui.visuals()))
        })
        .inner;
    zoom_action.or_else(|| (current != next).then_some(next))
}

fn help_text(action: Action) -> &'static str {
    match action {
        Action::Select => "选择工具 · 拖动可框选",
        Action::Hand => "平移工具 · 拖动可移动画布",
        Action::Home => "复位视图 · 回到原点并恢复 100% 缩放",
        Action::ZoomOut => "缩小",
        Action::ZoomIn => "放大",
        Action::ResetZoom => "恢复 100% 缩放",
    }
}

fn zoom_controls(ui: &mut Ui, bounds: Rect, zoom: f64, colors: Palette) -> Option<Action> {
    let inner = bounds.shrink(INSET);
    if !inner.is_positive() {
        return None;
    }
    let scale = inner.width() / (VIEW_WIDTH - 2.0 * INSET);
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 0.0;
    let mut clicked = None;
    for (action, label, enabled) in [
        (Action::ZoomOut, "缩小", zoom > 0.1),
        (Action::ResetZoom, "恢复 100% 缩放", true),
        (Action::ZoomIn, "放大", zoom < 2.0),
        (Action::Home, "复位画布视图", true),
    ] {
        if action == Action::Home {
            let (gap, _) =
                row.allocate_exact_size(vec2(DIVIDER * scale, inner.height()), Sense::hover());
            let half = (gap.height() * 0.5).min(8.0);
            row.painter().vline(
                gap.center().x,
                gap.center().y - half..=gap.center().y + half,
                Stroke::new(1.0_f32, colors.glass_divider),
            );
        }
        let width = if action == Action::ResetZoom {
            PERCENT_WIDTH
        } else {
            BUTTON
        };
        if row
            .add_enabled(enabled, |ui: &mut Ui| {
                let (rect, response) =
                    ui.allocate_exact_size(vec2(width * scale, inner.height()), Sense::click());
                response.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label)
                });
                let painter = ui.painter();
                colors.interaction(painter, &response, rect.shrink(1.0), 18, false);
                let ink = if response.hovered() {
                    colors.text
                } else {
                    colors.secondary
                };
                if action == Action::ResetZoom {
                    painter.with_clip_rect(rect).text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        format!("{:.0}%", zoom * 100.0),
                        FontId::proportional(14.0 * scale),
                        ink,
                    );
                } else {
                    let side = 20.0_f32.min(rect.width()).min(rect.height());
                    draw_icon(
                        painter,
                        Rect::from_center_size(rect.center(), vec2(side, side)),
                        action,
                        ink,
                    );
                }
                response
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(help_text(action))
            })
            .clicked()
        {
            clicked = Some(action);
        }
    }
    clicked
}

fn draw_icon(painter: &Painter, rect: Rect, action: Action, ink: Color32) {
    use Action::*;

    let center = rect.center();
    let scale = rect.width() / 20.0;
    let stroke = Stroke::new(1.55 * scale, ink);
    let point = |x, y| center + vec2(x, y) * scale;
    let outline = |points: &[(f32, f32)]| {
        let points = points.iter().map(|&(x, y)| point(x, y)).collect();
        painter.add(Shape::closed_line(points, stroke));
    };
    match action {
        ZoomOut | ZoomIn => {
            painter.line_segment([point(-5.5, 0.0), point(5.5, 0.0)], stroke);
            if action == ZoomIn {
                painter.line_segment([point(0.0, -5.5), point(0.0, 5.5)], stroke);
            }
        }
        Select => outline(&[
            (-5.5, -7.4),
            (6.7, 1.2),
            (1.3, 2.0),
            (3.8, 6.4),
            (1.3, 7.7),
            (-1.2, 3.2),
            (-4.8, 7.2),
        ]),
        Hand => outline(&[
            (-3.8, 0.5),
            (-3.8, -5.6),
            (-3.3, -6.5),
            (-2.2, -6.7),
            (-1.4, -5.8),
            (-1.4, -1.5),
            (-1.4, -7.1),
            (-0.7, -8.0),
            (0.5, -8.0),
            (1.1, -7.0),
            (1.1, -1.9),
            (1.1, -6.1),
            (1.8, -6.9),
            (2.9, -6.9),
            (3.6, -6.0),
            (3.6, -1.0),
            (3.6, -4.2),
            (4.4, -5.0),
            (5.5, -4.9),
            (6.2, -3.9),
            (6.2, 2.3),
            (5.7, 4.9),
            (4.2, 6.8),
            (2.2, 7.7),
            (-0.8, 7.7),
            (-2.8, 7.1),
            (-4.2, 5.8),
            (-7.6, 1.0),
            (-7.6, 0.0),
            (-6.9, -0.8),
            (-5.8, -0.9),
        ]),
        Home => {
            painter.circle_stroke(center, 6.1 * scale, stroke);
            painter.circle_filled(center, 1.7 * scale, ink);
            for tip in [
                vec2(8.0, 0.0),
                vec2(-8.0, 0.0),
                vec2(0.0, 8.0),
                vec2(0.0, -8.0),
            ] {
                painter.line_segment([center + tip * 0.72 * scale, center + tip * scale], stroke);
            }
        }
        ResetZoom => {}
    }
}
