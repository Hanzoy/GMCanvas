use super::{cards, history, menus, text_drag, Card, ChatContext, Edit, Interaction, Node, HEADER};
use crate::{
    agents::{Agent, Settings},
    attachments, controls, glass,
    viewport::Viewport,
    ProjectCanvas,
};
use eframe::egui::{
    self, vec2, Area, CursorIcon, Key, Pos2, Rect, Response, Sense, Ui, UiBuilder, Vec2,
};
use std::{collections::HashSet, path::Path};
use uuid::Uuid;

pub(super) fn safe_rect(board: Rect, available: Rect) -> Rect {
    available
        .shrink(controls::EDGE_INSET)
        .with_min_y(controls::tool_controls_rect(board, available).bottom() + 8.0)
        .with_max_y(controls::view_controls_rect(available).top() - 8.0)
}

pub(super) fn chat_size(safe: Rect, settings: &Settings) -> Vec2 {
    let chat = settings.node_plugins.get("chat").unwrap();
    vec2(
        safe.width().min(chat.width.unwrap_or(544.0).max(320.0)),
        safe.height().min(chat.height.unwrap_or(662.0).max(260.0)),
    )
}

impl ProjectCanvas {
    pub(super) fn add_chat(
        &mut self,
        settings: &Settings,
        agent: Agent,
        position: [f64; 2],
        text: Option<String>,
        focus: bool,
    ) -> Uuid {
        let mut node = Node::new(settings.new_conversation(agent));
        node.chat.draft.text =
            text.unwrap_or_else(|| settings.node_plugins.get("chat").unwrap().initial_text());
        node.position = Some(position);
        node.runtime.focus_editor = focus;
        let id = node.id;
        self.history.record(Edit::Remove(vec![id]));
        self.nodes.push(node);
        id
    }

    pub(super) fn add_cards(&mut self, cards: Vec<Card>) {
        let start = self.cards.len();
        let edit = match cards.as_slice() {
            [] => return,
            [card] => Edit::Remove(vec![card.id]),
            _ => Edit::Cards(start..start + cards.len(), Vec::new()),
        };
        self.cards.extend(cards);
        self.history.record(edit);
    }

    pub(super) fn delete_nodes(&mut self, ids: &[Uuid]) -> bool {
        let Some(restore) = self.remove_nodes(ids) else {
            return false;
        };
        self.box_selection.clear();
        self.history.record(restore);
        true
    }

