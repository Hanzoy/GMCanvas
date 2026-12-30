use crate::{
    home, logo,
    theme::{self, project_folder, Palette},
};
use eframe::egui::{
    self, emath::GuiRounding, pos2, vec2, Align, Align2, Color32, FontId, Painter, Rect, Response,
    Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, WidgetType,
};
use std::path::{Path, PathBuf};

const ROW_RADIUS: u8 = 8;
const SIDEBAR_WIDTH: f32 = 204.0;
pub(crate) const HEADER_HEIGHT: f32 = 54.0;

pub struct Layout {
    pub board: Rect,
    pub content: Rect,
    pub sidebar: Rect,
    collapsed: bool,
    collapse_id: egui::Id,
}

impl Layout {
    pub(crate) fn set_sidebar(&self, ui: &Ui, expanded: bool) {
        ui.data_mut(|d| d.insert_persisted(self.collapse_id, !expanded));
        ui.ctx().request_repaint();
    }
}

pub struct SidebarAction {
    pub project: Option<PathBuf>,
    pub reordered: bool,
    pub settings: bool,
}

fn sidebar_shortcut() -> egui::KeyboardShortcut {
    let modifiers = if cfg!(target_os = "macos") {
        egui::Modifiers::CTRL | egui::Modifiers::COMMAND
    } else {
        egui::Modifiers::CTRL | egui::Modifiers::ALT
    };
    egui::KeyboardShortcut::new(modifiers, egui::Key::S)
}

pub fn layout(ui: &Ui) -> Layout {
    let window = ui.max_rect();
    let narrow = window.width() < 780.0;
    let collapse_id = ui.id().with(if narrow {
        "narrow_sidebar_collapsed"
    } else {
        "sidebar_hidden"
    });
    let mut collapsed = ui.data_mut(|d| d.get_persisted::<bool>(collapse_id).unwrap_or(narrow));
    if ui.input_mut(|i| i.consume_shortcut(&sidebar_shortcut())) {
        collapsed = !collapsed;
        ui.data_mut(|d| d.insert_persisted(collapse_id, collapsed));
    }
    let mut sidebar = window.shrink(6.0);
    // Only the overlay animates. Page layout always clears the expanded sidebar.
    let content = window.with_min_x(sidebar.left() + SIDEBAR_WIDTH);
    let target_width = if collapsed { 56.0 } else { SIDEBAR_WIDTH };
    let width = if ui.style().animation_time > 0.0 {
        ui.ctx()
            .animate_value_with_time(ui.id().with("sidebar_width_anim"), target_width, 0.18)
    } else {
        target_width
    };
    sidebar.set_width(width);
    Layout {
        board: window,
        content,
        sidebar,
        collapsed,
        collapse_id,
    }
}

