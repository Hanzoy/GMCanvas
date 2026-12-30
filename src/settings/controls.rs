use crate::agents::balance::Report;
use crate::agents::quota::{now_seconds, QuotaReport, QuotaSnapshot, QuotaWindow};
use crate::theme::{title_font, Palette};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Painter, Pos2, Rect, Response,
    RichText, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, WidgetInfo, WidgetType,
};

mod balance;
pub(crate) use balance::{balance_control, balance_width};

#[derive(Clone, Copy)]
pub(crate) enum Symbol {
    Codex,
    DeepSeek,
    Claude,
    Antigravity,
    OpenCode,
    Plug,
    Package,
    Server,
    Plus,
    Text,
    Image,
    Account,
    Copy,
    Effort,
    Bolt,
    Lock,
    Unlock,
    Edit,
    Trash,
    Refresh,
    Settings,
    Check,
    Close,
    Chevron,
    ChevronDown,
}

impl Symbol {
    pub(crate) fn agent(agent: &crate::agents::Agent) -> Self {
        use crate::agents::Agent;
        match agent {
            Agent::Codex => Self::Codex,
            Agent::DeepSeek => Self::DeepSeek,
            Agent::Claude => Self::Claude,
            Agent::Antigravity => Self::Antigravity,
            Agent::Api => Self::Server,
            Agent::Plugin(id) if id == "opencode" => Self::OpenCode,
            Agent::Plugin(_) => Self::Package,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Tone {
    Quiet,
    Normal,
    Primary,
    Destructive,
}

pub(crate) fn glyph(p: &Painter, symbol: Symbol, c: Pos2, scale: f32, ink: Color32) {
    let at = |x, y| c + vec2(x, y) * scale;
    let pen = Stroke::new(1.45 * scale, ink);
    let line = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            pen,
        ));
    };
    match symbol {
        Symbol::Codex
        | Symbol::DeepSeek
        | Symbol::Claude
        | Symbol::Antigravity
        | Symbol::OpenCode => {
            let (name, png, tint): (_, &[u8], _) = match symbol {
                Symbol::Codex => (
                    "codex",
                    include_bytes!("../../assets/agent-icons/codex.png"),
                    Color32::WHITE,
                ),
                Symbol::DeepSeek => (
                    "deepseek",
                    include_bytes!("../../assets/agent-icons/deepseek.png"),
                    Color32::WHITE,
                ),
                Symbol::Claude => (
                    "claude",
                    include_bytes!("../../assets/agent-icons/claude.png"),
                    Color32::WHITE,
                ),
                Symbol::Antigravity => (
                    "antigravity",
                    include_bytes!("../../assets/agent-icons/antigravity.png"),
                    Color32::WHITE,
                ),
                _ => (
                    "opencode",
                    include_bytes!("../../assets/agent-icons/opencode.png"),
                    ink,
                ),
            };
            let id = Id::new(("agent_icon_texture", name));
            let cached = p
                .ctx()
                .data(|data| data.get_temp::<egui::TextureHandle>(id));
            let texture = cached.unwrap_or_else(|| {
                let image = image::load_from_memory(png)
                    .expect("bundled Agent icon")
                    .into_rgba8();
                let size = [image.width() as usize, image.height() as usize];
                let rgba = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                let texture = p
                    .ctx()
                    .load_texture(name, rgba, egui::TextureOptions::LINEAR);
                p.ctx()
                    .data_mut(|data| data.insert_temp(id, texture.clone()));
                texture
            });
            let face = Rect::from_center_size(c, vec2(24.0, 24.0) * scale);
            p.image(
                texture.id(),
                face,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                tint,
            );
        }
        Symbol::Plug => {
            line(&[(-4.5, -6.0), (-4.5, -2.0)]);
            line(&[(2.5, -6.0), (2.5, -2.0)]);
            line(&[
                (-6.5, -2.0),
                (4.5, -2.0),
                (4.5, 0.0),
                (2.5, 3.5),
                (0.0, 4.5),
                (-2.0, 4.5),
                (-4.5, 3.5),
                (-6.5, 0.0),
                (-6.5, -2.0),
            ]);
            line(&[(-1.0, 4.5), (-1.0, 7.0), (1.0, 9.0), (4.0, 9.0)]);
        }
        Symbol::Package => {
            line(&[
                (0.0, -8.0),
                (7.0, -4.0),
                (7.0, 4.0),
                (0.0, 8.0),
                (-7.0, 4.0),
                (-7.0, -4.0),
                (0.0, -8.0),
            ]);
            line(&[(-7.0, -4.0), (0.0, 0.0), (7.0, -4.0)]);
            line(&[(0.0, 0.0), (0.0, 8.0)]);
        }
        Symbol::Server => {
            for y in [-4.0, 4.0] {
                p.rect_stroke(
                    Rect::from_center_size(at(0.0, y), vec2(17.0, 6.0) * scale),
                    2,
                    pen,
                    StrokeKind::Inside,
                );
                p.circle_filled(at(4.0, y), 0.9 * scale, ink);
            }
        }
        Symbol::Settings => settings_glyph(p, c, ink),
        Symbol::Account => {
            p.circle_stroke(at(0.0, -3.2), 3.0 * scale, pen);
            p.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [at(-6.0, 6.0), at(-6.0, -0.8), at(6.0, -0.8), at(6.0, 6.0)],
                false,
                Color32::TRANSPARENT,
                pen,
            ));
        }
        Symbol::Copy => {
            p.rect_stroke(
                Rect::from_center_size(at(1.8, 1.8), vec2(10.4, 11.0) * scale),
                2.5,
                pen,
                StrokeKind::Middle,
            );
            line(&[
                (-5.8, 3.0),
                (-6.9, 2.0),
                (-6.9, -5.5),
                (-5.4, -7.0),
                (1.8, -7.0),
                (2.9, -6.0),
            ]);
        }
        Symbol::Effort => {
            for (x, y) in [(-5.5, 2.0), (-1.8, -1.0), (1.9, -4.0), (5.6, -7.0)] {
                p.line_segment([at(x, 5.5), at(x, y)], Stroke::new(2.0 * scale, ink));
            }
        }
        Symbol::Bolt => line(&[
            (2.0, -8.0),
            (-5.8, 1.0),
            (-0.5, 1.0),
            (-2.0, 8.0),
            (5.8, -1.0),
            (0.5, -1.0),
            (2.0, -8.0),
        ]),
        Symbol::Lock | Symbol::Unlock => {
            p.rect_stroke(
                Rect::from_min_max(at(-5.5, -1.5), at(5.5, 7.0)),
                2.0 * scale,
                pen,
                StrokeKind::Middle,
            );
            line(&[
                (-3.6, -1.5),
                (-3.6, -4.0),
                (-3.1, -5.8),
                (-1.8, -7.0),
                (0.0, -7.4),
                (1.8, -7.0),
                (3.1, -5.8),
                (3.6, -4.0),
            ]);
            if matches!(symbol, Symbol::Lock) {
                line(&[(3.6, -4.0), (3.6, -1.5)]);
            }
            line(&[(0.0, 1.7), (0.0, 3.9)]);
        }
        Symbol::Edit => {
            line(&[
                (-6.8, 6.8),
                (-5.7, 2.8),
                (3.6, -6.5),
                (5.0, -6.5),
                (6.5, -5.0),
                (6.5, -3.6),
                (-2.8, 5.7),
                (-6.8, 6.8),
            ]);
            line(&[(1.8, -4.7), (4.7, -1.8)]);
        }
        Symbol::Trash => {
            line(&[(-7.0, -5.0), (7.0, -5.0)]);
            line(&[(-2.6, -5.0), (-2.0, -7.5), (2.0, -7.5), (2.6, -5.0)]);
            line(&[
                (-5.3, -4.7),
                (-4.6, 6.0),
                (-3.5, 7.0),
                (3.5, 7.0),
                (4.6, 6.0),
                (5.3, -4.7),
            ]);
            for x in [-1.6, 1.6] {
                line(&[(x, -2.0), (x, 4.0)]);
            }
        }
        Symbol::Plus => {
            line(&[(-4.2, 0.0), (4.2, 0.0)]);
            line(&[(0.0, -4.2), (0.0, 4.2)]);
        }
        Symbol::Text => {
            line(&[(-6.0, -3.5), (-6.0, -6.0), (6.0, -6.0), (6.0, -3.5)]);
            line(&[(0.0, -6.0), (0.0, 6.0)]);
            line(&[(-2.5, 6.0), (2.5, 6.0)]);
        }
        Symbol::Image => {
            p.rect_stroke(
                Rect::from_center_size(c, vec2(16.0, 13.0) * scale),
                2.5 * scale,
                pen,
                StrokeKind::Middle,
            );
            p.circle_filled(at(-3.5, -2.4), 1.4 * scale, ink);
            line(&[
                (-7.4, 4.8),
                (-3.5, 1.0),
                (-1.0, 3.3),
                (3.3, -1.2),
                (7.8, 3.0),
            ]);
        }
        Symbol::Check => line(&[(-4.5, 0.0), (-1.4, 3.1), (4.7, -3.4)]),
        Symbol::Close => {
            line(&[(-3.8, -3.8), (3.8, 3.8)]);
            line(&[(-3.8, 3.8), (3.8, -3.8)]);
        }
        Symbol::Chevron => line(&[(-1.8, -4.0), (2.1, 0.0), (-1.8, 4.0)]),
        Symbol::ChevronDown => line(&[(-4.0, -1.8), (0.0, 2.1), (4.0, -1.8)]),
        Symbol::Refresh => {
            let arc: Vec<_> = (0..=20)
                .map(|i| {
                    let a = (-35.0 + i as f32 * 15.5).to_radians();
                    at(4.8 * a.cos(), 4.8 * a.sin())
                })
                .collect();
            p.add(Shape::line(arc, pen));
            line(&[(0.0, -7.0), (2.0, -4.8), (-0.6, -2.9)]);
        }
    }
}

