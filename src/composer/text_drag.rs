use super::{cards::Content, history::Slot, Card, Edit, Palette};
use crate::ProjectCanvas;
use eframe::egui::{
    self,
    text::{CCursor, CCursorRange, CursorRange},
    text_edit::TextEditOutput,
    CursorIcon, Id, Key, Pos2, Rect, Response, TextBuffer, Ui,
};
use std::{ops::Range, sync::Arc};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) enum Destination {
    Editor {
        node: Uuid,
        index: usize,
    },
    Blank {
        position: [f64; 2],
        width: f32,
    },
    #[cfg(windows)]
    Outside,
}

pub(super) enum Drop {
    Copy(Pos2, String),
    Move(Uuid, Range<usize>, Arc<str>, Destination),
}

fn relocate(
    text: &mut dyn TextBuffer,
    range: Range<usize>,
    value: &str,
    mut index: usize,
) -> usize {
    if index > range.end {
        index -= range.len();
    }
    text.delete_char_range(range);
    index + text.insert_text(value, index)
}

impl ProjectCanvas {
    pub(super) fn focus_drop(&mut self, ctx: &egui::Context, node: Uuid, end: usize) {
        let widget = match self.slot(node) {
            Some(Slot::Chat(_)) => super::Node::draft_id(node),
            Some(Slot::Card(_)) => Card::editor_id(node),
            None => return,
        };
        let mut state = egui::text_edit::TextEditState::default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(end))));
        state.store(ctx, widget);
        ctx.memory_mut(|m| m.request_focus(widget));
        self.history.drop_editor = Some(widget);
    }

    fn move_buffer(&mut self, id: Uuid) -> Result<(&str, bool), String> {
        match self.slot(id).ok_or("找不到节点")? {
            Slot::Chat(i) => Ok((&self.nodes[i].chat.draft.text, true)),
            Slot::Card(i) => match &self.cards[i].content {
                Content::Text(text) | Content::Custom { text, .. } => Ok((text, false)),
                Content::Image(_) => Err("此节点没有文字内容".into()),
            },
        }
    }

    // Prepare both ends before mutating either buffer. History applies the same
    // edits in reverse on undo, including removal of a newly created note.
    pub(super) fn move_text(
        &mut self,
        ctx: &egui::Context,
        id: Uuid,
        range: Range<usize>,
        expected: Option<&str>,
        to: Destination,
    ) -> Result<Uuid, String> {
        let (source, draft) = self.move_buffer(id)?;
        if range.is_empty() || range.end > source.chars().count() {
            return Err("选区已失效".into());
        }
        let value = source.char_range(range.clone());
        if expected.is_some_and(|s| s != value) {
            return Err("原文已更改".into());
        }
        let change = |node, draft, before: &str, after: String| {
            if draft {
                Edit::Draft(node, after, egui::util::hash(before))
            } else {
                Edit::text(node, Card::editor_id(node), &after, before)
            }
        };
        let mut after = source.to_owned();
        let mut edits = Vec::with_capacity(2);
        let target = match to {
            Destination::Editor { node, index } if node == id => {
                let index = index.min(source.chars().count());
                if (range.start..=range.end).contains(&index) {
                    return Ok(id);
                }
                relocate(&mut after, range, value, index);
                edits.push(change(id, draft, source, after));
                id
            }
            to => {
                after.delete_char_range(range);
                edits.push(change(id, draft, source, after));
                let value = value.to_owned();
                match to {
                    Destination::Editor { node, index } => {
                        let (before, draft) = self.move_buffer(node)?;
                        let mut after = before.to_owned();
                        after.insert_text(&value, index);
                        edits.push(change(node, draft, before, after));
                        node
                    }
                    Destination::Blank { position, width } => {
                        let mut card = Card::new(Content::Text(value.into()), position, width);
                        card.focus = false;
                        let node = card.id;
                        let at = self.cards.len();
                        edits.push(Edit::Cards(at..at, vec![card]));
                        node
                    }
                    #[cfg(windows)]
                    Destination::Outside => id,
                }
            }
        };
        let inverse = self
            .apply_edit(ctx, Edit::TextMove(edits), false)
            .ok_or("无法移动文字")?;
        self.history.record(inverse);
        Ok(target)
    }
}

