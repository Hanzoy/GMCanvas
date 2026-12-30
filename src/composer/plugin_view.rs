use super::{images, prose, widgets, Palette, Tone, NODE_INSET};
use crate::node_plugins::{Block, Definition, Input};
use eframe::egui::{self, vec2, ScrollArea, Ui, UiBuilder};
use std::path::Path;

pub(super) struct View {
    pub native: bool,
    pub set: Option<String>,
}

// Plugin components share the canvas layer, clipping and theme. A native slot
// keeps the existing editor, image preview or live conversation underneath.
pub(super) fn show(
    ui: &mut Ui,
    def: &Definition,
    input: Input<'_>,
    root: &Path,
    image: Option<&Path>,
    reserve: f32,
) -> View {
    let mut view = View {
        native: true,
        set: None,
    };
    let Some(result) = def.view(ui.ctx(), input) else {
        return view;
    };
    let colors = Palette::from_visuals(ui.visuals());
    let blocks = match result.as_ref() {
        Ok(blocks) => {
            view.native = blocks.iter().any(|b| matches!(b, Block::Native));
            blocks.as_slice()
        }
        Err(_) => &[],
    };
    let bounds = ui.max_rect();
    let mut rect = bounds.shrink2(vec2(NODE_INSET, 0.0));
    rect.set_bottom(bounds.bottom() - if view.native { reserve } else { NODE_INSET });
    if !rect.is_positive() {
        return view;
    }
    let mut panel = ui.new_child(UiBuilder::new().id_salt("plugin_view").max_rect(rect));
    panel.set_clip_rect(ui.clip_rect().intersect(rect));
    panel.spacing_mut().item_spacing.y = 7.0;
    let area = ScrollArea::vertical()
        .auto_shrink([false, true])
        .min_scrolled_height(0.0)
        .max_height(rect.height())
        .show(&mut panel, |ui| {
            if let Err(error) = result.as_ref() {
                ui.colored_label(colors.destructive, format!("插件视图不可用 · {error}"));
            }
            for (index, block) in blocks.iter().enumerate() {
                match block {
                    Block::Native => (),
                    Block::Heading { text } => {
                        ui.label(
                            egui::RichText::new(text)
                                .font(crate::theme::title_font(ui, 16.0))
                                .color(colors.text),
                        );
                    }
                    Block::Text { text } => {
                        ui.colored_label(colors.text, text);
                    }
                    Block::Muted { text } => {
                        ui.colored_label(colors.secondary, text);
                    }
                    Block::Markdown { text } => prose::show(ui, text, root, colors),
                    Block::Divider => widgets::divider(ui),
                    Block::Progress { value } => {
                        ui.add(
                            egui::ProgressBar::new(value.clamp(0.0, 1.0))
                                .fill(colors.accent)
                                .show_percentage(),
                        );
                    }
                    Block::Image { crop } => {
                        if let Some(path) = image {
                            let used = ui.next_widget_position().y - ui.max_rect().top();
                            let size = images::fitted(
                                ui.ctx(),
                                path,
                                vec2(ui.available_width(), (rect.height() - used).max(64.0)),
                                96.0,
                            );
                            let (row, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), size.y),
                                egui::Sense::hover(),
                            );
                            let id = ui.id().with(("plugin_image", index));
                            let tile = if *crop {
                                row
                            } else {
                                egui::Rect::from_center_size(row.center(), size)
                            };
                            images::thumbnail(ui, tile, id, path, *crop, id);
                        }
                    }
                    Block::Button { label, set } => {
                        if input.id != "image"
                            && widgets::button(ui, label, None, Tone::Normal).clicked()
                        {
                            view.set = Some(set.clone());
                        }
                    }
                }
            }
        });
    if view.native && area.content_size.y > 0.0 {
        let top = (rect.top() + area.content_size.y + 6.0).min(rect.bottom());
        *ui = ui.new_child(
            UiBuilder::new()
                .id_salt("native")
                .max_rect(bounds.with_min_y(top)),
        );
    }
    view
}