pub(crate) fn settings_glyph(p: &Painter, center: Pos2, ink: Color32) {
    let mut outline = Vec::with_capacity(32);
    for tooth in 0..8 {
        for (offset, radius) in [(-0.36, 6.0), (-0.22, 7.8), (0.22, 7.8), (0.36, 6.0)] {
            let angle = std::f32::consts::TAU / 8.0 * (tooth as f32 + offset);
            outline.push(center + egui::Vec2::angled(angle) * radius);
        }
    }
    let pen = Stroke::new(1.4_f32, ink);
    p.add(Shape::closed_line(outline, pen));
    p.circle_stroke(center, 2.5, pen);
}

fn badge(ui: &Ui, symbol: Symbol, rect: Rect, colors: Palette) {
    let ink = if matches!(symbol, Symbol::Server) {
        let tint = if ui.visuals().dark_mode { 0.17 } else { 0.13 };
        ui.painter().rect_filled(
            rect,
            9,
            colors.surface.lerp_to_gamma(colors.secondary, tint),
        );
        colors.secondary
    } else {
        colors.text
    };
    glyph(ui.painter(), symbol, rect.center(), 1.0, ink);
}

pub(crate) fn button(ui: &mut Ui, label: &str, icon: Option<Symbol>, tone: Tone) -> Response {
    sized_button(ui, label, icon, tone, None)
}