    pub(crate) fn show_chats(
        &mut self,
        ui: &mut Ui,
        available: Rect,
        root: &Path,
        settings: &Settings,
        settings_ui: &mut crate::agent_settings::State,
        settings_open: bool,
    ) -> Interaction {
        let mut action = Interaction::default();
        // The preview modal blocks widgets and animates its own backdrop.
        // Only block raw canvas input here: disabling widgets also grays them out.
        let blocked = settings_open || ui.memory(|m| m.top_modal_layer().is_some());
        let shortcut = if blocked || ui.memory(|m| m.any_popup_open()) {
            None
        } else {
            history::shortcut(ui)
        };
        let board = ui.max_rect();
        let safe = safe_rect(board, available);
        let registry = &settings.node_plugins;
        let chat = registry.get("chat").unwrap();
        let size = chat_size(safe, settings);
        let center = egui::pos2(
            board.center().x.max(safe.left() + size.x * 0.5),
            safe.center().y,
        );
        let (add_at, paste_at, hand, marquee) = if blocked {
            (None, None, false, None)
        } else {
            let (click, paste, hand, marquee) = self.interact_canvas(ui);
            let add = menus::add_node_menu(ui, click, &self.view, settings, &mut action);
            (add, paste, hand, marquee)
        };
        text_drag::begin(ui, blocked || ui.memory(|m| m.any_popup_open()), hand);
        // Migrate the old composer where it is visible on this window's first layout.
        let initial = self.view.screen_to_world(center - size * 0.5, board);
        let zoom = self.view.zoom();
        let right_click = ui.input(|i| {
            i.pointer
                .interact_pos()
                .filter(|_| i.pointer.secondary_clicked())
        });
        for node in &mut self.nodes {
            action.changed |= node.position.is_none();
            let (mut expanded, input_height) = node.heights(size.y);
            if chat.custom_view() && !node.runtime.menu.native {
                expanded = (expanded + 32.0).min(size.y);
            }
            let frame = NodeFrame::new(
                ui,
                &self.view,
                node.id,
                *node.position.get_or_insert(initial),
                vec2(size.x, expanded),
                HEADER,
                node.collapsed,
            );
            let selected = frame.selected(ui, node.id, marquee, &mut self.box_selection);
            if !blocked {
                let target = menus::Target::Chat {
                    running: node.is_running(),
                };
                if selected && shortcut == Some(Key::Delete) && !node.is_running() {
                    action.remove.push(node.id);
                }
                let click = frame.menu_click(ui.ctx(), right_click, false);
                node.runtime
                    .menu
                    .show(ui, node.id, click, target, chat.custom_view(), &mut action);
            }
            frame.show(ui, &mut self.view, settings_open, hand, selected, |ui| {
                node.show(
                    ui,
                    expanded,
                    ChatContext {
                        root,
                        zoom,
                        input_height,
                        settings,
                        settings_ui,
                        models: &mut self.models,
                    },
                    &mut action,
                );
            });
        }
        for card in &mut self.cards {
            let def = registry.get(card.content.kind());
            let expanded = card.size(ui.ctx(), safe.size(), registry);
            let frame = NodeFrame::new(
                ui,
                &self.view,
                card.id,
                card.position,
                expanded,
                cards::HEADER,
                card.collapsed,
            );
            let selected = frame.selected(ui, card.id, marquee, &mut self.box_selection);
            if !blocked {
                if selected && shortcut == Some(Key::Delete) {
                    action.remove.push(card.id);
                }
                let click = frame.menu_click(ui.ctx(), right_click, card.is_image());
                card.actions(ui, click, def, &mut action);
            }
            let editing = self.history.is_editing(card.id);
            frame.show(ui, &mut self.view, settings_open, hand, selected, |ui| {
                card.show(ui, expanded.y, editing, def, root, &mut action);
            });
        }
        let selection = text_drag::finish(ui, |pos| text_drag::Destination::Blank {
            position: self.view.screen_to_world(pos, board),
            width: cards::Content::Text(Default::default()).width(registry, safe.width()),
        });
        if selection.is_some() {
            ui.memory_mut(|m| m.stop_text_input());
            action.editor = None;
        }
        self.finish_edits(&mut action);
        // Editors have already claimed drops on their own layer.
        let dropped = (!blocked
            && !ui.memory(|m| m.any_popup_open())
            && ui.input(|i| !i.raw.dropped_files.is_empty()))
        .then(|| attachments::drop_position(ui, board))
        .flatten();
        let mut import = dropped.map(|pos| {
            (
                self.view.screen_to_world(pos, board),
                attachments::dropped_paths(ui).map(attachments::CanvasPaste::Files),
            )
        });
        if let Some((kind, [x, y])) = add_at {
            match kind {
                menus::Add::Chat(agent) => {
                    let pos = [x - f64::from(size.x) * 0.5, y - f64::from(HEADER) * 0.5];
                    self.add_chat(settings, agent, pos, None, true);
                }
                menus::Add::Card(content) => {
                    let width = content.width(registry, safe.width());
                    let card = Card::new(content, [x, y], width);
                    self.add_cards(vec![card]);
                }
                menus::Add::Files => {
                    let Some(paths) = rfd::FileDialog::new()
                        .set_title("从文件添加节点")
                        .pick_files()
                    else {
                        return action;
                    };
                    import = Some(([x, y], Ok(attachments::CanvasPaste::Files(paths))));
                }
            }
            self.hand = false;
            action.changed = true;
            ui.ctx().request_repaint();
        } else if !action.remove.is_empty() {
            if self.delete_nodes(&action.remove) {
                action.changed = true;
                ui.ctx().request_repaint();
            }
        } else if let Some(key @ (Key::Z | Key::Y)) = shortcut {
            if self.step_history(ui.ctx(), key) {
                self.box_selection.clear();
                action.changed = true;
                ui.ctx().request_repaint();
            }
        } else if let Some(selection) = selection {
            match selection {
                text_drag::Drop::Copy(pos, text) => {
                    import = Some((
                        self.view.screen_to_world(pos, board),
                        Ok(attachments::CanvasPaste::Selection(text)),
                    ));
                }
                text_drag::Drop::Move(id, range, value, target) => {
                    let length = range.len();
                    if self
                        .move_text(ui.ctx(), id, range, Some(&value), target)
                        .is_ok()
                    {
                        if let text_drag::Destination::Editor { node, index } = target {
                            self.focus_drop(ui.ctx(), node, index + length);
                        }
                        self.box_selection.clear();
                        self.hand = false;
                        action.changed = true;
                        ui.ctx().request_repaint();
                    }
                }
            }
        } else if let Some(pos) = paste_at.filter(|_| action.editor.is_none()) {
            import = Some((
                self.view.screen_to_world(pos, board),
                attachments::canvas_paste(ui),
            ));
        }
        if let Some((position, paths)) = import {
            match paths.and_then(|input| cards::import(ui, input, position, safe.width(), registry))
            {
                Ok(cards) if !cards.is_empty() => {
                    self.box_selection.clear();
                    self.add_cards(cards);
                    self.hand = false;
                    action.changed = true;
                    ui.ctx().request_repaint();
                }
                Ok(_) => {}
                Err(error) => {
                    rfd::MessageDialog::new()
                        .set_title("无法添加节点")
                        .set_description(error)
                        .set_level(rfd::MessageLevel::Warning)
                        .show();
                }
            }
        }
        action
    }
}

