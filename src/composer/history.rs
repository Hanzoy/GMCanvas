use super::{cards::Content, Card, Interaction, Message, Node};
use crate::agents::{Step, Turn};
use crate::ProjectCanvas;
use eframe::egui::{self, Context, Event, Id, Key, Modifiers, Ui};
use std::{
    collections::{HashMap, VecDeque},
    mem,
    ops::Range,
    path::PathBuf,
    sync::Arc,
};
use uuid::Uuid;

const MAX_STEPS: usize = 100;
const MAX_BYTES: usize = 32 * 1024 * 1024;

// Each entry describes the inverse operation. Only removed nodes leave the canvas;
// moving or folding a chat never replaces its conversation or its running job.
pub(super) enum Edit {
    Remove(Vec<Uuid>),
    Restore(Vec<(usize, Node)>, Vec<(usize, Card)>),
    Cards(Range<usize>, Vec<Card>),
    Move(Uuid, [f64; 2]),
    Fold(Uuid),
    Rename(Uuid, String),
    Text(Uuid, Id, Range<usize>, String),
    Draft(Uuid, String, u64),
    TextMove(Vec<Edit>),
    Image(Uuid, Option<PathBuf>, bool),
}

impl Edit {
    pub(super) fn text(id: Uuid, editor: Id, before: &str, after: &str) -> Self {
        // Compare unchanged runs in blocks, then move each cut to a UTF-8 boundary.
        let (a, b) = (before.as_bytes(), after.as_bytes());
        let mut prefix = 0;
        let mut suffix = 0;
        let limit = a.len().min(b.len());
        for n in [1024, 1] {
            while prefix + n <= limit && a[prefix..prefix + n] == b[prefix..prefix + n] {
                prefix += n;
            }
        }
        prefix = before.floor_char_boundary(prefix);
        for n in [1024, 1] {
            while prefix + suffix + n <= limit
                && a[a.len() - suffix - n..a.len() - suffix]
                    == b[b.len() - suffix - n..b.len() - suffix]
            {
                suffix += n;
            }
        }
        let end = before.ceil_char_boundary(a.len() - suffix);
        let range = prefix..b.len() - (a.len() - end);
        Self::Text(id, editor, range, before[prefix..end].to_owned())
    }

    fn bytes(&self) -> usize {
        mem::size_of::<Self>()
            + match self {
                Self::Remove(ids) => ids.capacity() * mem::size_of::<Uuid>(),
                Self::Restore(nodes, cards) => {
                    nodes.capacity() * mem::size_of::<(usize, Node)>()
                        + nodes
                            .iter()
                            .map(|(_, node)| chat_bytes(node))
                            .sum::<usize>()
                        + cards.capacity() * mem::size_of::<(usize, Card)>()
                        + cards
                            .iter()
                            .map(|(_, card)| card_bytes(card))
                            .sum::<usize>()
                }
                Self::Cards(_, cards) => {
                    cards.capacity() * mem::size_of::<Card>()
                        + cards.iter().map(card_bytes).sum::<usize>()
                }
                Self::Text(_, _, _, text) | Self::Rename(_, text) | Self::Draft(_, text, _) => {
                    text.capacity()
                }
                Self::TextMove(edits) => edits.iter().map(Edit::bytes).sum(),
                Self::Image(_, Some(path), _) => path.capacity(),
                _ => 0,
            }
    }
}

// Count the retained payload once on removal. Image pixels live outside the history.
fn card_bytes(card: &Card) -> usize {
    card.notice.capacity()
        + match &card.content {
            Content::Text(text) => text.capacity(),
            Content::Image(path) => path.as_ref().map_or(0, PathBuf::capacity),
            Content::Custom { kind, text, source } => {
                kind.capacity() + text.capacity() + source.as_ref().map_or(0, PathBuf::capacity)
            }
        }
}