fn sized_button(
    ui: &mut Ui,
    label: &str,
    icon: Option<Symbol>,
    tone: Tone,
    width: Option<f32>,
) -> Response {
    let colors = Palette::from_visuals(ui.visuals());
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, colors.text);
    let icon_space = if icon.is_some() { 18.0 } else { 0.0 };
    let inset = if tone == Tone::Quiet { 6.0 } else { 11.0 };
    let content_width = galley.size().x + icon_space;
    let (rect, response) = ui.allocate_exact_size(
        vec2(width.unwrap_or(content_width + 2.0 * inset), 28.0),
        Sense::click(),
    );
    let inset = (rect.width() - content_width) / 2.0;
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    let p = ui.painter();
    let ink = match tone {
        Tone::Primary => colors.app,
        Tone::Destructive => colors.destructive,
        Tone::Quiet if response.hovered() => colors.text,
        Tone::Quiet => colors.muted,
        Tone::Normal => colors.secondary,
    };
    match tone {
        Tone::Primary => {
            let shade = if response.is_pointer_button_down_on() {
                0.20
            } else if response.hovered() {
                0.10
            } else {
                0.0
            };
            p.rect_filled(rect, 7, colors.text.lerp_to_gamma(colors.app, shade));
        }
        Tone::Normal => {
            p.rect(
                rect,
                8,
                colors.glass_button,
                Stroke::new(1.0_f32, colors.glass_border),
                StrokeKind::Inside,
            );
        }
        Tone::Destructive => {
            p.rect(
                rect,
                8,
                colors.destructive.gamma_multiply(0.15),
                Stroke::new(1.0_f32, colors.destructive.gamma_multiply(0.34)),
                StrokeKind::Inside,
            );
        }
        _ => {}
    }
    colors.interaction(p, &response, rect, 8, false);
    if let Some(symbol) = icon {
        glyph(
            p,
            symbol,
            pos2(rect.left() + inset + 6.0, rect.center().y),
            1.0,
            ink,
        );
    }
    p.galley_with_override_text_color(
        pos2(
            rect.left() + inset + icon_space,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        ink,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(crate) fn icon_button(ui: &mut Ui, symbol: Symbol, label: &str, radius: u8) -> Response {
    let colors = Palette::from_visuals(ui.visuals());
    let (rect, response) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    colors.interaction(ui.painter(), &response, rect, radius, false);
    let ink = if matches!(symbol, Symbol::Unlock) {
        colors.warning
    } else {
        colors.secondary
    };
    glyph(ui.painter(), symbol, rect.center(), 1.0, ink);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(crate) fn section(ui: &mut Ui, title: &str, action: Option<(Symbol, &str)>) -> bool {
    section_button(ui, title, action).is_some_and(|r| r.clicked())
}

pub(crate) fn section_button(
    ui: &mut Ui,
    title: &str,
    action: Option<(Symbol, &str)>,
) -> Option<Response> {
    let colors = Palette::from_visuals(ui.visuals());
    let (rect, _) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            if action.is_some() { 28.0 } else { 22.0 },
        ),
        Sense::hover(),
    );
    let mut label = rect;
    let mut trigger = None;
    if let Some((symbol, text)) = action {
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let r = button(&mut right, text, Some(symbol), Tone::Quiet);
        label.set_right(r.rect.left() - 6.0);
        trigger = Some(r);
    }
    text_line(ui, label, title, title_font(ui, 14.0), colors.secondary);
    ui.interact(label, ui.id().with(("section", title)), Sense::hover())
        .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, title));
    ui.add_space(6.0);
    trigger
}

pub(crate) fn text_line(ui: &Ui, rect: Rect, text: &str, font: FontId, ink: Color32) -> bool {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(1.0));
    let galley = ui.painter().layout_job(job);
    let elided = galley.elided;
    ui.painter().galley(
        pos2(rect.left(), rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );
    elided
}

const AGENT_TRAILING_INSET: f32 = 24.0;

pub(crate) fn agent_list_heading(ui: &mut Ui) -> bool {
    let colors = Palette::from_visuals(ui.visuals());
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 45.0));
    let refresh_rect = Rect::from_center_size(
        rect.right_center() - vec2(AGENT_TRAILING_INSET, 1.0),
        vec2(30.0, 30.0),
    );
    let refresh = ui
        .interact(refresh_rect, ui.id().with("refresh_agents"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("刷新版本、账号、头像、额度与余额");
    refresh.widget_info(|| {
        WidgetInfo::labeled(WidgetType::Button, true, "刷新版本、账号、头像、额度与余额")
    });
    colors.interaction(ui.painter(), &refresh, refresh_rect, 6, false);
    glyph(
        ui.painter(),
        Symbol::Refresh,
        refresh_rect.center(),
        1.18,
        colors.secondary,
    );
    let mut title = rect;
    title.set_right(refresh_rect.left() - 5.0);
    title.set_bottom(rect.top() + 21.0);
    let mut detail = title;
    detail.set_top(title.bottom());
    detail.set_bottom(rect.bottom() - 4.0);
    let heading = "这台电脑上的编程 Agent";
    let subtitle = "管理登录账号和 API 账号，在每个对话中单独选择。";
    text_line(ui, title, heading, title_font(ui, 15.0), colors.text);
    text_line(
        ui,
        detail,
        subtitle,
        FontId::proportional(12.5),
        colors.muted,
    );
    ui.interact(
        title.union(detail),
        ui.id().with("agent_list_title"),
        Sense::hover(),
    )
    .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, format!("{heading}，{subtitle}")));
    ui.add_space(6.0);
    refresh.clicked()
}

pub(crate) struct AgentHeader<'a> {
    pub id: Id,
    pub name: &'a str,
    pub symbol: Symbol,
    pub installed: bool,
    pub version: Option<&'a str>,
    pub is_default: bool,
    pub quota: Option<&'a QuotaReport>,
    pub balance: Option<&'a Report>,
}

fn left_tooltip(ui: &Ui, response: &Response, width: f32, content: impl FnOnce(&mut Ui)) {
    if !(response.hovered() || response.has_focus()) || !ui.is_rect_visible(response.rect) {
        return;
    }
    let rect = response.rect;
    let (pivot, anchor) = if rect.left() - ui.ctx().screen_rect().left() >= width + 8.0 {
        (Align2::RIGHT_CENTER, rect.left_center() - vec2(6.0, 0.0))
    } else {
        (Align2::LEFT_CENTER, rect.right_center() + vec2(6.0, 0.0))
    };
    egui::Area::new(response.id.with("tooltip"))
        .order(egui::Order::Tooltip)
        .pivot(pivot)
        .fixed_pos(anchor)
        .default_width(width)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, content);
        });
}

fn quota_color(remaining: u8, colors: Palette) -> Color32 {
    match remaining {
        0..=15 => colors.destructive,
        16..=40 => colors.warning,
        _ => colors.text.lerp_to_gamma(colors.muted, 0.20),
    }
}

const QUOTA_SIZE: f32 = 36.0;

fn loading_ring(ui: &Ui, rect: Rect, colors: Palette) {
    // Balance text reserves extra width to the left of the quota column.
    let center = rect.right_center() - vec2(rect.width().min(QUOTA_SIZE) * 0.5, 0.0);
    egui::Spinner::new()
        .color(colors.secondary)
        .paint_at(ui, Rect::from_center_size(center, vec2(19.0, 19.0)));
}

pub(crate) fn progress_ring(
    p: &Painter,
    center: Pos2,
    radius: f32,
    fraction: f32,
    stroke: Stroke,
    track: Color32,
) {
    p.circle_stroke(center, radius, Stroke::new(stroke.width, track));
    if fraction > 0.0 {
        let sweep = std::f32::consts::TAU * fraction.min(1.0);
        let points = (0..=40)
            .map(|segment| {
                let angle = -std::f32::consts::FRAC_PI_2 + sweep * segment as f32 / 40.0;
                center + vec2(angle.cos(), angle.sin()) * radius
            })
            .collect();
        p.add(Shape::line(points, stroke));
    }
}