#[derive(Clone, Copy)]
struct Press {
    board: Id,
    origin: Pos2,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Pending,
    Dragging,
    Cancelled,
}

#[derive(Clone)]
pub(crate) struct Drag {
    press: Press,
    source: Id,
    pub(crate) text: Arc<str>,
    selection: Option<(Uuid, Range<usize>)>,
    target: Option<Destination>,
    phase: Phase,
    over_editor: bool,
    external: Option<Pos2>,
    #[cfg(windows)]
    pub(crate) scale: f32,
}

impl Drag {
    pub(crate) fn editable(&self) -> bool {
        self.selection.is_some()
    }

    fn moving(&self, ui: &Ui) -> bool {
        // For native drops the negotiated Windows effect already includes Ctrl.
        self.editable() && (self.external.is_some() || !ui.input(|i| i.modifiers.ctrl))
    }

    #[cfg(windows)]
    pub(crate) fn incoming(
        pos: Pos2,
        text: Option<String>,
        local: Option<Self>,
        moving: bool,
    ) -> Self {
        let mut drag = local.unwrap_or_else(|| Self {
            press: Press {
                board: Id::NULL,
                origin: pos,
            },
            source: Id::NULL,
            text: text.as_deref().unwrap_or_default().into(),
            selection: None,
            target: None,
            phase: Phase::Dragging,
            over_editor: false,
            external: None,
            scale: 1.0,
        });
        if text.is_none() {
            drag.text = Arc::default();
        } else if !moving {
            drag.selection = None;
        }
        drag.phase = Phase::Dragging;
        drag.external = Some(pos);
        drag
    }

    fn position(&self, ui: &Ui) -> Option<Pos2> {
        self.external
            .or_else(|| ui.input(|i| i.pointer.interact_pos()))
    }

    fn released(&self, ui: &Ui) -> bool {
        if self.external.is_some() {
            // OLE advertises a format on hover and supplies the text only on drop.
            !self.text.is_empty()
        } else {
            ui.input(|i| i.pointer.primary_released())
        }
    }
}

#[cfg(windows)]
pub(crate) fn export(ctx: &egui::Context, pos: Pos2) -> Option<Drag> {
    let drag = ctx.data(|d| d.get_temp::<Drag>(Id::NULL))?;
    if drag.external.is_some()
        || drag.phase == Phase::Cancelled
        || pos.distance(drag.press.origin) <= ctx.options(|o| o.input_options.max_click_dist)
    {
        return None;
    }
    ctx.data_mut(|d| d.remove::<Drag>(Id::NULL));
    ctx.stop_dragging();
    Some(drag)
}

fn current(ui: &Ui) -> Option<Drag> {
    ui.data(|d| d.get_temp(Id::NULL))
}

// Resolve the gesture before drawing any nodes. A target may be drawn before its source.
pub(super) fn begin(ui: &Ui, blocked: bool, hand: bool) {
    #[cfg(windows)]
    {
        if !blocked {
            crate::text_drop::region(ui, ui.max_rect());
        }
        if let Some(drag) = crate::text_drop::incoming(ui.ctx())
            .filter(|d| !blocked && (d.press.board == Id::NULL || d.press.board == ui.id()))
        {
            ui.data_mut(|d| d.insert_temp(Id::NULL, drag));
            return;
        }
    }
    let blocked = blocked || hand;
    if ui.input(|i| i.pointer.primary_pressed()) {
        let origin = ui.input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()));
        let board = ui.id();
        ui.data_mut(|d| {
            d.remove::<Drag>(Id::NULL);
            d.remove::<Press>(Id::NULL);
            if let Some(origin) = origin.filter(|_| !blocked) {
                d.insert_temp(Id::NULL, Press { board, origin });
            }
        });
        return;
    }
    let Some(mut drag) = current(ui) else { return };
    if drag.press.board != ui.id()
        || !ui.input(|i| i.pointer.primary_down() || i.pointer.primary_released())
    {
        ui.data_mut(|d| d.remove::<Drag>(Id::NULL));
        return;
    }
    let threshold = ui.ctx().options(|o| o.input_options.max_click_dist);
    if blocked
        || ui.input(|i| !i.focused || i.key_pressed(Key::Escape) || i.pointer.secondary_down())
    {
        drag.phase = Phase::Cancelled;
    } else if drag.phase == Phase::Pending
        && ui.input(|i| {
            i.pointer
                .interact_pos()
                .is_some_and(|p| p.distance(drag.press.origin) > threshold)
        })
    {
        drag.phase = Phase::Dragging;
    }
    drag.over_editor = false;
    ui.data_mut(|d| d.insert_temp(Id::NULL, drag));
}

