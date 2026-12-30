use crate::theme::{project_folder, title_font, Palette};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Painter, Pos2, Rect, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, WidgetType,
};
use std::path::{Path, PathBuf};

pub(super) const TOP_OFFSET: f32 = 12.0;

pub enum HomeAction {
    ChooseFolder,
    Open(PathBuf),
    Drop(Vec<egui::DroppedFile>),
}

pub fn show(
    ui: &mut Ui,
    layout: &crate::shell::Layout,
    recent: &[PathBuf],
    error: Option<&str>,
) -> Option<HomeAction> {
    let rect = layout.board;
    let colors = Palette::from_visuals(ui.visuals());
    #[cfg(windows)]
    let native = crate::text_drop::file_position(ui.ctx());
    #[cfg(not(windows))]
    let native = None;
    let covered = native
        .or_else(|| ui.input(|i| i.pointer.hover_pos()))
        .is_some_and(|p| {
            layout.sidebar.contains(p)
                || (rect.contains(p) && ui.ctx().layer_id_at(p) != Some(ui.layer_id()))
        });
    let (path_hovered, dropped) = ui.input_mut(|i| {
        let dropped = std::mem::take(&mut i.raw.dropped_files);
        if covered {
            (false, Vec::new())
        } else {
            (
                matches!(i.raw.hovered_files.as_slice(), [file] if native.is_some() || file.path.is_some()),
                dropped,
            )
        }
    });
    ui.painter().rect_filled(rect, 0, colors.app);
    let mut page = ui.new_child(UiBuilder::new().id_salt("project_home").max_rect(rect));
    page.set_clip_rect(rect);
    let mut action = None;
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(&mut page, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(crate::shell::HEADER_HEIGHT + TOP_OFFSET);
            let width = ui.available_width();
            ui.add_space((rect.height() * 0.073).clamp(24.0, 58.0));
            let (_, row) = ui.allocate_space(vec2(width, 146.0));
            let margin = (width * 0.055).clamp(20.0, 58.0);
            let safe_left = (layout.content.left() + 18.0).max(row.left() + margin);
            let content_width = (row.right() - margin - safe_left).clamp(1.0, 960.0);
            let centered_left = |w: f32| (row.center().x - w * 0.5).max(safe_left);
            let create_width = content_width.min(520.0);
            let zone = Rect::from_min_size(
                pos2(centered_left(create_width), row.top()),
                vec2(create_width, row.height()),
            );
            if create_project(ui, zone, path_hovered, colors) {
                action = Some(HomeAction::ChooseFolder);
            }
            if let Some(message) = error {
                show_error(ui, zone, message, colors);
            }

            ui.add_space((rect.height() * 0.073).clamp(30.0, 54.0) - TOP_OFFSET);
            let (_, heading) = ui.allocate_space(vec2(width, 30.0));
            let left = centered_left(content_width);
            let right = left + content_width;
            let heading_text = ui.painter().text(
                pos2(left, heading.center().y),
                Align2::LEFT_CENTER,
                "最近项目",
                title_font(ui, 22.0),
                colors.text,
            );
            ui.interact(heading_text, ui.id().with("recent_heading"), Sense::hover())
                .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, "最近项目"));
            ui.add_space(15.0);
            if recent.is_empty() {
                let (_, row) = ui.allocate_space(vec2(width, 112.0));
                let empty = Rect::from_min_max(pos2(left, row.top()), pos2(right, row.bottom()));
                ui.painter().rect_filled(empty, 14, colors.surface);
                ui.painter().rect_stroke(
                    empty,
                    14,
                    Stroke::new(1.0_f32, colors.border.gamma_multiply(0.55)),
                    StrokeKind::Inside,
                );
                let mid = empty.center();
                project_folder(ui.painter(), mid - vec2(0.0, 12.0), 0.74, colors.muted);
                ui.painter().text(
                    mid + vec2(0.0, 16.0),
                    Align2::CENTER_CENTER,
                    "暂无最近项目",
                    FontId::proportional(13.0),
                    colors.secondary,
                );
                ui.interact(empty, ui.id().with("recent_empty"), Sense::hover())
                    .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, "暂无最近项目"));
            } else {
                const GAP: f32 = 18.0;
                let columns = ((content_width + GAP) / (172.0 + GAP))
                    .floor()
                    .clamp(1.0, 4.0) as usize;
                let card_width = (content_width - (columns - 1) as f32 * GAP) / columns as f32;
                let card_height = (card_width * 0.48).clamp(88.0, 128.0) + 58.0;
                for projects in recent.chunks(columns) {
                    let (_, row) = ui.allocate_space(vec2(width, card_height));
                    for (col, path) in projects.iter().enumerate() {
                        let x = left + col as f32 * (card_width + GAP);
                        let card =
                            Rect::from_min_size(pos2(x, row.top()), vec2(card_width, card_height));
                        let response = project_card(ui, card, path, colors);
                        if response.clicked() {
                            action = Some(HomeAction::Open(path.clone()));
                        }
                        if response.gained_focus() {
                            response.scroll_to_me(None);
                        }
                    }
                    ui.add_space(12.0);
                }
            }
            ui.add_space(28.0);
            if path_hovered && !ui.is_rect_visible(zone) {
                ui.painter().rect_stroke(
                    rect.shrink(2.0),
                    8,
                    Stroke::new(2.0_f32, colors.accent),
                    StrokeKind::Inside,
                );
            }
        });
    if dropped.is_empty() {
        action
    } else {
        Some(HomeAction::Drop(dropped))
    }
}