fn chat_bytes(node: &Node) -> usize {
    fn message(m: &Message) -> usize {
        m.text.capacity()
            + m.in_reply_to.as_ref().map_or(0, String::capacity)
            + (m.images.capacity() + m.files.capacity()) * mem::size_of::<PathBuf>()
            + m.images
                .iter()
                .chain(&m.files)
                .map(PathBuf::capacity)
                .sum::<usize>()
    }
    let chat = &node.chat;
    let mut bytes = node.name.capacity()
        + message(&chat.draft)
        + node.queue.capacity() * mem::size_of::<Message>()
        + node.queue.iter().map(message).sum::<usize>()
        + chat.turns.capacity() * mem::size_of::<Arc<Turn>>();
    for turn in &chat.turns {
        bytes += mem::size_of::<Turn>()
            + message(&turn.question)
            + turn.guidance.capacity() * mem::size_of::<Message>()
            + turn.guidance.iter().map(message).sum::<usize>()
            + turn.agent.capacity()
            + turn.answer.as_ref().map_or(0, String::capacity)
            + turn.error.as_ref().map_or(0, String::capacity)
            + turn.steps.capacity() * mem::size_of::<Step>();
        for step in &turn.steps {
            bytes +=
                step.item.id.capacity() + step.item.title.capacity() + step.item.detail.capacity();
        }
    }
    bytes
}

#[derive(Clone, Copy)]
pub(super) enum Slot {
    Chat(usize),
    Card(usize),
}

#[derive(Default)]
pub(crate) struct History {
    undo: VecDeque<(Edit, usize)>,
    redo: VecDeque<(Edit, usize)>,
    bytes: usize,
    slots: HashMap<Uuid, Slot>,
    editing: Option<Editing>,
    pub(super) drop_editor: Option<Id>,
}

struct Editing {
    node: Uuid,
    widget: Id,
    untouched: bool,
    original: Option<Arc<String>>,
}

impl History {
    pub(super) fn next_is_text_move(&self, undo: bool) -> bool {
        let stack = if undo { &self.undo } else { &self.redo };
        matches!(stack.back(), Some((Edit::TextMove(_), _)))
    }

    pub(super) fn is_editing(&self, node: Uuid) -> bool {
        self.editing.as_ref().is_some_and(|e| e.node == node)
    }

    pub(super) fn record(&mut self, edit: Edit) {
        self.drop_editor = None;
        self.bytes -= self.redo.drain(..).map(|(_, bytes)| bytes).sum::<usize>();
        self.push(true, edit);
    }

    fn push(&mut self, undo: bool, edit: Edit) {
        let bytes = edit.bytes();
        // Keep a single oversized step undoable. Only evict from the far ends
        // so earlier operations never replay across a missing insertion/deletion.
        while self.bytes + bytes > MAX_BYTES || self.undo.len() + self.redo.len() >= MAX_STEPS {
            let Some((_, freed)) = self
                .stack(undo)
                .pop_front()
                .or_else(|| self.stack(!undo).pop_front())
            else {
                break;
            };
            self.bytes -= freed;
        }
        self.stack(undo).push_back((edit, bytes));
        self.bytes += bytes;
    }

    fn stack(&mut self, undo: bool) -> &mut VecDeque<(Edit, usize)> {
        if undo {
            &mut self.undo
        } else {
            &mut self.redo
        }
    }
}

pub(super) fn shortcut(ui: &Ui) -> Option<Key> {
    ui.input(|input| {
        if !input.focused || input.pointer.any_down() {
            return None;
        }
        input.events.iter().find_map(|event| match event {
            Event::Key {
                key: Key::Delete,
                modifiers: Modifiers::NONE,
                pressed: true,
                repeat: false,
                ..
            } => Some(Key::Delete),
            Event::Key {
                key: key @ (Key::Z | Key::Y),
                modifiers,
                pressed: true,
                repeat: false,
                ..
            } if modifiers.matches_exact(Modifiers::COMMAND) => Some(*key),
            _ => None,
        })
    })
}

impl Interaction {
    pub(super) fn track_editor(&mut self, id: Uuid, response: &egui::Response, empty: bool) {
        // A click on Cut temporarily moves keyboard focus to the menu button.
        if response.has_focus() || super::text_menu::draft_menu_open(&response.ctx, response.id) {
            self.editor = Some((id, response.id, empty && !response.changed()));
        }
    }
}

