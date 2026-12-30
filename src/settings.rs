pub(crate) mod accounts;
pub(crate) mod controls;
pub(crate) mod segmented;

use segmented::segmented;

use crate::{
    agent_settings::{Page, State},
    agents::{Agent, Settings},
    glass,
    logo::SidebarLogo,
    theme::{title_font, Palette},
};
use eframe::egui::{
    self, vec2, Align2, Color32, FontId, Id, Painter, Rect, RichText, Sense, Stroke, StrokeKind,
    ThemePreference, Ui, WidgetInfo, WidgetType,
};

const PANEL_RADIUS: u8 = 22;

fn panel_rect(window: Rect) -> Rect {
    let size = vec2(
        (window.width() - 40.0).clamp(320.0, 720.0),
        (window.height() - 48.0).clamp(320.0, 620.0),
    )
    .min(window.size());
    Rect::from_center_size(window.center(), size)
}

pub fn show(
    parent: &Ui,
    sidebar: Rect,
    opening: bool,
    glass: Option<&glass::Glass>,
    clear_glass: &mut bool,
    logo: &mut SidebarLogo,
    state: &mut State,
    agents: &mut Settings,
    busy: &[(Agent, Option<uuid::Uuid>)],
) -> bool {
    let ctx = parent.ctx();
    let panel = panel_rect(parent.max_rect());
    let page_key = Id::new("gmcanvas_settings_page");
    let saved = ctx.data_mut(|d| d.get_persisted::<Page>(page_key));
    let mut page = state.page.or(saved).unwrap_or_else(|| {
        if ctx.data_mut(|d| {
            d.get_persisted(Id::new("gmcanvas_settings_about"))
                .unwrap_or(false)
        }) {
            Page::About
        } else {
            Page::Appearance
        }
    });
    let tabs = Id::new("gmcanvas_settings_tabs");
    if opening {
        state.dismiss_row_actions();
        ctx.memory_mut(|m| {
            m.close_popup();
            m.request_focus(tabs.with(page.title()));
        });
    }
    let popup_open = ctx.memory(|m| m.any_popup_open());
    if !opening
        && !popup_open
        && ctx.input(|i| {
            i.pointer.primary_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !panel.contains(p) && !sidebar.contains(p))
        })
    {
        return false;
    }

    let closed = egui::Area::new(Id::new("gmcanvas_settings_panel"))
        .order(egui::Order::Foreground)
        .fixed_pos(panel.min)
        .default_size(panel.size())
        .constrain(false)
        .movable(false)
        .fade_in(false)
        .sense(Sense::click_and_drag() - Sense::focusable_noninteractive())
        .show(ctx, |ui| {
            ui.set_min_size(panel.size());
            ui.set_max_size(panel.size());
            let panel = Rect::from_min_size(ui.min_rect().min, panel.size());
            let colors = Palette::from_visuals(ui.visuals());
            glass::surface(ui, panel, PANEL_RADIUS, glass);

            let header = panel.with_max_y(panel.top() + 62.0);
            if header.width() >= 480.0 {
                ui.painter().text(
                    header.left_center() + vec2(20.0, 0.0),
                    Align2::LEFT_CENTER,
                    "设置",
                    title_font(ui, 15.0),
                    colors.text,
                );
            }
            let choices = [Page::Appearance, Page::Agents, Page::Plugins, Page::About]
                .map(|p| (p, p.title()));
            let track = Rect::from_center_size(
                header.center(),
                vec2((header.width() - 112.0).clamp(4.0, 296.0), 38.0),
            );
            page = segmented(ui, tabs, track, &choices, page, colors, glass);
            if saved != Some(page) {
                ctx.memory_mut(|m| m.close_popup());
                state.dismiss_row_actions();
            }
            let close_rect =
                Rect::from_center_size(header.right_center() - vec2(34.0, 0.0), vec2(28.0, 28.0));
            let mut close_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("settings_close")
                    .max_rect(close_rect),
            );
            let close =
                controls::icon_button(&mut close_ui, controls::Symbol::Close, "关闭设置", 14)
                    .on_hover_text("关闭设置 (Esc)")
                    .clicked();
            let body = panel.with_min_y(header.bottom() + 1.0 / ctx.pixels_per_point());
            let mut body_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("settings_body")
                    .max_rect(body),
            );
            body_ui.set_clip_rect(body.intersect(ui.clip_rect()));
            body_ui.spacing_mut().scroll.bar_outer_margin = 6.0;
            let scroll_bar = body
                .with_min_y(body.top() + 8.0)
                .with_max_y(body.bottom() - f32::from(PANEL_RADIUS));
            let scroll = egui::ScrollArea::vertical()
                .id_salt((page.title(), page == Page::Agents && state.editing_api()))
                .auto_shrink([false; 2])
                .scroll_bar_rect(scroll_bar)
                .show(&mut body_ui, |ui| {
                    egui::Frame::NONE
                        .inner_margin(egui::Margin {
                            left: 20,
                            right: 20,
                            top: 14,
                            bottom: 20,
                        })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            match page {
                                Page::Appearance => appearance(ui, clear_glass, colors, glass),
                                Page::Agents => {
                                    state.agents(ui, agents, opening || saved != Some(page), busy)
                                }
                                Page::Plugins => state.plugins(ui, agents),
                                Page::About => about_page(ui, logo, colors),
                            }
                        });
                });
            let edge = (scroll.state.offset.y / 14.0).clamp(0.0, 1.0);
            let px = 1.0 / ctx.pixels_per_point();
            ui.painter().hline(
                header.x_range(),
                header.bottom(),
                Stroke::new(px, colors.glass_divider.gamma_multiply(0.28 + 0.72 * edge)),
            );
            if edge > 0.01 {
                let shadow = body.with_max_y((body.top() + 10.0).min(body.bottom()));
                let opacity = if ui.visuals().dark_mode { 0.32 } else { 0.09 };
                let shade = Color32::from_black_alpha((255.0 * opacity * edge).round() as u8);
                let mut mesh = egui::Mesh::default();
                mesh.colored_vertex(shadow.left_top(), shade);
                mesh.colored_vertex(shadow.right_top(), shade);
                mesh.colored_vertex(shadow.right_bottom(), Color32::TRANSPARENT);
                mesh.colored_vertex(shadow.left_bottom(), Color32::TRANSPARENT);
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                ui.painter()
                    .with_clip_rect(body.intersect(ui.clip_rect()))
                    .add(mesh);
            }
            close
        })
        .inner;
    state.page = Some(page);
    if saved != Some(page) {
        ctx.data_mut(|d| d.insert_persisted(page_key, page));
    }
    let close_key = !popup_open
        && ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                || i.consume_key(egui::Modifiers::COMMAND, egui::Key::W)
        });
    !closed && !close_key
}
fn appearance(ui: &mut Ui, clear_glass: &mut bool, colors: Palette, glass: Option<&glass::Glass>) {
    ui.label(
        RichText::new("主题")
            .font(title_font(ui, 16.0))
            .color(colors.text),
    );
    ui.add_space(5.0);
    let current = ui.ctx().options(|o| o.theme_preference);
    let gap = 10.0;
    let width = (ui.available_width() - 2.0 * gap) / 3.0;
    let preview_width = (width - 20.0).clamp(1.0, 164.0);
    let preview_size = vec2(preview_width, preview_width * 10.0 / 16.0);
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), preview_size.y + 44.0));
    for (index, (mode, label)) in [
        (ThemePreference::System, "跟随系统"),
        (ThemePreference::Light, "浅色"),
        (ThemePreference::Dark, "深色"),
    ]
    .into_iter()
    .enumerate()
    {
        let rect = Rect::from_min_size(
            row.min + vec2(index as f32 * (width + gap), 0.0),
            vec2(width, row.height()),
        );
        let button = ui.interact(rect, ui.id().with(("theme_option", index)), Sense::click());
        let selected = mode == current;
        button.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, selected, label));
        let p = ui.painter();
        p.rect(
            rect,
            14,
            if button.hovered() {
                colors.glass_well_hover
            } else {
                colors.glass_well
            },
            Stroke::new(1.0_f32, colors.glass_border),
            StrokeKind::Inside,
        );
        if selected {
            p.rect_filled(rect, 14, colors.selection);
        }
        colors.interaction(p, &button, rect, 14, true);
        let preview = Rect::from_center_size(
            rect.center_top() + vec2(0.0, 10.0 + preview_size.y / 2.0),
            preview_size,
        );
        window_preview(p, preview, mode);
        p.text(
            rect.center_bottom() - vec2(0.0, 17.0),
            Align2::CENTER_CENTER,
            label,
            if selected {
                title_font(ui, 13.0)
            } else {
                FontId::proportional(13.0)
            },
            if selected {
                colors.text
            } else {
                colors.secondary
            },
        );
        if selected {
            let center = rect.right_bottom() - vec2(14.0, 17.0);
            p.circle_filled(center, 6.0, colors.text);
            p.add(egui::Shape::line(
                vec![
                    center + vec2(-3.0, 0.0),
                    center + vec2(-0.9, 2.0),
                    center + vec2(3.0, -2.0),
                ],
                Stroke::new(1.25_f32, colors.surface),
            ));
        }
        if button
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            ui.ctx().set_theme(mode);
        }
    }

    let Some(glass) = glass else {
        return;
    };
    ui.add_space(17.0);
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 74.0));
    ui.painter().rect(
        row,
        14,
        colors.glass_well,
        Stroke::new(1.0_f32, colors.glass_border),
        StrokeKind::Inside,
    );
    let labels = Rect::from_min_max(
        row.min + vec2(16.0, 14.0),
        row.right_bottom() - vec2(163.0, 9.0),
    );
    ui.scope_builder(egui::UiBuilder::new().max_rect(labels), |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new("玻璃效果")
                .font(title_font(ui, 15.0))
                .color(colors.text),
        );
        ui.label(
            RichText::new("侧栏、设置面板与画布工具栏")
                .size(12.0)
                .color(colors.muted),
        );
    });
    let selector = Rect::from_center_size(row.right_center() - vec2(82.0, 0.0), vec2(136.0, 34.0));
    *clear_glass = segmented(
        ui,
        ui.id().with("glass_effect"),
        selector,
        &[(false, "柔和"), (true, "通透")],
        *clear_glass,
        colors,
        Some(glass),
    );
}