struct NodeFrame {
    layer: egui::LayerId,
    local: Rect,
    header: Rect,
    clip: Rect,
}

impl NodeFrame {
    fn new(
        ui: &Ui,
        view: &Viewport,
        id: Uuid,
        position: [f64; 2],
        size: Vec2,
        header: f32,
        collapsed: bool,
    ) -> Self {
        let ctx = ui.ctx();
        let board = ui.max_rect();
        let pos = view.world_to_screen(position, board);
        let scale = view.zoom() as f32;
        let transform = egui::emath::TSTransform::new(pos.to_vec2(), scale);
        let layer = node_layer(id);
        ctx.set_transform_layer(layer, transform);
        let progress = ctx.animate_bool_with_time(layer.id.with("expanded"), !collapsed, 0.18);
        let height = egui::lerp(header..=size.y, progress);
        let local = Rect::from_min_size(Pos2::ZERO, vec2(size.x, height));
        Self {
            layer,
            local,
            header: local.with_max_y(header),
            clip: transform.inverse() * board,
        }
    }

    fn selected(
        &self,
        ui: &Ui,
        id: Uuid,
        marquee: Option<Rect>,
        selection: &mut HashSet<Uuid>,
    ) -> bool {
        if let Some(rect) = marquee {
            let transform = ui
                .ctx()
                .layer_transform_to_global(self.layer)
                .unwrap_or_default();
            if rect.intersects(transform * self.local) {
                selection.insert(id);
            }
        }
        selection.contains(&id) || ui.memory(|m| m.has_focus(header_id(self.layer)))
    }

    fn menu_click(
        &self,
        ctx: &egui::Context,
        click: Option<Pos2>,
        whole_node: bool,
    ) -> Option<Pos2> {
        click.filter(|&pos| {
            if !ctx.rect_contains_pointer(self.layer, self.local) {
                return false;
            }
            // Keep text editing and header controls separate from the node menu.
            let inverse = ctx
                .layer_transform_from_global(self.layer)
                .unwrap_or_default();
            let rim = (10.0 * inverse.scaling).clamp(7.0, 12.0);
            whole_node
                || !self.local.shrink(rim).contains(inverse * pos)
                || ctx
                    .read_response(header_id(self.layer))
                    .is_some_and(|handle| handle.secondary_clicked())
        })
    }