fn quota_ring(p: &Painter, rect: Rect, windows: &[QuotaWindow], colors: Palette) {
    // Keep both rings on the same model group. The tooltip lists all groups.
    let primary = &windows[..windows
        .iter()
        .take_while(|w| w.group == windows[0].group)
        .count()];
    let outer = primary
        .iter()
        .position(|w| w.period == "每周")
        .unwrap_or(primary.len() - 1);
    let short = (0..primary.len()).find(|&i| i != outer);
    let track = colors.quota_track;
    for (index, radius, width) in [(Some(outer), 10.5, 2.5_f32), (short, 6.2, 2.4)] {
        let Some(i) = index else { continue };
        let remaining = windows[i].remaining;
        progress_ring(
            p,
            rect.center(),
            radius,
            f32::from(remaining) / 100.0,
            Stroke::new(width, quota_color(remaining, colors)),
            track,
        );
    }
}

pub(crate) fn quota_control(
    ui: &Ui,
    rect: Rect,
    id: Id,
    report: Option<&QuotaReport>,
    compact: bool,
    colors: Palette,
) -> bool {
    let Some(report) = report.filter(|_| ui.is_rect_visible(rect)) else {
        return false;
    };
    let p = ui.painter();
    let clickable = match report {
        QuotaReport::Windows(data) => !data.refreshing,
        QuotaReport::Failed(_) => true,
        _ => false,
    };
    let response = if clickable {
        ui.interact(rect, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        ui.interact(rect, id, Sense::focusable_noninteractive())
    };
    colors.interaction(p, &response, rect, 8, !clickable);
    let hint = |kind, text: &str| {
        response.widget_info(|| WidgetInfo::labeled(kind, true, text));
        left_tooltip(ui, &response, 180.0, |ui| {
            ui.label(text);
        });
    };
    let data = match report {
        QuotaReport::Loading => {
            loading_ring(ui, rect, colors);
            hint(WidgetType::ProgressIndicator, "正在读取额度");
            return false;
        }
        QuotaReport::Failed(error) => {
            glyph(p, Symbol::Refresh, rect.center(), 1.4, colors.warning);
            hint(WidgetType::Button, &format!("{error} · 点击重试"));
            return response.clicked();
        }
        QuotaReport::Status(status) => {
            let label = if compact {
                match status.as_str() {
                    "点数不限" => "不限",
                    "需登录账号" => "需登录",
                    s if s.starts_with("剩余") => "点数",
                    _ => "暂无",
                }
            } else {
                status
            };
            p.with_clip_rect(rect.intersect(ui.clip_rect())).text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(12.0),
                colors.muted,
            );
            hint(WidgetType::Label, status);
            return false;
        }
        QuotaReport::Windows(data) if data.windows.is_empty() => return false,
        QuotaReport::Windows(data) => data,
    };
    quota_ring(p, rect, &data.windows, colors);
    if data.refreshing || data.error.is_some() {
        let marker = rect.center() + vec2(10.0, -10.0);
        p.circle_filled(marker, 7.0, colors.surface);
        if data.refreshing {
            egui::Spinner::new()
                .color(colors.secondary)
                .paint_at(ui, Rect::from_center_size(marker, vec2(11.0, 11.0)));
        } else {
            glyph(p, Symbol::Refresh, marker, 0.9, colors.warning);
        }
    }
    quota_details(ui, &response, data, colors);
    response.clicked()
}

fn quota_details(ui: &Ui, response: &Response, data: &QuotaSnapshot, colors: Palette) {
    let windows = &data.windows;
    let now = now_seconds();
    let age = match now.saturating_sub(data.updated_at) / 60 {
        0 => "刚刚更新".to_owned(),
        minutes => format!("{minutes} 分钟前更新"),
    };
    let action = if data.refreshing {
        "正在刷新"
    } else if data.error.is_some() {
        "点击重试"
    } else {
        "点击刷新"
    };
    for window in windows {
        if let Some(seconds) = window
            .resets_at
            .and_then(|t| t.checked_sub(now))
            .filter(|s| *s > 0)
        {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs((seconds - 1) % 60 + 1));
        }
    }
    let reset = |w: &QuotaWindow| {
        w.countdown(now)
            .map_or_else(|| "未提供重置时间".into(), |s| format!("{s}后重置"))
    };
    response.widget_info(|| {
        let detail = windows
            .iter()
            .map(|w| format!("{}剩余 {}%，{}", w.label(), w.remaining, reset(w)))
            .collect::<Vec<_>>()
            .join("；");
        let error = data
            .error
            .as_ref()
            .map_or_else(String::new, |s| format!("{s}，"));
        WidgetInfo::labeled(
            if data.refreshing {
                WidgetType::Label
            } else {
                WidgetType::Button
            },
            true,
            format!("账号额度，{detail}，{age}，{error}{action}"),
        )
    });
    let width = if windows[0].group.is_some() {
        288.0
    } else {
        212.0
    };
    left_tooltip(ui, response, width, |ui| {
        egui::Grid::new(response.id.with("periods"))
            .min_col_width(0.0)
            .min_row_height(18.0)
            .spacing(vec2(8.0, 4.0))
            .show(ui, |ui| {
                for w in windows {
                    let ink = quota_color(w.remaining, colors);
                    let (dot, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3.0, ink);
                    ui.label(RichText::new(w.label()).size(12.0).color(colors.secondary));
                    ui.label(
                        RichText::new(format!("{}%", w.remaining))
                            .size(12.0)
                            .color(ink),
                    );
                    ui.label(RichText::new(reset(w)).size(12.0).color(colors.secondary));
                    ui.end_row();
                }
            });
        if let Some(error) = &data.error {
            ui.label(RichText::new(error).size(12.0).color(colors.warning));
        }
        ui.label(
            RichText::new(format!("{age} · {action}"))
                .size(12.0)
                .color(colors.muted),
        );
    });
}

// Reserve the tag's width before truncating the title so the two stay adjacent.
fn title_tag(
    ui: &Ui,
    bounds: &mut Rect,
    title: &str,
    font: &FontId,
    tag: &str,
    colors: Palette,
) -> Rect {
    let p = ui.painter();
    let label = p.layout_no_wrap(tag.into(), FontId::proportional(11.0), colors.secondary);
    let size = label.size() + vec2(10.0, 2.0);
    let title_width = p
        .layout_no_wrap(title.into(), font.clone(), colors.text)
        .size()
        .x;
    bounds.set_right((bounds.right() - size.x - 6.0).max(bounds.left()));
    let pill = Rect::from_center_size(
        pos2(
            bounds.left() + title_width.min(bounds.width()) + 6.0 + size.x / 2.0,
            bounds.center().y,
        ),
        size,
    );
    p.rect_filled(pill, 5, colors.glass_well_hover);
    p.galley(pill.center() - label.size() / 2.0, label, colors.secondary);
    pill
}