impl ProjectCanvas {
    pub(super) fn slot(&mut self, id: Uuid) -> Option<Slot> {
        let slots = &mut self.history.slots;
        if slots.len() != self.nodes.len() + self.cards.len() {
            slots.clear();
            slots.extend(
                self.nodes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (n.id, Slot::Chat(i))),
            );
            slots.extend(
                self.cards
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (c.id, Slot::Card(i))),
            );
        }
        slots.get(&id).copied()
    }

    fn note_text(&mut self, id: Uuid) -> Option<&str> {
        let Slot::Card(i) = self.slot(id)? else {
            return None;
        };
        match &self.cards[i].content {
            Content::Text(text) | Content::Custom { text, .. } => Some(text),
            Content::Image(_) => None,
        }
    }

    pub(super) fn finish_edits(&mut self, action: &mut Interaction) {
        if action.changed || action.editor.map(|e| e.1) != self.history.drop_editor {
            self.history.drop_editor = None;
        }
        // TextEdit handles individual keystrokes. After focus leaves a note, the
        // canvas can undo that editing session in one step.
        if self.history.editing.as_ref().map(|e| e.widget) != action.editor.map(|e| e.1) {
            if let Some(Editing {
                node,
                widget,
                original: Some(before),
                ..
            }) = self.history.editing.take()
            {
                if let Some(after) = self.note_text(node).filter(|text| *text != before.as_str()) {
                    // The editor already marked the project dirty on each change.
                    let edit = Edit::text(node, widget, &before, after);
                    self.history.record(edit);
                }
            }
            self.history.editing = action.editor.map(|(node, widget, untouched)| Editing {
                node,
                widget,
                untouched,
                original: action.note_start.take(),
            });
        } else if let (Some(active), Some((_, _, untouched))) =
            (&mut self.history.editing, action.editor)
        {
            active.untouched &= untouched;
        }
        for edit in action.edits.drain(..) {
            self.history.record(edit);
            action.changed = true;
        }
    }

    pub(super) fn remove_nodes(&mut self, ids: &[Uuid]) -> Option<Edit> {
        // Resolve the whole step before changing either collection. On redo a
        // previously idle chat may have started a job in the meantime.
        let mut chats = Vec::new();
        let mut cards = Vec::new();
        for &id in ids {
            match self.slot(id)? {
                Slot::Chat(i) if self.nodes[i].is_running() => return None,
                Slot::Chat(i) => chats.push(i),
                Slot::Card(i) => cards.push(i),
            }
        }
        if self
            .history
            .editing
            .as_ref()
            .is_some_and(|e| ids.contains(&e.node))
        {
            self.history.editing = None;
        }
        // Remove from the back so the original indices remain valid.
        fn take<T>(items: &mut Vec<T>, mut indices: Vec<usize>) -> Vec<(usize, T)> {
            indices.sort_unstable();
            indices.dedup();
            indices
                .into_iter()
                .rev()
                .map(|i| (i, items.remove(i)))
                .collect()
        }
        self.history.slots.clear();
        Some(Edit::Restore(
            take(&mut self.nodes, chats),
            take(&mut self.cards, cards),
        ))
    }

    pub(super) fn step_history(&mut self, ctx: &Context, key: Key) -> bool {
        let undo = key == Key::Z;
        // A move focuses its destination. Until the user types, Ctrl+Z still
        // belongs to the entire move, not the destination's empty text undoer.
        if undo && self.history.next_is_text_move(true) {
            if let Some(widget) = self.history.drop_editor.take() {
                ctx.memory_mut(|m| m.surrender_focus(widget));
                self.history.editing = None;
            }
        }
        if let Some(active) = &self.history.editing {
            // A newly created empty node takes focus automatically. Let Ctrl+Z
            // remove just that node, never a different node under the editor.
            if !undo
                || !active.untouched
                || !matches!(self.history.undo.back(), Some((Edit::Remove(ids), _)) if ids.as_slice() == [active.node])
            {
                return false;
            }
        }
        let Some((edit, bytes)) = self.history.stack(undo).pop_back() else {
            return false;
        };
        // Sending or editing a draft can invalidate a move. Keep the whole step
        // intact: undoing only the receiving end could erase the last copy.
        if let Edit::TextMove(steps) = &edit {
            let conflict = steps.iter().any(|step| match step {
                Edit::Draft(id, _, expected) => !matches!(
                    self.slot(*id), Some(Slot::Chat(i))
                    if egui::util::hash(&self.nodes[i].chat.draft.text) == *expected
                ),
                _ => false,
            });
            if conflict {
                self.history.stack(undo).push_back((edit, bytes));
                return false;
            }
        }
        self.history.bytes -= bytes;
        let Some(inverse) = self.apply_edit(ctx, edit, undo) else {
            return false;
        };
        self.history.push(!undo, inverse);
        true
    }

    pub(super) fn apply_edit(&mut self, ctx: &Context, edit: Edit, undo: bool) -> Option<Edit> {
        Some(match edit {
            Edit::Remove(ids) => {
                let Some(restore) = self.remove_nodes(&ids) else {
                    // A job may have started since the node was created.
                    self.history.push(undo, Edit::Remove(ids));
                    return None;
                };
                restore
            }
            Edit::Restore(nodes, cards) => {
                let mut ids = Vec::with_capacity(nodes.len() + cards.len());
                for (i, node) in nodes.into_iter().rev() {
                    ids.push(node.id);
                    self.nodes.insert(i, node);
                }
                for (i, card) in cards.into_iter().rev() {
                    ids.push(card.id);
                    self.cards.insert(i, card);
                }
                self.history.slots.clear();
                Edit::Remove(ids)
            }
            Edit::Cards(range, cards) => {
                // A multi-image paste inserts a contiguous run in a single step.
                let next = range.start..range.start + cards.len();
                let removed = self.cards.splice(range, cards).collect();
                self.history.slots.clear();
                Edit::Cards(next, removed)
            }
            Edit::Move(id, mut position) => {
                match self.slot(id) {
                    Some(Slot::Chat(i)) => {
                        mem::swap(self.nodes[i].position.as_mut().unwrap(), &mut position)
                    }
                    Some(Slot::Card(i)) => mem::swap(&mut self.cards[i].position, &mut position),
                    None => return None,
                }
                Edit::Move(id, position)
            }
            Edit::Fold(id) => {
                match self.slot(id) {
                    Some(Slot::Chat(i)) => {
                        let chat = &mut self.nodes[i];
                        chat.collapsed = !chat.collapsed;
                        chat.runtime.focus_editor = false;
                    }
                    Some(Slot::Card(i)) => {
                        let card = &mut self.cards[i];
                        card.collapsed = !card.collapsed;
                        card.focus = false;
                    }
                    None => return None,
                }
                Edit::Fold(id)
            }
            Edit::Rename(id, mut name) => {
                let Some(Slot::Chat(i)) = self.slot(id) else {
                    return None;
                };
                mem::swap(&mut self.nodes[i].name, &mut name);
                Edit::Rename(id, name)
            }
            Edit::Text(id, editor, range, text) => {
                let Some(Slot::Card(i)) = self.slot(id) else {
                    return None;
                };
                let (Content::Text(current) | Content::Custom { text: current, .. }) =
                    &mut self.cards[i].content
                else {
                    return None;
                };
                let inverse = current[range.clone()].to_owned();
                let next = range.start..range.start + text.len();
                Arc::make_mut(current).replace_range(range, &text);
                ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(editor));
                Edit::Text(id, editor, next, inverse)
            }
            Edit::Draft(id, mut text, _) => {
                let Slot::Chat(i) = self.slot(id)? else {
                    return None;
                };
                let node = &mut self.nodes[i];
                mem::swap(&mut node.chat.draft.text, &mut text);
                node.runtime.draft_height = 0.0;
                ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(Node::draft_id(id)));
                Edit::Draft(id, text, egui::util::hash(&node.chat.draft.text))
            }
            Edit::TextMove(edits) => {
                let inverse = edits
                    .into_iter()
                    .rev()
                    .map(|step| self.apply_edit(ctx, step, undo))
                    .collect::<Option<Vec<_>>>()?;
                Edit::TextMove(inverse)
            }
            Edit::Image(id, mut path, mut collapsed) => {
                if let Some(Slot::Card(i)) = self.slot(id) {
                    let card = &mut self.cards[i];
                    if let Content::Image(current) = &mut card.content {
                        mem::swap(current, &mut path);
                        mem::swap(&mut card.collapsed, &mut collapsed);
                        card.notice.clear();
                        card.focus = false;
                    }
                }
                Edit::Image(id, path, collapsed)
            }
        })
    }
}