    fn show(
        self,
        ui: &Ui,
        view: &mut Viewport,
        blocked: bool,
        hand: bool,
        selected: bool,
        contents: impl FnOnce(&mut Ui),
    ) {
        let Self {
            layer,
            local,
            header,
            clip,
        } = self;
        if !local.expand(20.0).intersects(clip) {
            return;
        }
        Area::new(layer.id)
            .order(layer.order)
            .fixed_pos(Pos2::ZERO)
            .default_size(local.size())
            .constrain(false)
            .movable(false)
            .fade_in(false)
            .interactable(!blocked)
            .sense(Sense::click_and_drag() - Sense::focusable_noninteractive())
            .show(ui.ctx(), |ui| {
                ui.set_clip_rect(clip);
                ui.set_min_size(local.size());
                ui.set_max_size(local.size());
                glass::surface(ui, local, 21, None);
                if selected {
                    let colors = super::Palette::from_visuals(ui.visuals());
                    ui.painter()
                        .rect_filled(header.shrink(5.0), 16, colors.selection);
                }
                if blocked {
                    ui.disable();
                }
                contents(ui);
                if hand {
                    let pan = ui
                        .interact(
                            local,
                            layer.id.with("pan"),
                            Sense::click_and_drag() - Sense::focusable_noninteractive(),
                        )
                        .on_hover_cursor(CursorIcon::Grab);
                    if pan.dragged_by(egui::PointerButton::Primary) {
                        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                        view.pan(pan.drag_delta() * view.zoom() as f32);
                        ui.ctx().request_repaint();
                    }
                }
            });
    }
}

fn node_layer(id: Uuid) -> egui::LayerId {
    egui::LayerId::new(egui::Order::Background, egui::Id::new(("chat_node", id)))
}

pub(super) fn header_focused(ui: &Ui, id: Uuid) -> bool {
    ui.memory(|m| m.has_focus(header_id(node_layer(id))))
}

// Area reserves layer.id.with("move") for its own non-focusable background.
pub(super) fn header_id(layer: egui::LayerId) -> egui::Id {
    layer.id.with("node_header")
}

pub(super) fn move_node(
    handle: &Response,
    id: Uuid,
    position: &mut [f64; 2],
    collapsed: &mut bool,
    focus: &mut bool,
    action: &mut Interaction,
) {
    let start = handle.id.with("drag_start");
    let dragging_started = handle.drag_started_by(egui::PointerButton::Primary);
    if handle.clicked() || dragging_started {
        *focus = false;
        handle.request_focus();
        handle.ctx.request_repaint();
    }
    if dragging_started {
        handle.ctx.data_mut(|d| d.insert_temp(start, *position));
    }
    if handle.dragged_by(egui::PointerButton::Primary) {
        handle.ctx.memory_mut(|m| m.close_popup());
        handle.ctx.set_cursor_icon(CursorIcon::Grabbing);
        let delta = handle.drag_delta();
        position[0] += f64::from(delta.x);
        position[1] += f64::from(delta.y);
        action.changed |= delta != Vec2::ZERO;
        handle.ctx.request_repaint();
    }
    if handle.drag_stopped() {
        if let Some(from) = handle.ctx.data_mut(|d| d.remove_temp::<[f64; 2]>(start)) {
            if from != *position {
                action.edits.push(Edit::Move(id, from));
            }
        }
    }
    if handle.double_clicked() {
        action.edits.push(Edit::Fold(id));
        *collapsed = !*collapsed;
        handle.ctx.request_repaint();
    }
}

pub(super) fn body(ui: &mut Ui, header: f32, expanded: f32, collapsed: bool) -> Option<Ui> {
    let bounds = ui.max_rect();
    if bounds.height() <= header {
        return None;
    }
    let body = bounds
        .with_min_y(bounds.top() + header)
        .with_max_y(bounds.top() + expanded);
    let mut content = ui.new_child(UiBuilder::new().id_salt("body").max_rect(body));
    content.set_clip_rect(ui.clip_rect().intersect(bounds.shrink(1.0)));
    if collapsed || bounds.height() < expanded - 0.1 {
        content
            .multiply_opacity(((bounds.height() - header) / (expanded - header)).clamp(0.0, 1.0));
        content.disable();
    }
    Some(content)
}
