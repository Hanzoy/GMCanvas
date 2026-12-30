use super::{menus, text_drag, Palette};
use eframe::egui::{
    self,
    text_selection::{CursorRange, LabelSelectionState},
    vec2, Align2, CursorIcon, Event, FontId, Id, Key, KeyboardShortcut, Modifiers, Pos2, Rect,
    ScrollArea, Sense, Shape, TextBuffer, Ui, WidgetInfo, WidgetType,
};
use std::sync::Arc;

fn open(ui: &Ui, id: Id, pos: Pos2) {
    ui.memory_mut(|m| {
        m.data.insert_temp(id, pos);
        m.open_popup(id.with("choices"));
    });
    ui.ctx().request_repaint();
}

fn menu(ui: &Ui, id: Id, editable: bool, selected: bool, has_text: bool) -> Option<Key> {
    let pos = ui.data(|d| d.get_temp::<Pos2>(id))?;
    let anchor = ui.interact(
        Rect::from_center_size(pos, egui::Vec2::ZERO),
        id,
        Sense::hover(),
    );
    let mut command = None;
    menus::popup(ui, &anchor, 144.0, |ui| {
        let colors = Palette::from_visuals(ui.visuals());
        for (key, title, enabled) in [
            (Key::X, "剪切", selected),
            (Key::C, "复制", selected),
            (Key::V, "粘贴", true),
            (Key::A, "全选", has_text),
        ] {
            if !editable && key != Key::C {
                continue;
            }
            ui.add_enabled_ui(enabled, |ui| {
                let (row, r) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), title));
                colors.interaction(ui.painter(), &r, row, 7, false);
                let row = row.shrink2(vec2(10.0, 0.0));
                ui.painter().text(
                    row.left_center(),
                    Align2::LEFT_CENTER,
                    title,
                    FontId::proportional(13.0),
                    colors.text,
                );
                let shortcut = ui
                    .ctx()
                    .format_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, key));
                ui.painter().text(
                    row.right_center(),
                    Align2::RIGHT_CENTER,
                    shortcut,
                    FontId::proportional(12.0),
                    colors.secondary,
                );
                if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    command = Some(key);
                    ui.memory_mut(|m| m.close_popup());
                }
            });
        }
    });
    command
}

pub(super) fn open_draft(ui: &Ui, output: &mut egui::text_edit::TextEditOutput, pos: Pos2) {
    let cursor = CursorRange::one(output.galley.cursor_from_pos(pos - output.galley_pos));
    let editor = output.response.id;
    if !output
        .state
        .cursor
        .range(&output.galley)
        .is_some_and(|range| range.contains(&cursor))
    {
        output.state.cursor.set_range(Some(cursor));
        output.state.clone().store(ui.ctx(), editor);
    }
    output.response.request_focus();
    open(ui, editor.with("edit_menu"), pos);
}

pub(super) fn draft_menu_open(ctx: &egui::Context, editor: Id) -> bool {
    ctx.memory(|m| m.is_popup_open(editor.with("edit_menu").with("choices")))
}

pub(super) fn draft(ui: &Ui, editor: Id, text: &str) -> Option<Key> {
    if !ui.is_enabled() || !draft_menu_open(ui.ctx(), editor) {
        return None;
    }
    let id = editor.with("edit_menu");
    let selected = egui::TextEdit::load_state(ui.ctx(), editor)
        .and_then(|s| s.cursor.char_range())
        .is_some_and(|range| range.primary.index != range.secondary.index);
    let command = menu(ui, id, true, selected, !text.is_empty());
    if command.is_some() || ui.input(|i| i.key_pressed(Key::Escape)) {
        ui.memory_mut(|m| m.request_focus(editor));
    }
    command
}

pub(super) fn event(key: Key) -> Option<Event> {
    match key {
        Key::X => Some(Event::Cut),
        Key::C => Some(Event::Copy),
        Key::A => Some(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }),
        _ => None, // Paste goes through the same image/text clipboard handler as Ctrl+V.
    }
}

struct Highlight {
    layout: Rect,
    rows: Vec<Rect>,
    text: String,
}

pub(super) fn clear_history_selection(ui: &Ui, source: Id) {
    LabelSelectionState::default().store(ui.ctx());
    ui.data_mut(|d| {
        d.remove::<Arc<Highlight>>(source);
        d.remove::<LabelSelectionState>(source);
    });
}

// egui 0.31 exposes only a global has_selection, which includes empty carets.
// Read the highlight quads appended by paint_text_selection before the next
// press replaces the selection. Soft wraps do not add characters.
fn highlight(ui: &Ui, layout: Rect) -> Highlight {
    let fill = ui.visuals().selection.bg_fill;
    let clip = ui.clip_rect();
    let to_screen = ui
        .ctx()
        .layer_transform_to_global(ui.layer_id())
        .unwrap_or_default();
    let mut selection = Highlight {
        layout,
        rows: Vec::new(),
        text: String::new(),
    };
    let mut previous_bottom = None;
    ui.painter().for_each_shape(|shape| {
        let clip = clip.intersect(shape.clip_rect);
        if !clip.is_positive() {
            return;
        }
        let Shape::Text(text) = &shape.shape else {
            return;
        };
        let mut start = None;
        let mut end = 0;
        let mut offset = 0;
        for row in &text.galley.rows {
            let base = offset;
            offset += row.char_count_including_newline();
            let Some(quad) = row.visuals.mesh.vertices.last_chunk::<4>() else {
                continue;
            };
            if !quad.iter().all(|v| v.color == fill) {
                continue;
            }
            let rect = Rect::from_two_pos(quad[0].pos, quad[3].pos);
            let hit = rect.translate(text.pos.to_vec2()).intersect(clip);
            if hit.is_positive() {
                selection.rows.push(hit);
            }
            start.get_or_insert_with(|| base + row.char_at(rect.left()));
            end = base
                + row.char_at(rect.right())
                + usize::from(row.ends_with_newline && rect.right() > row.rect.right());
        }
        let Some(start) = start.filter(|&i| i < end) else {
            return;
        };
        let source = &text.galley.job.text;
        let part = if start == 0 && end == offset {
            source.as_str()
        } else {
            source.char_range(start..end)
        };
        // Match egui's copy spacing between labels, including table cells.
        let bounds = to_screen * Rect::from_min_size(text.pos, text.galley.size());
        if let Some(bottom) = previous_bottom {
            if bounds.top() >= bottom {
                selection.text.push('\n');
                if bounds.top() - bottom > text.galley.rows[0].height() * 0.5 {
                    selection.text.push('\n');
                }
            } else if !selection.text.ends_with(char::is_whitespace)
                && !part.starts_with(|c: char| c.is_whitespace() || c.is_ascii_punctuation())
            {
                selection.text.push(' ');
            }
        }
        previous_bottom = Some(bounds.bottom());
        selection.text.push_str(part);
    });
    selection
}