fn window_preview(p: &Painter, rect: Rect, mode: ThemePreference) {
    let paint = |clip: Rect, dark: bool| {
        let p = p.with_clip_rect(clip.intersect(p.clip_rect()));
        let (desktop, sidebar, content, line) = if dark {
            (
                Color32::from_rgb(68, 84, 110),
                Color32::from_gray(61),
                Color32::from_gray(41),
                Color32::from_gray(96),
            )
        } else {
            (
                Color32::from_rgb(174, 196, 222),
                Color32::from_gray(229),
                Color32::from_gray(251),
                Color32::from_gray(183),
            )
        };
        p.rect_filled(rect, 7, desktop);
        let win = rect.shrink2(rect.size() * 0.12);
        p.rect_filled(win, 4, sidebar);
        let doc = Rect::from_min_max(win.min + vec2(win.width() * 0.30, 0.0), win.max);
        p.rect_filled(
            doc,
            egui::CornerRadius {
                nw: 0,
                sw: 0,
                ne: 4,
                se: 4,
            },
            content,
        );
        for (y, length) in [(0.30, 0.56), (0.48, 0.36)] {
            let start = doc.min + vec2(doc.width() * 0.15, doc.height() * y);
            p.rect_filled(
                Rect::from_min_size(start, vec2(doc.width() * length, 2.0)),
                1,
                line,
            );
        }
    };
    match mode {
        ThemePreference::System => {
            paint(Rect::from_min_max(rect.min, rect.center_bottom()), false);
            paint(Rect::from_min_max(rect.center_top(), rect.max), true);
        }
        ThemePreference::Light => paint(rect, false),
        ThemePreference::Dark => paint(rect, true),
    }
}

fn about_page(ui: &mut Ui, logo: &mut SidebarLogo, colors: Palette) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        let side = 52.0;
        let texture = logo.texture_at_size(ui.ctx(), side);
        ui.add(egui::Image::new((texture, vec2(side, side))).tint(colors.text));
        ui.label(
            RichText::new("GMCanvas")
                .font(title_font(ui, 22.0))
                .color(colors.text),
        );
        ui.label(
            RichText::new(concat!("版本 ", env!("CARGO_PKG_VERSION")))
                .size(13.0)
                .color(colors.secondary),
        );
        ui.add_space(12.0);
        ui.label(
            RichText::new("本地无限画布")
                .size(14.0)
                .color(colors.secondary),
        );
    });
}