pub fn workspace(
    ui: &mut Ui,
    layout: &Layout,
    glass: Option<&crate::glass::Glass>,
    logo: egui::TextureId,
    project: &mut Option<PathBuf>,
    projects: &mut [PathBuf],
    settings_open: bool,
) -> SidebarAction {
    let window = ui.max_rect();
    let colors = Palette::from_visuals(ui.visuals());
    let header = window.with_max_y(window.top() + HEADER_HEIGHT);
    let top = if ui.visuals().dark_mode {
        Color32::from_black_alpha(90)
    } else {
        colors.app.gamma_multiply(190.0 / 255.0)
    };
    let mut fade = egui::Mesh::default();
    fade.colored_vertex(header.left_top(), top);
    fade.colored_vertex(header.right_top(), top);
    fade.colored_vertex(header.right_bottom(), Color32::TRANSPARENT);
    fade.colored_vertex(header.left_bottom(), Color32::TRANSPARENT);
    fade.add_triangle(0, 1, 2);
    fade.add_triangle(0, 2, 3);
    ui.painter().add(Shape::mesh(fade));

    let title_inset = (layout.content.left() - window.left() + 12.0).min(header.width() * 0.45);
    let title = header.shrink2(vec2(title_inset, 0.0));
    if let Some(root) = project.as_deref() {
        let name = root
            .file_name()
            .unwrap_or(root.as_os_str())
            .to_string_lossy();
        let mut name_rect = title;
        name_rect.set_top(header.top() + 5.0);
        name_rect.set_bottom(header.center().y + 5.0);
        content_label(
            ui,
            name_rect,
            name.as_ref(),
            theme::title_font(ui, 17.0),
            colors.text,
        );
        let mut subtitle = title;
        subtitle.set_top(name_rect.bottom());
        subtitle.set_bottom(header.bottom() - 4.0);
        content_label(
            ui,
            subtitle,
            "画布",
            FontId::proportional(12.0),
            colors.secondary,
        );
    } else {
        content_label(
            ui,
            title.translate(vec2(0.0, home::TOP_OFFSET + 12.0)),
            "主页",
            theme::title_font(ui, 21.0),
            colors.text,
        );
    }

    let surface = layout.sidebar;
    let label_alpha = ((surface.width() - 96.0) / 72.0).clamp(0.0, 1.0);
    let group_id = ui.id().with("sidebar_project_group");
    egui::Area::new(ui.id().with("sidebar_overlay"))
        .order(if settings_open {
            egui::Order::Middle
        } else {
            egui::Order::Foreground
        })
        .fixed_pos(surface.min)
        .default_size(surface.size())
        .constrain(false)
        .movable(false)
        .fade_in(false)
        .sense(Sense::click_and_drag() - Sense::focusable_noninteractive())
        .show(ui.ctx(), |ui| {
            // The full material is a hit target, including the space between controls.
            ui.set_width(surface.width());
            ui.set_height(surface.height());
            crate::glass::surface(ui, surface, 15, glass);
            let inner = surface.shrink2(vec2(8.0, 7.0));
            let toggle = Rect::from_center_size(inner.min + vec2(20.0, 16.0), vec2(32.0, 32.0));
            sidebar_toggle(ui, toggle, layout, colors);
            let home_row = Rect::from_min_size(
                pos2(inner.left(), toggle.bottom() + 4.0),
                vec2(inner.width(), 40.0),
            );
            let mut project_action = (None, false);
            let on_home = project.is_none();
            let response = ui.interact(
                home_row,
                ui.id().with("home"),
                if on_home {
                    Sense::hover()
                } else {
                    Sense::click()
                },
            );
            response.widget_info(|| {
                WidgetInfo::selected(WidgetType::SelectableLabel, true, on_home, "回到主页")
            });
            if !on_home && response.clicked() {
                *project = None;
                ui.ctx().request_repaint();
            }
            nav_background(ui.painter(), &response, project.is_none(), colors);
            let center = home_row.left_center() + vec2(20.0, 0.0);
            let scale = ui.painter().pixels_per_point();
            let side = (logo::SIZE * scale).round() / scale;
            let start = (center - vec2(side, side) * 0.5).round_to_pixels(scale);
            ui.painter().image(
                logo,
                Rect::from_min_size(start, vec2(side, side)),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                colors.text,
            );
            if label_alpha > 0.02 {
                ui.painter_at(home_row).text(
                    pos2(center.x + 23.0, center.y),
                    Align2::LEFT_CENTER,
                    "GMCanvas",
                    if project.is_none() {
                        theme::title_font(ui, 16.0)
                    } else {
                        FontId::proportional(16.0)
                    },
                    colors.text.gamma_multiply(label_alpha),
                );
            }
            if project.is_some() {
                response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("回到主页");
            }

            let settings =
                Rect::from_min_max(inner.left_bottom() - vec2(0.0, 38.0), inner.right_bottom());
            let group = Rect::from_min_size(
                home_row.left_bottom() + vec2(0.0, 12.0),
                vec2(inner.width(), 26.0),
            );
            if !projects.is_empty() && project_group(ui, group, group_id, label_alpha, colors) {
                let list = Rect::from_min_max(
                    group.left_bottom() + vec2(0.0, 2.0),
                    pos2(inner.right(), settings.top() - 8.0),
                );
                project_action =
                    project_shortcuts(ui, list, label_alpha, projects, project.as_deref(), colors);
            }
            SidebarAction {
                project: project_action.0,
                reordered: project_action.1,
                settings: settings_button(ui, settings, label_alpha, settings_open, colors),
            }
        })
        .inner
}