pub(super) fn history(
    ui: &mut Ui,
    scroll: ScrollArea,
    contents: impl FnOnce(&mut Ui),
) -> egui::scroll_area::ScrollAreaOutput<()> {
    let id = ui.id().with("copy_menu");
    let mut copy = false;
    if ui.is_enabled() && ui.memory(|m| m.is_popup_open(id.with("choices"))) {
        // Pressing the menu button clears egui's label selection before click release.
        if let Some(selection) = ui.data(|d| d.get_temp::<LabelSelectionState>(id)) {
            selection.store(ui.ctx());
        }
        copy = menu(ui, id, false, true, true) == Some(Key::C);
    }
    let hovered = ui.is_enabled() && ui.rect_contains_pointer(ui.max_rect());
    let pos = ui
        .input(|i| i.pointer.interact_pos())
        .filter(|_| hovered)
        .map(|pos| {
            ui.ctx()
                .layer_transform_from_global(ui.layer_id())
                .unwrap_or_default()
                * pos
        });
    let hit =
        |selected: &Highlight| pos.is_some_and(|p| selected.rows.iter().any(|row| row.contains(p)));
    let mut selected = ui.data(|d| d.get_temp::<Arc<Highlight>>(id));
    if let Some(range) = selected.as_deref().filter(|_| hovered) {
        let state = LabelSelectionState::load(ui.ctx());
        if !state.has_selection() {
            selected = None;
            ui.data_mut(|d| d.remove::<Arc<Highlight>>(id));
        } else if hit(range) && ui.input(|i| i.pointer.primary_pressed() && !i.modifiers.shift) {
            ui.data_mut(|d| d.insert_temp(id, state));
            text_drag::arm(ui, id, range.text.clone(), None);
        }
    }
    let owns = text_drag::owns(ui, id);
    let click = owns && !text_drag::dragging(ui) && ui.input(|i| i.pointer.primary_released());
    if owns {
        // A click still clears the range. Once dragging, release egui's label
        // capture so it cannot extend the selection or override the copy cursor.
        if click {
            clear_history_selection(ui, id);
        } else if text_drag::dragging(ui) {
            ui.ctx().stop_dragging();
            if let Some(selection) = ui.data(|d| d.get_temp::<LabelSelectionState>(id)) {
                selection.store(ui.ctx());
            }
        }
    }
    // Hide the gesture only while laying out the source history.
    let secondary =
        hovered && ui.input(|i| i.pointer.secondary_down() || i.pointer.secondary_released());
    if secondary && ui.input(|i| i.pointer.secondary_pressed()) {
        let selection = LabelSelectionState::load(ui.ctx());
        ui.data_mut(|d| d.insert_temp(id, selection));
    }
    let pointer =
        (secondary || (owns && !click)).then(|| ui.input_mut(|i| std::mem::take(&mut i.pointer)));
    if copy {
        ui.input_mut(|i| i.events.push(Event::Copy));
    }
    let log = scroll.show(ui, contents);
    if copy {
        ui.input_mut(|i| i.events.pop());
    }
    if let Some(pointer) = pointer {
        ui.input_mut(|i| i.pointer = pointer);
    }
    if ui.is_enabled()
        && ui.input(|i| !i.pointer.any_down() && (hovered || i.pointer.primary_released()))
    {
        let layout = Rect::from_min_size(log.inner_rect.min - log.state.offset, log.content_size);
        let changed = ui.input(|i| {
            i.pointer.primary_released()
                || i.pointer.secondary_clicked()
                || i.events
                    .iter()
                    .any(|e| matches!(e, Event::Key { pressed: true, .. }))
        });
        if changed || selected.as_ref().is_some_and(|s| s.layout != layout) {
            selected = LabelSelectionState::load(ui.ctx())
                .has_selection()
                .then(|| highlight(ui, layout))
                .filter(|s| !s.rows.is_empty())
                .map(Arc::new);
            ui.data_mut(|d| {
                if let Some(value) = &selected {
                    d.insert_temp(id, value.clone());
                } else {
                    d.remove::<Arc<Highlight>>(id);
                }
            });
        }
        if let Some(pos) = pos.filter(|_| selected.as_deref().is_some_and(hit)) {
            if ui.input(|i| i.pointer.secondary_clicked()) {
                open(ui, id, pos);
            } else {
                ui.ctx().set_cursor_icon(CursorIcon::Text);
            }
        }
    }
    log
}