pub(crate) fn paint_switch(ui: &Ui, id: Id, center: Pos2, enabled: bool) -> Rect {
    let colors = Palette::from_visuals(ui.visuals());
    let p = ui.painter();
    let track = Rect::from_center_size(center, vec2(30.0, 17.0));
    let t = ui.ctx().animate_bool_with_time(id, enabled, 0.16);
    let track_color = colors
        .surface
        .lerp_to_gamma(colors.muted, 0.55)
        .lerp_to_gamma(colors.switch_on, t);
    p.rect_filled(track, 9.0, track_color);
    p.circle_filled(
        center + vec2(egui::lerp(-6.5..=6.5, t), 0.0),
        6.5,
        Color32::WHITE,
    );
    track
}

pub(crate) fn agent_disclosure_clicked(ctx: &egui::Context, header: Id) -> bool {
    [header, header.with("disclosure")]
        .into_iter()
        .any(|id| ctx.read_response(id).is_some_and(|r| r.clicked()))
}

pub(crate) fn agent_header(
    ui: &mut Ui,
    header: AgentHeader<'_>,
    expanded: bool,
    enabled: Option<&mut bool>,
) -> bool {
    let colors = Palette::from_visuals(ui.visuals());
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 62.0));
    let header_rect = rect.expand2(vec2(14.0, 0.0));
    if expanded && ui.rect_contains_pointer(header_rect) {
        ui.painter().rect_filled(
            header_rect,
            egui::CornerRadius {
                nw: 14,
                ne: 14,
                sw: 0,
                se: 0,
            },
            colors.glass_well_hover,
        );
    }
    let cy = rect.center().y;
    // The header sits just inside the card's 1 pt stroke.
    let center = pos2(header_rect.right() + 1.0 - AGENT_TRAILING_INSET, cy);
    let arrow_rect = Rect::from_center_size(center, vec2(30.0, 40.0));
    let switch_rect = Rect::from_center_size(center - vec2(40.0, 0.0), vec2(44.0, 40.0));
    let name_x = rect.left() + AGENT_TEXT_INSET;
    let quota_right = if enabled.is_some() {
        switch_rect.left()
    } else {
        arrow_rect.left()
    } - 8.0;
    let quota_width = match (header.balance, header.quota) {
        (Some(report), _) => balance_width(ui, report).min((quota_right - name_x - 56.0).max(0.0)),
        (_, Some(QuotaReport::Status(status))) => ui
            .painter()
            .layout_no_wrap(status.clone(), FontId::proportional(12.0), colors.muted)
            .size()
            .x
            .min((quota_right - name_x - 72.0).max(0.0)),
        (_, Some(_)) => QUOTA_SIZE,
        _ => 0.0,
    };
    let quota_area = Rect::from_center_size(
        pos2(quota_right - quota_width / 2.0, cy),
        vec2(quota_width, QUOTA_SIZE),
    );
    let name_end = quota_area.left() - if quota_width > 0.0 { 8.0 } else { 0.0 };
    let name = header.name;
    let row = ui
        .interact(
            header_rect,
            header.id,
            Sense::click() - Sense::focusable_noninteractive(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter();
    if let Some(enabled) = enabled {
        let switch = ui
            .interact(switch_rect, ui.id().with("enabled"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("允许从画布启动 {name}"));
        if switch.clicked() {
            *enabled = !*enabled;
        }
        switch.widget_info(|| {
            WidgetInfo::selected(WidgetType::Checkbox, true, *enabled, format!("启用 {name}"))
        });
        let track = paint_switch(ui, switch.id, switch_rect.center(), *enabled);
        colors.interaction(p, &switch, track.expand(2.0), 10, true);
    }
    let arrow = ui
        .interact(arrow_rect, header.id.with("disclosure"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let action = if expanded { "收起" } else { "展开" };
    arrow.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::CollapsingHeader,
            true,
            format!("{action} {name} 配置"),
        )
    });
    ui.ctx()
        .accesskit_node_builder(arrow.id, |node| node.set_expanded(expanded));
    let arrow = arrow.on_hover_text(format!("{action}配置"));

    colors.interaction(
        p,
        &arrow,
        Rect::from_center_size(center, vec2(25.0, 25.0)),
        6,
        true,
    );
    glyph(
        p,
        if expanded {
            Symbol::ChevronDown
        } else {
            Symbol::Chevron
        },
        center,
        1.05,
        if row.is_pointer_button_down_on() || arrow.is_pointer_button_down_on() {
            colors.text
        } else {
            colors.secondary
        },
    );
    glyph(
        p,
        header.symbol,
        pos2(rect.left() + 17.0, cy),
        1.0,
        colors.text,
    );

    let font = title_font(ui, 14.5);
    let mut name_box = Rect::from_min_max(pos2(name_x, cy - 20.0), pos2(name_end, cy + 1.0));
    if header.is_default && name_box.width() >= 82.0 {
        let badge = title_tag(ui, &mut name_box, name, &font, "默认", colors);
        ui.interact(badge, ui.id().with("default_agent_badge"), Sense::hover())
            .on_hover_text("此 Agent 在「添加节点」菜单中优先显示");
    }
    if text_line(ui, name_box, name, font, colors.text) && ui.rect_contains_pointer(name_box) {
        row.clone().on_hover_text(name);
    }
    let status = match (header.installed, header.version) {
        _ if matches!(header.symbol, Symbol::Server) => "直连模型，无需安装 CLI".into(),
        (true, Some(v)) => format!("已安装 · {v}"),
        (true, None) => "已安装".into(),
        (false, _) => "未检测到程序".into(),
    };
    let detail_box = Rect::from_min_max(pos2(name_x, cy + 1.0), pos2(name_end, cy + 21.0));
    text_line(
        ui,
        detail_box,
        &status,
        FontId::proportional(12.0),
        colors.muted,
    );
    row.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Label,
            true,
            format!(
                "{name}，{status}{}",
                if header.is_default { "，默认" } else { "" }
            ),
        )
    });
    if let Some(report) = header.balance {
        return balance_control(ui, quota_area, header.id.with("balance"), report, false);
    }
    quota_control(
        ui,
        quota_area,
        header.id.with("quota"),
        header.quota,
        false,
        colors,
    )
}