fn card_shadow(ui: &Ui) -> egui::epaint::Shadow {
    let (offset, blur, alpha) = if ui.visuals().dark_mode {
        (4, 14, 54)
    } else {
        (3, 12, 16)
    };
    egui::epaint::Shadow {
        offset: [0, offset],
        blur,
        spread: 0,
        color: Color32::from_black_alpha(alpha),
    }
}

fn hover_fraction(ui: &Ui, button: &egui::Response) -> f32 {
    if ui.style().animation_time > 0.0 {
        ui.ctx()
            .animate_bool_with_time(button.id.with("hover"), button.hovered(), 0.12)
    } else {
        f32::from(button.hovered())
    }
}

fn create_project(ui: &Ui, zone: Rect, path_hovered: bool, colors: Palette) -> bool {
    let row = Rect::from_min_max(zone.min, zone.right_bottom() - vec2(0.0, 54.0));
    let choose = ui.interact(row, ui.id().with("choose_folder"), Sense::click());
    choose.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "新建项目"));
    let p = ui.painter();
    let stroke = Stroke::new(1.0_f32, colors.border.gamma_multiply(0.72));
    let hover = hover_fraction(ui, &choose);
    let fill = colors.surface.lerp_to_gamma(colors.hover, hover);
    p.add(card_shadow(ui).as_shape(zone, 16));
    p.rect_filled(zone, 16, colors.surface);
    let upper = egui::CornerRadius {
        nw: 16,
        ne: 16,
        sw: 0,
        se: 0,
    };
    p.rect_filled(row, upper, fill);
    if choose.is_pointer_button_down_on() || choose.has_focus() {
        p.rect_filled(row, upper, colors.selection);
    }
    let tile = Rect::from_center_size(pos2(row.left() + 48.0, row.center().y), vec2(46.0, 46.0));
    p.rect_filled(tile, 12, colors.accent);
    let center = tile.center();
    let icon_ink = colors.on_accent;
    let line = Stroke::new(1.8_f32, icon_ink);
    p.rect_stroke(
        Rect::from_center_size(center, vec2(22.0, 22.0)),
        4,
        line,
        StrokeKind::Inside,
    );
    p.line_segment([center - vec2(5.0, 0.0), center + vec2(5.0, 0.0)], line);
    p.line_segment([center - vec2(0.0, 5.0), center + vec2(0.0, 5.0)], line);
    p.text(
        pos2(tile.right() + 16.0, center.y),
        Align2::LEFT_CENTER,
        "新建项目",
        title_font(ui, 21.0),
        colors.text,
    );
    let arrow = pos2(row.right() - 29.0, center.y);
    p.add(egui::Shape::line(
        vec![
            arrow - vec2(2.8, 5.2),
            arrow + vec2(2.4, 0.0),
            arrow + vec2(-2.8, 5.2),
        ],
        Stroke::new(1.6_f32, colors.muted),
    ));

    let drop = Rect::from_min_max(row.left_bottom(), zone.max);
    if path_hovered {
        p.rect_filled(
            drop,
            egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: 16,
                se: 16,
            },
            colors.selection,
        );
    }
    p.hline(zone.left()..=zone.right(), drop.top(), stroke);
    let hint = if path_hovered {
        "松开文件夹以创建项目"
    } else {
        "或拖入文件夹创建项目"
    };
    let hint_ink = if path_hovered {
        colors.accent
    } else if ui.visuals().dark_mode {
        colors.secondary
    } else {
        colors.muted
    };
    let icon = pos2(tile.center().x, drop.center().y);
    project_folder(p, icon, 0.6, hint_ink);
    p.text(
        pos2(tile.right() + 16.0, icon.y),
        Align2::LEFT_CENTER,
        hint,
        FontId::proportional(13.0),
        hint_ink,
    );
    ui.interact(drop, ui.id().with("folder_drop_hint"), Sense::hover())
        .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, hint));
    p.rect_stroke(
        zone,
        16,
        if path_hovered {
            Stroke::new(2.0_f32, colors.accent)
        } else {
            stroke
        },
        StrokeKind::Inside,
    );
    choose
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("选择项目文件夹")
        .clicked()
}