pub(super) fn arm(ui: &Ui, source: Id, text: String, selection: Option<(Uuid, Range<usize>)>) {
    let Some(press) = ui.data(|d| d.get_temp::<Press>(Id::NULL)) else {
        return;
    };
    if !text.is_empty()
        && ui.is_enabled()
        && ui.input(|i| i.pointer.primary_pressed() && !i.modifiers.shift)
    {
        let drag = Drag {
            press,
            source,
            text: text.into(),
            selection,
            target: None,
            phase: Phase::Pending,
            over_editor: false,
            external: None,
            #[cfg(windows)]
            scale: ui
                .ctx()
                .layer_transform_to_global(ui.layer_id())
                .unwrap_or_default()
                .scaling,
        };
        ui.data_mut(|d| d.insert_temp(Id::NULL, drag));
    }
}

pub(super) fn owns(ui: &Ui, source: Id) -> bool {
    current(ui).is_some_and(|d| d.source == source)
}

pub(super) fn dragging(ui: &Ui) -> bool {
    current(ui).is_some_and(|d| d.phase != Phase::Pending)
}

// A cursor can snap to the end of a line even far outside the highlighted text.
// Hit-test the selected part of the actual row before deferring a normal click.
fn selected_at(output: &TextEditOutput, pos: Pos2) -> Option<CursorRange> {
    let galley = &output.galley;
    let range = output
        .state
        .cursor
        .range(galley)
        .filter(|r| !r.is_empty())?;
    let [start, end] = range.sorted_cursors().map(|c| c.rcursor);
    let point = pos - output.galley_pos;
    let row = galley.cursor_from_pos(point).rcursor.row;
    if !(start.row..=end.row).contains(&row) {
        return None;
    }
    let line = &galley.rows[row];
    let left = if row == start.row {
        line.x_offset(start.column)
    } else {
        line.rect.left()
    };
    let right = if row == end.row {
        line.x_offset(end.column)
    } else {
        line.rect.right()
    };
    (line.rect.y_range().contains(point.y) && (left..right).contains(&point.x)).then_some(range)
}

pub(super) fn from_editor(
    ui: &Ui,
    node: Uuid,
    output: &mut TextEditOutput,
    pointer: &Response,
) -> bool {
    let id = output.response.id;
    if pointer.hovered()
        && ui.input(|i| i.pointer.primary_pressed() && !i.modifiers.shift)
        && ui.memory(|m| m.had_focus_last_frame(id))
    {
        if let Some(range) = pointer.hover_pos().and_then(|p| selected_at(output, p)) {
            arm(
                ui,
                id,
                range.slice_str(output.galley.text()).to_owned(),
                Some((node, range.as_sorted_char_range())),
            );
            output.response.request_focus();
        }
    }
    if !owns(ui, id) {
        return false;
    }
    if !dragging(ui) && ui.input(|i| i.pointer.primary_released()) {
        if pointer.double_clicked() || pointer.triple_clicked() {
            return false;
        }
        let Some(pos) = pointer.interact_pointer_pos() else {
            return false;
        };
        let cursor = output.galley.cursor_from_pos(pos - output.galley_pos);
        output
            .state
            .cursor
            .set_range(Some(CursorRange::one(cursor)));
        output.state.clone().store(ui.ctx(), id);
        ui.ctx().request_repaint();
    }
    true
}