pub(crate) fn group(ui: &mut Ui, highlight_on_hover: bool, body: impl FnOnce(&mut Ui)) {
    let colors = Palette::from_visuals(ui.visuals());
    let mut frame = egui::Frame::new()
        .fill(colors.glass_well)
        .stroke(Stroke::new(1.0_f32, colors.glass_border))
        .corner_radius(14)
        .inner_margin(egui::Margin::symmetric(14, 0))
        .begin(ui);
    let content = &mut frame.content_ui;
    content.set_width(content.available_width());
    content.spacing_mut().item_spacing.y = 0.0;
    body(content);

    let bounds = frame.allocate_space(ui).rect;
    if highlight_on_hover && ui.rect_contains_pointer(bounds) {
        frame.frame.fill = colors.glass_well_hover;
    }
    frame.paint(ui);
}

pub(crate) fn default_agent_row(ui: &mut Ui, current: &str) -> bool {
    let colors = Palette::from_visuals(ui.visuals());
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 40.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            let clicked = button(ui, "设为默认", None, Tone::Normal).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("当前默认：{current}"))
                            .size(12.5)
                            .color(colors.muted),
                    )
                    .truncate(),
                );
            });
            clicked
        },
    )
    .inner
}

pub(crate) fn divider(ui: &mut Ui) {
    inset_divider(ui, 0.0);
}

pub(crate) fn inset_divider(ui: &mut Ui, left_inset: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    let border = Palette::from_visuals(ui.visuals()).glass_divider;
    let color = if left_inset > 0.0 {
        border.gamma_multiply(0.75)
    } else {
        border
    };
    ui.painter().hline(
        r.left() + left_inset..=r.right(),
        r.center().y,
        Stroke::new(1.0 / ui.ctx().pixels_per_point(), color),
    );
}

pub(crate) const ACCOUNT_ROW_HEIGHT: f32 = 56.0;
const ACCOUNT_BUTTON_WIDTH: f32 = 86.0;
pub(crate) const AGENT_TEXT_INSET: f32 = 46.0;

pub(crate) enum AccountAvatar<'a> {
    Picture(egui::TextureId),
    Initials(&'a str),
    Placeholder,
}

#[derive(Clone, Copy)]
pub(crate) enum AccountAction {
    Edit,
    Save,
    Switch,
    RestoreCli,
    Relogin,
    ConfirmSwitch,
    Login,
    Retry,
    RefreshQuota,
    CancelLogin,
    AskRemove,
    Keep,
    Remove,
}

fn active_account_badge(ui: &mut Ui, colors: Palette) {
    let (rect, response) = ui.allocate_exact_size(vec2(ACCOUNT_BUTTON_WIDTH, 28.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, "当前本机 CLI 账号"));
    let tint = if ui.visuals().dark_mode { 0.14 } else { 0.10 };
    let p = ui.painter();
    p.rect(
        rect,
        8,
        colors.accent.gamma_multiply(tint),
        Stroke::new(1.0_f32, colors.accent.gamma_multiply(0.28)),
        StrokeKind::Inside,
    );
    let label = p.layout_no_wrap("当前 CLI".into(), FontId::proportional(12.0), colors.accent);
    let start = rect.center().x - (label.size().x + 18.0) / 2.0;
    glyph(
        p,
        Symbol::Check,
        pos2(start + 6.0, rect.center().y),
        1.0,
        colors.accent,
    );
    p.galley(
        pos2(start + 18.0, rect.center().y - label.size().y / 2.0),
        label,
        colors.accent,
    );
}

pub(crate) struct AccountItem<'a> {
    pub title: &'a str,
    pub detail: &'a str,
    pub portrait: AccountAvatar<'a>,
    pub quota: Option<&'a QuotaReport>,
    pub balance: Option<&'a Report>,
    pub active: Option<bool>,
    pub action: Option<AccountAction>,
    pub editable: bool,
    pub removable: bool,
    pub confirming: bool,
    pub editing: Option<&'a mut String>,
}

pub(crate) fn account_item(ui: &mut Ui, item: AccountItem<'_>) -> Option<AccountAction> {
    account_row(ui, item, "编辑备注")
}

pub(crate) fn provider_item(
    ui: &mut Ui,
    provider: &crate::agents::Provider,
    active: Option<bool>,
    balance: Option<&Report>,
) -> Option<AccountAction> {
    ui.push_id(("api_account", &provider.id), |ui| {
        account_row(
            ui,
            AccountItem {
                title: &provider.name,
                detail: &provider.base_url,
                portrait: AccountAvatar::Initials(&provider.name),
                quota: None,
                balance,
                active,
                action: None,
                editable: true,
                removable: true,
                confirming: false,
                editing: None,
            },
            "编辑 API 账号",
        )
    })
    .inner
}