fn sidebar_toggle(ui: &Ui, rect: Rect, layout: &Layout, colors: Palette) {
    let label = if layout.collapsed {
        "展开侧栏"
    } else {
        "收起侧栏"
    };
    let button = ui.interact(rect, ui.id().with("toggle_sidebar"), Sense::click());
    button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    nav_background(ui.painter(), &button, false, colors);
    let icon = Rect::from_center_size(rect.center(), vec2(17.0, 14.0));
    let pen = Stroke::new(1.4_f32, colors.secondary);
    ui.painter().rect_stroke(icon, 3, pen, StrokeKind::Inside);
    ui.painter().vline(
        icon.left() + 6.0,
        icon.top() + 1.0..=icon.bottom() - 1.0,
        pen,
    );
    let hint = format!("{label}  {}", ui.ctx().format_shortcut(&sidebar_shortcut()));
    if button
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint)
        .clicked()
    {
        layout.set_sidebar(ui, layout.collapsed);
    }
}

fn project_group(ui: &Ui, rect: Rect, id: egui::Id, label_alpha: f32, colors: Palette) -> bool {
    let mut expanded = ui.data_mut(|d| d.get_persisted::<bool>(id).unwrap_or(true));
    let button = ui.interact(rect, id, Sense::click());
    if button.clicked() {
        expanded = !expanded;
        ui.data_mut(|d| d.insert_persisted(id, expanded));
    }
    let label = if expanded {
        "折叠项目"
    } else {
        "展开项目"
    };
    button.widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, true, label));
    nav_background(ui.painter(), &button, false, colors);
    if label_alpha > 0.02 {
        ui.painter_at(rect).text(
            rect.left_center() + vec2(9.0, 0.0),
            Align2::LEFT_CENTER,
            "项目",
            FontId::proportional(12.0),
            colors.secondary.gamma_multiply(label_alpha),
        );
    }
    let center = rect
        .center()
        .lerp(rect.right_center() - vec2(13.0, 0.0), label_alpha);
    let points = if expanded {
        [vec2(-3.5, -1.75), vec2(0.0, 1.75), vec2(3.5, -1.75)]
    } else {
        [vec2(-1.75, -3.5), vec2(1.75, 0.0), vec2(-1.75, 3.5)]
    };
    ui.painter().add(Shape::line(
        points.into_iter().map(|offset| center + offset).collect(),
        Stroke::new(1.4_f32, colors.secondary),
    ));
    button.on_hover_text(label);
    expanded
}

fn content_label(ui: &mut Ui, rect: Rect, text: &str, font: FontId, ink: Color32) {
    let mut line = ui.new_child(UiBuilder::new().max_rect(rect).layout(
        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
    ));
    line.set_clip_rect(rect);
    line.add(
        egui::Label::new(egui::RichText::new(text).font(font).color(ink))
            .halign(Align::Center)
            .selectable(false)
            .truncate(),
    );
}

fn nav_background(p: &Painter, button: &Response, selected: bool, colors: Palette) {
    if selected {
        p.rect_filled(button.rect, ROW_RADIUS, colors.selection);
    }
    colors.interaction(p, button, button.rect, ROW_RADIUS, selected);
}