pub(super) fn drop_in_editor(
    ui: &Ui,
    node: Uuid,
    area: Rect,
    output: &mut TextEditOutput,
    text: &mut dyn TextBuffer,
) {
    #[cfg(windows)]
    crate::text_drop::region(ui, area);
    let Some(mut drag) = current(ui).filter(|d| d.phase == Phase::Dragging) else {
        return;
    };
    if !ui.is_enabled() || ui.is_sizing_pass() {
        return;
    }
    let Some(pos) = drag.position(ui) else {
        return;
    };
    if ui.ctx().layer_id_at(pos) != Some(ui.layer_id()) {
        return;
    }
    let pos = ui
        .ctx()
        .layer_transform_from_global(ui.layer_id())
        .unwrap_or_default()
        * pos;
    if !area.intersect(ui.clip_rect()).contains(pos) {
        return;
    }
    let cursor = output.galley.cursor_from_pos(pos - output.galley_pos);
    let id = output.response.id;
    let index = cursor.ccursor.index;
    let moving = drag.moving(ui);
    if id == drag.source
        && (selected_at(output, pos).is_some()
            || (moving
                && drag
                    .selection
                    .as_ref()
                    .is_some_and(|(_, r)| (r.start..=r.end).contains(&index))))
    {
        return;
    }
    drag.over_editor = true;
    if drag.released(ui) && moving && id != drag.source {
        // Finish both edits together, after all nodes have been drawn.
        drag.target = Some(Destination::Editor { node, index });
    } else if drag.released(ui) {
        let mut undo = output.state.undoer();
        let at = output
            .state
            .cursor
            .char_range()
            .unwrap_or_else(|| CCursorRange::one(cursor.ccursor));
        undo.add_undo(&(at, text.as_str().to_owned()));
        output.state.set_undoer(undo);
        let end = if let Some((_, range)) = drag.selection.as_ref().filter(|_| moving) {
            if text.char_range(range.clone()) != drag.text.as_ref() {
                return;
            }
            relocate(text, range.clone(), &drag.text, index)
        } else {
            index + text.insert_text(&drag.text, index)
        };
        output
            .state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(end))));
        output.state.clone().store(ui.ctx(), id);
        output.response.mark_changed();
        output.response.request_focus();
        ui.ctx().request_repaint();
    } else {
        let caret = output
            .galley
            .pos_from_cursor(&cursor)
            .translate(output.galley_pos.to_vec2());
        let colors = Palette::from_visuals(ui.visuals());
        ui.painter_at(area)
            .vline(caret.center().x, caret.y_range(), (2.0, colors.accent));
    }
    ui.data_mut(|d| d.insert_temp(Id::NULL, drag));
}

pub(super) fn finish(ui: &Ui, on_blank: impl FnOnce(Pos2) -> Destination) -> Option<Drop> {
    #[cfg(windows)]
    if let Some(drag) =
        crate::text_drop::take_outside(ui.ctx()).filter(|d| d.press.board == ui.id())
    {
        let (id, range) = drag.selection?;
        return Some(Drop::Move(id, range, drag.text, Destination::Outside));
    }
    let drag = current(ui)?;
    let released = drag.released(ui);
    if released || drag.external.is_some() {
        ui.data_mut(|d| d.remove::<Drag>(Id::NULL));
    }
    if released {
        ui.ctx().request_repaint();
    }
    if drag.phase != Phase::Dragging {
        return None;
    }
    let pos = drag.position(ui)?;
    let blank = !drag.over_editor
        && ui.max_rect().intersect(ui.clip_rect()).contains(pos)
        && ui.ctx().layer_id_at(pos) == Some(ui.layer_id());
    if released {
        // A selected history label would otherwise steal the editor's next Ctrl+C.
        if drag.over_editor {
            super::text_menu::clear_history_selection(ui, drag.source);
        }
        if drag.moving(ui) {
            let (id, range) = drag.selection?;
            let target = drag.target.or_else(|| blank.then(|| on_blank(pos)))?;
            return Some(Drop::Move(id, range, drag.text, target));
        }
        return blank.then(|| Drop::Copy(pos, drag.text.to_string()));
    }
    if drag.external.is_some() {
        return None; // Windows supplies native feedback for an OLE drag.
    }
    ui.ctx().set_cursor_icon(if blank || drag.over_editor {
        if drag.moving(ui) {
            CursorIcon::Default
        } else {
            CursorIcon::Copy
        }
    } else {
        CursorIcon::NotAllowed
    });
    None
}