fn account_row(ui: &mut Ui, item: AccountItem<'_>, edit_label: &str) -> Option<AccountAction> {
    let AccountItem {
        title,
        detail,
        portrait,
        quota,
        balance,
        active,
        action,
        editable,
        removable,
        confirming,
        editing,
    } = item;
    let colors = Palette::from_visuals(ui.visuals());
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ACCOUNT_ROW_HEIGHT));
    let mut bounds = rect;
    let mut actions = ui.new_child(
        UiBuilder::new()
            .id_salt(if confirming { "confirm" } else { "actions" })
            .max_rect(rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let mut clicked = None;
    let current_cli = active == Some(true);
    if let Some(text) = editing {
        account_avatar(
            ui,
            rect.left_center() + vec2(15.0, 0.0),
            30.0,
            portrait,
            colors,
        );
        actions.spacing_mut().item_spacing.x = 8.0;
        let save = button(&mut actions, "保存", None, Tone::Primary).clicked();
        let cancel = button(&mut actions, "取消", None, Tone::Normal).clicked()
            || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let field = rect
            .with_min_x(rect.left() + AGENT_TEXT_INSET)
            .with_max_x(actions.min_rect().left() - 12.0);
        let mut editor = ui.new_child(
            UiBuilder::new()
                .max_rect(field)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let label = ui.id().with("remark_label");
        ui.interact(field, label, Sense::hover())
            .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, "账号备注"));
        let edit_id = ui.id().with("account_remark");
        let opening = ui.ctx().read_response(edit_id).is_none();
        let input = input(
            &mut editor,
            label,
            field.width(),
            TextEdit::singleline(text).id(edit_id),
            "输入账号备注",
        );
        // AccessKit needs the focused field to exist in this frame's widget tree.
        if opening && input.enabled() {
            input.request_focus();
        }
        return if cancel {
            Some(AccountAction::Keep)
        } else if save || (input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
            Some(AccountAction::Save)
        } else {
            None
        };
    } else if confirming {
        actions.spacing_mut().item_spacing.x = 8.0;
        let remove = if current_cli {
            "退出并移除"
        } else {
            "移除"
        };
        if button(&mut actions, remove, None, Tone::Destructive).clicked() {
            clicked = Some(AccountAction::Remove);
        }
        if button(&mut actions, "取消", None, Tone::Normal).clicked()
            || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            clicked = Some(AccountAction::Keep);
        }
    } else if active.is_some() || action.is_some() || editable || balance.is_some() {
        let narrow = balance.is_some() && rect.width() < 346.0;
        actions.spacing_mut().item_spacing.x = if narrow { 4.0 } else { 16.0 };
        let primary = action.or_else(|| (active == Some(false)).then_some(AccountAction::Switch));
        let label = match primary {
            Some(AccountAction::Switch) => Some("设为 CLI"),
            Some(AccountAction::RestoreCli) => Some("恢复 CLI"),
            Some(AccountAction::Relogin) => Some("切换账号"),
            Some(AccountAction::Login) => Some("登录"),
            Some(AccountAction::Retry) => Some("重试登录"),
            Some(AccountAction::CancelLogin) => Some("取消登录"),
            _ => None,
        };
        if let Some(label) = label {
            let r = sized_button(
                &mut actions,
                label,
                None,
                Tone::Normal,
                Some(ACCOUNT_BUTTON_WIDTH),
            );
            r.widget_info(|| {
                WidgetInfo::labeled(WidgetType::Button, true, format!("{label} {title}"))
            });
            if r.clicked() {
                clicked = primary;
            }
        } else if current_cli {
            active_account_badge(&mut actions, colors);
        }
        if let Some(report) = balance {
            let limit = if narrow && editable {
                (actions.available_width() - AGENT_TEXT_INSET - 68.0).max(48.0)
            } else {
                106.0
            };
            let width = balance_width(ui, report).min(limit);
            let (_, amount) = actions.allocate_space(vec2(width, QUOTA_SIZE));
            if balance_control(&actions, amount, ui.id().with("balance"), report, false) {
                clicked = Some(AccountAction::RefreshQuota);
            }
        } else if quota.is_some() || rect.width() >= 346.0 {
            let (_, ring) = actions.allocate_space(vec2(QUOTA_SIZE, QUOTA_SIZE));
            if quota_control(&actions, ring, ui.id().with("quota"), quota, true, colors) {
                clicked = Some(AccountAction::RefreshQuota);
            }
        }
        if editable {
            let remove = if current_cli {
                "移除并退出 CLI"
            } else {
                "移除账号"
            };
            actions.spacing_mut().item_spacing.x = 4.0;
            // The CLI switch and amount stay visible even when the two row
            // actions no longer fit side by side.
            let stack = (narrow && removable).then(|| actions.allocate_space(vec2(26.0, 52.0)).1);
            for (symbol, label, command) in [
                (Symbol::Close, remove, AccountAction::AskRemove),
                (Symbol::Edit, edit_label, AccountAction::Edit),
            ] {
                if !removable && matches!(command, AccountAction::AskRemove) {
                    continue;
                }
                let (face, r) = if let Some(stack) = stack {
                    let edit = matches!(symbol, Symbol::Edit);
                    let y = if edit { -13.0 } else { 13.0 };
                    let face =
                        Rect::from_center_size(stack.center() + vec2(0.0, y), vec2(26.0, 26.0));
                    (
                        face,
                        actions.interact(face, actions.id().with(edit), Sense::click()),
                    )
                } else {
                    actions.allocate_exact_size(vec2(28.0, 28.0), Sense::click())
                };
                let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
                r.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, true, format!("{label} {title}"))
                });
                let show = ui.rect_contains_pointer(rect) || r.has_focus();
                let alpha = ui
                    .ctx()
                    .animate_bool_with_time(r.id.with("visible"), show, 0.14);
                let ink = if r.hovered() && matches!(symbol, Symbol::Close) {
                    ui.painter()
                        .rect_filled(face, 7, colors.destructive.gamma_multiply(0.14));
                    colors.destructive
                } else if r.hovered() {
                    colors.accent
                } else {
                    colors.secondary
                };
                colors.interaction(ui.painter(), &r, face, 7, true);
                glyph(
                    ui.painter(),
                    symbol,
                    face.center(),
                    1.0,
                    ink.gamma_multiply(alpha),
                );
                left_tooltip(ui, &r, 102.0, |ui| {
                    ui.label(label);
                });
                if r.clicked() {
                    clicked = Some(command);
                }
            }
        }
    }
    if confirming || active.is_some() || action.is_some() || editable || balance.is_some() {
        bounds.set_right(actions.min_rect().left() - 8.0);
    }
    let response = ui.interact(
        bounds.with_min_x(bounds.left() + AGENT_TEXT_INSET),
        ui.id().with("account_status"),
        Sense::hover(),
    );
    account_identity(ui, bounds, portrait, title, detail, &response);
    clicked
}

fn account_identity(
    ui: &Ui,
    mut bounds: Rect,
    portrait: AccountAvatar<'_>,
    title: &str,
    detail: &str,
    response: &Response,
) {
    let colors = Palette::from_visuals(ui.visuals());
    let avatar = pos2(bounds.left() + 15.0, bounds.center().y);
    account_avatar(ui, avatar, 30.0, portrait, colors);
    bounds.set_left(bounds.left() + AGENT_TEXT_INSET);
    let mut primary = bounds;
    let mut elided = false;
    if !detail.is_empty() {
        primary.set_top(bounds.center().y - 19.0);
        primary.set_bottom(bounds.center().y + 1.0);
        let mut secondary = bounds;
        secondary.set_top(bounds.center().y + 1.0);
        secondary.set_bottom(bounds.center().y + 19.0);
        elided = text_line(
            ui,
            secondary,
            detail,
            FontId::proportional(12.0),
            colors.muted,
        );
    }
    let font = title_font(ui, 14.0);
    elided |= text_line(ui, primary, title, font, colors.text);
    let info = format!("{title}，{detail}");
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &info));
    if elided {
        response.clone().on_hover_text(info);
    }
}