fn show_error(ui: &mut Ui, zone: Rect, message: &str, colors: Palette) {
    ui.add_space(8.0);
    let ink = colors.destructive;
    let text = ui.painter().layout(
        message.to_owned(),
        FontId::proportional(13.0),
        colors.text,
        (zone.width() - 44.0).max(1.0),
    );
    let (_, row) = ui.allocate_space(vec2(ui.available_width(), text.size().y + 20.0));
    let alert = Rect::from_min_size(
        pos2(zone.left(), row.top()),
        vec2(zone.width(), row.height()),
    );
    let p = ui.painter();
    p.rect_filled(alert, 10, colors.surface.lerp_to_gamma(ink, 0.08));
    let icon = alert.min + vec2(17.0, 19.0);
    let stroke = Stroke::new(1.3_f32, ink);
    p.circle_stroke(icon, 6.5, stroke);
    p.line_segment([icon - vec2(0.0, 3.4), icon + vec2(0.0, 0.5)], stroke);
    p.circle_filled(icon + vec2(0.0, 3.2), 0.85, ink);
    p.galley(alert.min + vec2(32.0, 10.0), text, colors.text);
    ui.interact(alert, ui.id().with("project_error"), Sense::hover())
        .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, message));
}

fn project_card(ui: &mut Ui, rect: Rect, path: &Path, colors: Palette) -> egui::Response {
    let full_path = display_path(path);
    let file_name = path.file_name().map(|name| name.to_string_lossy());
    let name = file_name.as_deref().unwrap_or(&full_path);
    let button = ui.interact(rect, ui.id().with(path), Sense::click());
    button.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            true,
            format!("打开项目 {name}，{full_path}"),
        )
    });

    let p = ui.painter();
    let cover = Rect::from_min_max(rect.min, rect.max - vec2(0.0, 58.0));
    let hover = hover_fraction(ui, &button);
    let fill = colors
        .project_cover
        .lerp_to_gamma(colors.accent, 0.10 * hover);
    p.add(card_shadow(ui).as_shape(cover, 14));
    p.rect_filled(cover, 14, fill);
    if button.is_pointer_button_down_on() || button.has_focus() {
        p.rect_filled(cover, 14, colors.selection);
    }
    folder_preview(p, cover.center(), colors);
    let caption = pos2(rect.left() + 2.0, cover.bottom() + 7.0);
    truncated_text(
        p,
        caption,
        rect.width() - 4.0,
        name,
        title_font(ui, 15.0),
        colors.text,
    );
    let parent = path.parent().unwrap_or(path);
    let location = display_path(parent);
    let detail_font = FontId::proportional(12.0);
    let detail_ink = if ui.visuals().dark_mode {
        colors.secondary
    } else {
        colors.muted
    };
    let location = if p
        .layout_no_wrap(location.clone(), detail_font.clone(), detail_ink)
        .size()
        .x
        > rect.width() - 4.0
    {
        parent
            .file_name()
            .map(|name| format!("…{}{}", std::path::MAIN_SEPARATOR, name.to_string_lossy()))
            .unwrap_or(location)
    } else {
        location
    };
    truncated_text(
        p,
        caption + vec2(0.0, 21.0),
        rect.width() - 4.0,
        &location,
        detail_font,
        detail_ink,
    );
    button
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(full_path)
}

fn folder_preview(p: &Painter, center: Pos2, colors: Palette) {
    let back = colors.accent.lerp_to_gamma(colors.project_cover, 0.42);
    let front = colors.accent.lerp_to_gamma(colors.project_ink, 0.47);
    let rect =
        |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(center + vec2(x, y), vec2(w, h));
    p.rect_filled(
        rect(-34.0, -22.0, 68.0, 45.0).translate(vec2(0.0, 2.0)),
        5,
        Color32::from_black_alpha(20),
    );
    p.rect_filled(rect(-34.0, -24.0, 28.0, 16.0), 5, back);
    p.rect_filled(rect(-34.0, -18.0, 68.0, 41.0), 5, back);
    p.rect_filled(
        rect(-29.0, -13.0, 57.0, 29.0),
        3,
        colors.surface.lerp_to_gamma(Color32::WHITE, 0.83),
    );
    p.rect_filled(rect(-34.0, -8.0, 68.0, 32.0), 5, front);
    p.hline(
        center.x - 29.0..=center.x + 29.0,
        center.y - 8.0,
        Stroke::new(1.0_f32, Color32::from_white_alpha(72)),
    );
}

pub(crate) fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    if let Some(raw) = text.strip_prefix(r"\\?\") {
        if let Some(share) = raw.strip_prefix(r"UNC\") {
            return format!(r"\\{share}");
        }
        if raw.as_bytes().get(1) == Some(&b':') {
            return raw.to_owned();
        }
    }
    text.into_owned()
}

fn truncated_text(
    p: &Painter,
    position: Pos2,
    width: f32,
    text: &str,
    font: FontId,
    color: Color32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    p.galley(position, p.layout_job(job), color);
}