fn project_shortcuts(
    ui: &mut Ui,
    bounds: Rect,
    label_alpha: f32,
    projects: &mut [PathBuf],
    active: Option<&Path>,
    colors: Palette,
) -> (Option<PathBuf>, bool) {
    struct DraggedShortcut(PathBuf);
    const ROW_HEIGHT: f32 = 36.0;

    let mut rail = ui.new_child(
        UiBuilder::new()
            .id_salt("project_shortcuts")
            .max_rect(bounds),
    );
    rail.set_clip_rect(bounds);
    rail.spacing_mut().item_spacing.y = 3.0;
    let mut picked = None;
    let mut reorder = None;
    egui::ScrollArea::vertical().show_rows(&mut rail, ROW_HEIGHT, projects.len(), |ui, rows| {
        let spacing = ui.spacing().item_spacing.y;
        let stride = ROW_HEIGHT + spacing;
        let list_top = ui.max_rect().top() - rows.start as f32 * stride;
        for index in rows {
            let root = &projects[index];
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW_HEIGHT));
            let button = ui.interact(rect, ui.id().with(root), Sense::click_and_drag());
            if button.drag_started_by(egui::PointerButton::Primary) {
                button.dnd_set_drag_payload(DraggedShortcut(root.clone()));
            }
            let name = root
                .file_name()
                .unwrap_or(root.as_os_str())
                .to_string_lossy();
            let selected = active == Some(root.as_path());
            button.widget_info(|| {
                WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, &name)
            });
            nav_background(ui.painter(), &button, selected, colors);
            let center = rect.left_center() + vec2(20.0, 0.0);
            let icon_ink = if selected {
                colors.text
            } else {
                colors.secondary
            };
            project_folder(ui.painter(), center, 0.68, icon_ink);
            if label_alpha > 0.02 {
                let width = rect.width() - 45.0;
                let mut job = egui::text::LayoutJob::simple_singleline(
                    name.to_string(),
                    if selected {
                        theme::title_font(ui, 14.0)
                    } else {
                        FontId::proportional(14.0)
                    },
                    icon_ink.gamma_multiply(label_alpha),
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(width);
                let text = ui.painter().layout_job(job);
                ui.painter().galley(
                    pos2(rect.left() + 39.0, center.y - text.size().y * 0.5),
                    text,
                    colors.text,
                );
            }
            let menu_id = button.id.with("sort_menu");
            let keyboard_open = button.has_focus()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::F10));
            if button.secondary_clicked() || keyboard_open {
                ui.memory_mut(|m| m.open_popup(menu_id));
            }
            let change = egui::popup_above_or_below_widget(
                ui,
                menu_id,
                &button,
                egui::AboveOrBelow::Below,
                egui::PopupCloseBehavior::CloseOnClickOutside,
                |menu| {
                    menu.ctx().set_sublayer(button.layer_id, menu.layer_id());
                    menu.set_min_width(132.0);
                    let mut change = None;
                    let mut focus_first = keyboard_open;
                    for (symbol, label, target) in [
                        ("↑", "上移", index.checked_sub(1)),
                        (
                            "↓",
                            "下移",
                            (index + 1 < projects.len()).then_some(index + 1),
                        ),
                    ] {
                        let item = menu
                            .add_enabled_ui(target.is_some(), |ui| {
                                let (rect, item) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 30.0),
                                    Sense::click(),
                                );
                                item.widget_info(|| {
                                    WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label)
                                });
                                nav_background(ui.painter(), &item, false, colors);
                                let ink = if ui.is_enabled() {
                                    colors.text
                                } else {
                                    colors.muted
                                };
                                ui.painter().text(
                                    rect.left_center() + vec2(14.0, 0.0),
                                    Align2::CENTER_CENTER,
                                    symbol,
                                    FontId::proportional(16.0),
                                    ink,
                                );
                                ui.painter().text(
                                    rect.left_center() + vec2(30.0, 0.0),
                                    Align2::LEFT_CENTER,
                                    label,
                                    FontId::proportional(14.0),
                                    ink,
                                );
                                item
                            })
                            .inner;
                        if focus_first && target.is_some() {
                            item.request_focus();
                            focus_first = false;
                        }
                        if item.clicked() {
                            change = target;
                            if item.has_focus() {
                                button.request_focus();
                            }
                        }
                    }
                    if menu.input(|i| i.key_pressed(egui::Key::Escape)) {
                        button.request_focus();
                    }
                    change
                },
            )
            .flatten();
            if let Some(to) = change {
                reorder = Some((index, to));
                ui.memory_mut(|m| m.close_popup());
                ui.scroll_to_rect(
                    rect.translate(vec2(0.0, (to as f32 - index as f32) * stride)),
                    None,
                );
            }
            if button
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_ui(|ui| {
                    ui.strong(name.as_ref());
                    ui.weak(home::display_path(root));
                })
                .clicked()
                && !selected
            {
                picked = Some(root.clone());
            }
        }
        let Some(dragged) = egui::DragAndDrop::payload::<DraggedShortcut>(ui.ctx()) else {
            return;
        };
        let Some(pointer) = ui
            .ctx()
            .pointer_interact_pos()
            .filter(|p| bounds.contains(*p))
        else {
            return;
        };
        // Include the gaps between rows and the empty space after the last shortcut.
        let slot = ((pointer.y - list_top + spacing * 0.5) / stride)
            .round()
            .clamp(0.0, projects.len() as f32) as usize;
        let marker = (list_top + slot as f32 * stride - spacing * 0.5)
            .clamp(bounds.top() + 1.0, bounds.bottom() - 1.0);
        ui.painter().hline(
            bounds.left() + 4.0..=ui.max_rect().right() - 4.0,
            marker,
            Stroke::new(2.0_f32, colors.accent),
        );
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if ui.input(|i| i.pointer.button_released(egui::PointerButton::Primary)) {
            if let Some(from) = projects.iter().position(|root| root == &dragged.0) {
                let to = if from < slot { slot - 1 } else { slot };
                if from != to {
                    reorder = Some((from, to));
                }
            }
            egui::DragAndDrop::clear_payload(ui.ctx());
        } else {
            let edge_speed = (bounds.top() + 22.0 - pointer.y).max(0.0)
                - (pointer.y - bounds.bottom() + 22.0).max(0.0);
            if edge_speed != 0.0 && projects.len() as f32 * stride > bounds.height() {
                let dt = ui.input(|i| i.stable_dt.min(0.05));
                ui.scroll_with_delta_animation(
                    vec2(0.0, edge_speed * 16.0 * dt),
                    egui::style::ScrollAnimation::none(),
                );
                ui.ctx().request_repaint();
            }
        }
    });
    if let Some((from, to)) = reorder {
        reorder_project(projects, from, to);
        ui.ctx().request_repaint();
        (None, true)
    } else {
        (picked, false)
    }
}

pub(crate) fn reorder_project(projects: &mut [PathBuf], from: usize, to: usize) {
    if from < to {
        projects[from..=to].rotate_left(1);
    } else {
        projects[to..=from].rotate_right(1);
    }
}

fn settings_button(
    ui: &Ui,
    rect: Rect,
    label_alpha: f32,
    settings_open: bool,
    colors: Palette,
) -> bool {
    let button = ui.interact(rect, ui.id().with("settings"), Sense::click());
    button.widget_info(|| {
        WidgetInfo::selected(WidgetType::SelectableLabel, true, settings_open, "设置")
    });
    nav_background(ui.painter(), &button, settings_open, colors);
    let center = rect.left_center() + vec2(20.0, 0.0);
    crate::settings::controls::settings_glyph(ui.painter(), center, colors.secondary);
    if label_alpha > 0.02 {
        ui.painter_at(rect).text(
            center + vec2(19.0, 0.0),
            Align2::LEFT_CENTER,
            "设置",
            FontId::proportional(14.0),
            colors.text.gamma_multiply(label_alpha),
        );
    }
    button
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "设置  {}",
            ui.ctx().format_shortcut(&crate::settings_shortcut())
        ))
        .clicked()
}