pub(crate) fn account_avatar(
    ui: &Ui,
    avatar: Pos2,
    diameter: f32,
    portrait: AccountAvatar<'_>,
    colors: Palette,
) {
    let p = ui.painter();
    let radius = diameter * 0.5;
    p.circle_filled(
        avatar,
        radius,
        colors.surface.lerp_to_gamma(colors.text, 0.08),
    );
    match portrait {
        AccountAvatar::Picture(texture) => {
            let rect = Rect::from_center_size(avatar, vec2(diameter, diameter));
            egui::Image::new((texture, rect.size()))
                .corner_radius(radius)
                .paint_at(ui, rect);
        }
        AccountAvatar::Initials(name) => {
            let local = name.split('@').next().unwrap_or(name).trim();
            let mut words = local.split([' ', '.', '_', '-']).filter(|s| !s.is_empty());
            let first = words.next().unwrap_or(local);
            let letters: String = match words.next() {
                Some(second) => first
                    .chars()
                    .take(1)
                    .chain(second.chars().take(1))
                    .collect(),
                None => first.chars().take(2).collect(),
            };
            p.text(
                avatar,
                Align2::CENTER_CENTER,
                letters.to_uppercase(),
                title_font(ui, (diameter * 0.4).max(9.0)),
                colors.secondary,
            );
        }
        AccountAvatar::Placeholder => glyph(
            p,
            Symbol::Account,
            avatar,
            (diameter / 24.0).min(1.0),
            colors.secondary,
        ),
    }
}

pub(crate) fn form_row(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui, Id)) {
    let colors = Palette::from_visuals(ui.visuals());
    let stacked = ui.available_width() < 346.0;
    let (r, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), if stacked { 69.0 } else { 52.0 }),
        Sense::hover(),
    );
    let (name, field) = if stacked {
        (
            Rect::from_min_max(r.min + vec2(0.0, 4.0), pos2(r.right(), r.top() + 26.0)),
            Rect::from_min_max(r.min + vec2(0.0, 25.0), r.max - vec2(0.0, 5.0)),
        )
    } else {
        (
            Rect::from_min_max(r.min, pos2(r.left() + 92.0, r.bottom())),
            Rect::from_min_max(r.min + vec2(100.0, 0.0), r.max),
        )
    };
    let mut label_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(name)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let label_id = label_ui
        .label(RichText::new(label).size(14.0).color(colors.text))
        .id;
    let mut field_ui = ui.new_child(
        UiBuilder::new()
            .id_salt(("field", label))
            .max_rect(field)
            .layout(Layout::left_to_right(Align::Center)),
    );
    content(&mut field_ui, label_id);
}

pub(crate) fn combo_arrows(ui: &Ui, center: Pos2, ink: Color32) {
    for y in [-1.0, 1.0] {
        let points =
            [(-3.0, 1.6 * y), (0.0, 4.3 * y), (3.0, 1.6 * y)].map(|(x, y)| center + vec2(x, y));
        ui.painter()
            .add(Shape::line(points.to_vec(), Stroke::new(1.3_f32, ink)));
    }
}

pub(crate) fn model_selector(ui: &mut Ui, label: Id, current: &str) -> Response {
    let colors = Palette::from_visuals(ui.visuals());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 29.0), Sense::click());
    let (text, ink) = if current.is_empty() {
        ("选择模型或输入 ID", colors.muted)
    } else {
        (current, colors.text)
    };
    response.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, ui.is_enabled(), text));
    let open = ui.memory(|m| m.is_popup_open(response.id.with("choices")));
    let fill = if open || response.hovered() || response.has_focus() {
        colors.glass_well_hover
    } else {
        colors.glass_recessed
    };
    ui.painter().rect(
        rect,
        8,
        fill,
        Stroke::new(1.0_f32, colors.glass_border),
        StrokeKind::Inside,
    );
    combo_arrows(ui, rect.right_center() - vec2(14.0, 0.0), colors.secondary);
    let area = rect
        .with_min_x(rect.left() + 9.0)
        .with_max_x(rect.right() - 28.0);
    let clipped = text_line(ui, area, text, FontId::proportional(13.0), ink);
    let response = response
        .labelled_by(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if clipped {
        response.on_hover_text(text)
    } else {
        response
    }
}

pub(crate) fn input(
    ui: &mut Ui,
    label: Id,
    width: f32,
    edit: TextEdit<'_>,
    hint: &str,
) -> Response {
    let colors = Palette::from_visuals(ui.visuals());
    let bg = ui.painter().add(Shape::Noop);
    let padding = egui::Margin::symmetric(9, 0);
    let edit = edit
        .frame(false)
        .font(FontId::proportional(13.0))
        .margin(padding)
        .desired_width(width)
        .min_size(vec2(0.0, 29.0))
        .vertical_align(Align::Center)
        .text_color(colors.text)
        .hint_text(RichText::new(hint).size(13.0).color(colors.muted));
    let r = ui.add_sized(vec2(width, 29.0), edit).labelled_by(label);
    let fill = if r.has_focus() || r.hovered() {
        colors.glass_well_hover
    } else {
        colors.glass_recessed
    };
    ui.painter().set(
        bg,
        egui::epaint::RectShape::new(
            r.rect + padding,
            8,
            fill,
            Stroke::new(1.0_f32, colors.glass_border),
            StrokeKind::Inside,
        ),
    );
    r
}

pub(crate) fn item(
    ui: &mut Ui,
    icon: Symbol,
    title: &str,
    detail: &str,
    action: Option<(&str, Tone)>,
) -> bool {
    let colors = Palette::from_visuals(ui.visuals());
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::hover());
    response
        .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, format!("{title}，{detail}")));
    if action.is_none() {
        response.on_hover_text(detail);
    }
    let mut end = r.right();
    let mut clicked = false;
    if let Some((label, tone)) = action {
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(r)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let button = button(&mut right, label, None, tone);
        button.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, true, format!("{label} {title}"))
        });
        end = button.rect.left() - 10.0;
        clicked = button.clicked();
    }
    let mark = Rect::from_center_size(pos2(r.left() + 17.0, r.center().y), vec2(34.0, 34.0));
    badge(ui, icon, mark, colors);
    let x = mark.right() + 12.0;
    text_line(
        ui,
        Rect::from_min_max(pos2(x, r.top() + 9.0), pos2(end, r.center().y + 1.0)),
        title,
        title_font(ui, 14.5),
        colors.text,
    );
    text_line(
        ui,
        Rect::from_min_max(pos2(x, r.center().y + 1.0), pos2(end, r.bottom() - 8.0)),
        detail,
        FontId::proportional(12.5),
        colors.muted,
    );
    clicked
}
