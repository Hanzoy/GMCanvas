use super::{
    board,
    cards::{self, Content},
    history::Slot,
    images, menus,
    text_drag::Destination,
    Card, Edit, Interaction,
};
use crate::{
    agents::{self, Agent, CodexPermission, GeneratedImage, Settings},
    attachments::{self, CanvasPaste},
    canvas_actions::{Access, Action, Call},
    controls,
    shell::Layout,
    CanvasApp, ProjectCanvas,
};
use eframe::egui::{self, vec2, Key, Rect, TextBuffer, Ui};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

impl CanvasApp {
    pub(crate) fn handle_canvas_call(
        &mut self,
        ui: &Ui,
        layout: &Layout,
        frame: &mut eframe::Frame,
        root: &Path,
        source: Uuid,
        mut call: Call,
    ) {
        if call.reply.is_closed() {
            return;
        }
        let result = self
            .authorize(root, source, &mut call, frame)
            .and_then(|()| {
                if call.reply.is_closed() {
                    return Err("请求已取消".into());
                }
                use Action::*;
                match call.action {
                    ChatConnections { id } => {
                        let canvas = self.canvases.get(root).ok_or("项目已关闭")?;
                        let node = canvas
                            .nodes
                            .iter()
                            .find(|node| node.id == id)
                            .ok_or("需要会话节点")?;
                        Ok(node.chat_connections(ui, &self.agents, &mut self.settings_ui))
                    }
                    Settings { .. }
                    | Appearance { .. }
                    | Agents {}
                    | Accounts { .. }
                    | AccountDefault { .. }
                    | Balance { .. }
                    | AccountRemark { .. }
                    | AgentConfig { .. }
                    | Refresh {}
                    | InstallPlugin { .. }
                    | RemovePlugin { .. }
                    | Sidebar { .. }
                    | Projects {}
                    | ReorderProject { .. }
                    | OpenProject { .. }
                    | Home {} => self.app_action(call.action, ui, layout, frame),
                    action => {
                        let canvas = self.canvases.get_mut(root).ok_or("项目已关闭")?;
                        let dirty = !matches!(
                            action,
                            State {}
                                | ReadNode { .. }
                                | ChatRead { .. }
                                | ChatModels { .. }
                                | Select { .. }
                                | NativeView { .. }
                                | Preview { .. }
                                | PreviewView { .. }
                                | PreviewClose {}
                        );
                        let result =
                            canvas.canvas_action(action, source, ui, layout, root, &self.agents)?;
                        if dirty {
                            self.store.mark(root);
                        }
                        Ok(result)
                    }
                }
            });
        if result.is_ok() {
            ui.ctx().request_repaint();
        }
        let _ = call.reply.send(result);
    }

    fn authorize(
        &self,
        root: &Path,
        source: Uuid,
        call: &mut Call,
        frame: &eframe::Frame,
    ) -> Result<(), String> {
        if self.active.as_deref() != Some(root) {
            return Err("用户已离开发起请求的项目，请切回该项目后重试".into());
        }
        let canvas = &self.canvases[root];
        let node = canvas
            .nodes
            .iter()
            .find(|n| n.id == source)
            .ok_or("会话已关闭")?;
        let job = node
            .runtime
            .job
            .as_ref()
            .filter(|j| !j.worker.is_stopping())
            .ok_or("会话已停止")?;
        let (_, access, help) = call.action.spec();
        let api = node.chat.agent == Agent::Api;
        if !api && job.permission == CodexPermission::ReadOnly && access != Access::Read {
            return Err("当前会话只读，不能执行该操作".into());
        }
        if matches!(call.action, Action::ChatSend { id } | Action::ChatStop { id } | Action::ChatRetry { id } if id == source)
        {
            return Err("不能向发起工具调用的会话自身发送、重试或停止".into());
        }
        // A history step can move private draft text just like a direct request.
        let text_move = match call.action {
            Action::Undo {} => canvas.history.next_is_text_move(true),
            Action::Redo {} => canvas.history.next_is_text_move(false),
            _ => false,
        };
        if api || access == Access::Confirm || text_move {
            let mut args = json!(&call.action);
            let fields = args.as_object_mut().unwrap();
            fields.retain(|key, v| key != "action" && !v.is_null());
            let mut detail = fields
                .iter()
                .map(|(k, v)| format!("{k} = {v}"))
                .collect::<Vec<_>>()
                .join("\n");
            if let Action::Balance {
                agent, connection, ..
            }
            | Action::AccountDefault { agent, connection } = &call.action
            {
                let target = self
                    .agents
                    .targets()
                    .find(|a| a.id() == *agent)
                    .ok_or("未找到 Agent")?;
                let name = if connection == "auto"
                    && matches!(call.action, Action::AccountDefault { .. })
                {
                    "自动选择".to_owned()
                } else {
                    self.agents
                        .connections(&target)
                        .find(|c| c.id() == *connection)
                        .ok_or("未找到指定连接")?
                        .destination()
                };
                detail = format!("{} · {name}\n{detail}", self.agents.name(&target));
            }
            if let Action::AccountRemark {
                agent, connection, ..
            } = &call.action
            {
                let target = self
                    .agents
                    .local
                    .get(agent)
                    .into_iter()
                    .flat_map(|local| &local.accounts)
                    .map(menus::Connection::Account)
                    .chain(self.agents.providers.iter().map(menus::Connection::Api))
                    .find(|item| item.id() == *connection)
                    .ok_or("未找到要修改备注的账号")?;
                detail = format!("目标账号  {}\n{detail}", target.destination());
            }
            if let Action::MoveText {
                id,
                target,
                index,
                position,
                ..
            } = &call.action
            {
                if target.is_some() && position.is_some() {
                    return Err("移到已有节点时不能指定 position".into());
                }
                if target.is_none() && index.is_some() {
                    return Err("指定 index 时需要目标节点 target".into());
                }
                let describe = |id: Uuid| -> Result<String, String> {
                    if canvas.history.is_editing(id) {
                        return Err("用户正在编辑来源或目标节点".into());
                    }
                    if let Some(chat) = canvas.nodes.iter().find(|n| n.id == id) {
                        let title = if chat.name.is_empty() {
                            chat.runtime.auto_title.as_deref().unwrap_or("新会话")
                        } else {
                            &chat.name
                        };
                        return Ok(format!(
                            "{} 草稿「{title:.32}」",
                            self.agents.name(&chat.chat.agent)
                        ));
                    }
                    if canvas
                        .cards
                        .iter()
                        .any(|c| c.id == id && matches!(c.content, Content::Text(_)))
                    {
                        return Ok("文字节点".into());
                    }
                    Err("只能在本项目的文字节点和会话草稿之间移动文字".into())
                };
                let from = describe(*id)?;
                let to = target
                    .map(describe)
                    .transpose()?
                    .unwrap_or_else(|| "新建文字节点".into());
                detail = format!("来源  {from}\n移至  {to}\n{detail}");
            } else if text_move {
                detail = "这一步会移动文字，可能改动未发送的草稿。".into();
            } else if let Some(id) = fields
                .get("id")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<Uuid>().ok())
            {
                if let Some(target) = canvas.nodes.iter().find(|node| node.id == id) {
                    detail = format!(
                        "{}\n{detail}",
                        target.chat_confirmation(&call.action, job.permission, &self.agents)?
                    );
                }
            }
            let detail = agents::redact(&detail);
            let cut = detail.floor_char_boundary(960);
            let preview = &detail[..cut];
            let more = if cut < detail.len() { "…" } else { "" };
            let confirmed = rfd::MessageDialog::new()
                .set_parent(frame)
                .set_title("GMCanvas · 确认 AI 操作")
                .set_description(format!("{} 请求执行以下操作，结果会返回给模型。\n\n{help}\n{preview}{more}\n\n是否允许这一次操作？", self.agents.name(&node.chat.agent)))
                .set_buttons(rfd::MessageButtons::YesNo).show();
            if confirmed != rfd::MessageDialogResult::Yes {
                return Err("用户未允许此操作".into());
            }
        }
        if call.reply.is_closed() {
            return Err("请求已取消".into());
        }
        // Never probe the filesystem before approval. Reject remote/device paths
        // and lexical escapes first, then check again after resolving links.
        let scoped = api || job.permission != CodexPermission::FullAccess;
        let resolve = |path: &mut PathBuf, in_project: bool| -> Result<(), String> {
            let input = root.join(&*path);
            local_path(&input)?;
            if in_project {
                let visible = PathBuf::from(crate::home::display_path(&input));
                let base = PathBuf::from(crate::home::display_path(root));
                if !visible.starts_with(&base)
                    || visible
                        .components()
                        .any(|c| c == std::path::Component::ParentDir)
                {
                    return Err("请先将文件保存到本项目内，再导入画布".into());
                }
            }
            let canonical = input.canonicalize().map_err(|_| "找不到指定的本地文件")?;
            local_path(&canonical)?;
            if in_project && !canonical.starts_with(root) {
                return Err("请先将文件保存到本项目内，再导入画布".into());
            }
            *path = canonical;
            Ok(())
        };
        match &mut call.action {
            Action::Import { paths, .. }
            | Action::ChatDraft {
                paths: Some(paths), ..
            } => {
                for path in paths {
                    resolve(path, scoped)?;
                }
            }
            Action::SetImage { path, .. } | Action::InstallPlugin { path } => {
                resolve(path, scoped)?
            }
            Action::OpenProject { path, enabled } => {
                resolve(path, scoped && enabled.unwrap_or(false))?
            }
            _ => {}
        }
        Ok(())
    }
}

fn local_path(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return Err("只支持本机磁盘上的文件".into());
        }
    }
    if !path.is_absolute() {
        return Err("请提供本地绝对路径或项目相对路径".into());
    }
    Ok(())
}

impl ProjectCanvas {
    fn bounds(&self, ui: &Ui, safe: Rect, settings: &Settings) -> Vec<(Uuid, Rect)> {
        let size = board::chat_size(safe, settings);
        let chats = self.nodes.iter().filter_map(|node| {
            let [x, y] = node.position?;
            let h = if node.collapsed {
                super::HEADER
            } else {
                node.heights(size.y).0
            };
            Some((
                node.id,
                Rect::from_min_size(egui::pos2(x as f32, y as f32), vec2(size.x, h)),
            ))
        });
        let cards = self.cards.iter().map(|card| {
            let [x, y] = card.position;
            let mut size = card.size(ui.ctx(), safe.size(), &settings.node_plugins);
            if card.collapsed {
                size.y = cards::HEADER;
            }
            (
                card.id,
                Rect::from_min_size(egui::pos2(x as f32, y as f32), size),
            )
        });
        chats.chain(cards).collect()
    }

    fn canvas_action(
        &mut self,
        action: Action,
        source: Uuid,
        ui: &Ui,
        layout: &Layout,
        root: &Path,
        settings: &Settings,
    ) -> Result<Value, String> {
        use Action::*;
        let safe = board::safe_rect(layout.board, layout.content);
        let center = self.view.screen_to_world(safe.center(), layout.board);
        let registry = &settings.node_plugins;
        let ctx = ui.ctx();
        let missing = "未找到该节点";
        let slot = |canvas: &mut Self, id| canvas.slot(id).ok_or(missing);
        let placement = |canvas: &Self, width: f32, height: f32| {
            let mut bounds = canvas.bounds(ui, safe, settings);
            let start = egui::pos2(
                center[0] as f32 - width * 0.5,
                center[1] as f32 - height * 0.5,
            );
            let origin = bounds
                .iter()
                .find(|(id, _)| *id == source)
                .map_or(start, |(_, r)| r.right_top() + vec2(24.0, 0.0));
            let mut rect = Rect::from_min_size(origin, vec2(width, height));
            // Never move the viewport or place a new node on top of the conversation.
            bounds.sort_unstable_by(|a, b| a.1.left().total_cmp(&b.1.left()));
            for (_, other) in bounds {
                if other.intersects(rect) {
                    rect = Rect::from_min_size(
                        egui::pos2(other.right() + 24.0, rect.top()),
                        rect.size(),
                    );
                }
            }
            [f64::from(rect.left()), f64::from(rect.top())]
        };
        match action {
            State {} => {
                let bounds = self.bounds(ui, safe, settings);
                let nodes = bounds.iter().map(|&(id, rect)| {
                    let selected = self.box_selection.contains(&id) || board::header_focused(ui,id);
                    let mut item = json!({"id":id,"position":[rect.left(),rect.top()],"size":[rect.width(),rect.height()],"selected":selected});
                    match self.slot(id) {
                        Some(Slot::Chat(i)) => {
                            let n = &self.nodes[i];
                            item["kind"] = json!("chat");
                            item["agent"] = json!(n.chat.agent.id());
                            item["running"] = json!(n.is_running());
                            item["collapsed"] = json!(n.collapsed);
                            if !n.name.is_empty() { item["name"] = json!(agents::redact(&n.name)); }
                        }
                        Some(Slot::Card(i)) => {
                            item["kind"] = json!(self.cards[i].content.kind());
                            item["collapsed"] = json!(self.cards[i].collapsed);
                        }
                        None => {}
                    }
                    item
                }).collect::<Vec<_>>();
                let count = self
                    .nodes
                    .iter()
                    .find(|n| n.id == source)
                    .and_then(|n| n.runtime.job.as_ref())
                    .map_or(0, |j| j.generated_images.len());
                return Ok(
                    json!({"source":source, "view":self.view, "hand":self.hand, "nodes":nodes,
                    "visible":[self.view.screen_to_world(safe.min, layout.board),self.view.screen_to_world(safe.max, layout.board)],
                    "generated_images":count, "kinds":registry.nodes().map(|n| &n.id).collect::<Vec<_>>() }),
                );
            }
            ReadNode { id } => {
                let Slot::Card(i) = slot(self, id)? else {
                    return Err("请用 chat_read 读取会话".into());
                };
                return Ok(match &self.cards[i].content {
                    Content::Text(text) | Content::Custom { text, .. } => {
                        json!({"id":id,"text":agents::redact(text)})
                    }
                    Content::Image(path) => json!({"id":id,"path":path}),
                });
            }
            Create {
                kind,
                text,
                agent,
                position,
            } => {
                let def = registry
                    .get(&kind)
                    .ok_or("未安装此节点类型，请用 state 查看 kinds")?;
                let (id, position) = if kind == "chat" {
                    let agent = menus::available_agents(settings)
                        .into_iter()
                        .find(|a| agent.as_ref().is_none_or(|id| a.id() == *id))
                        .ok_or("没有匹配的可用 Agent")?;
                    let size = board::chat_size(safe, settings);
                    let pos = position.unwrap_or_else(|| placement(self, size.x, size.y));
                    (self.add_chat(settings, agent, pos, text, false), pos)
                } else {
                    if agent.is_some() {
                        return Err("仅会话节点可指定 Agent".into());
                    }
                    let mut content = Content::new(def);
                    if let Some(value) = text {
                        match &mut content {
                            Content::Text(t) | Content::Custom { text: t, .. } => {
                                *t = Arc::new(value)
                            }
                            Content::Image(_) => return Err("请使用 import 导入图片文件".into()),
                        }
                    }
                    let width = content.width(registry, safe.width());
                    let mut card = Card::new(content, [0.0; 2], width);
                    let pos = position.unwrap_or_else(|| {
                        placement(self, width, card.size(ctx, safe.size(), registry).y)
                    });
                    card.position = pos;
                    card.focus = false;
                    let id = card.id;
                    self.add_cards(vec![card]);
                    (id, pos)
                };
                return Ok(json!({"id":id,"kind":kind,"position":position}));
            }
            Import { position, .. } | ImportGenerated { position, .. } => {
                let input = match action {
                    Import { paths, .. } => CanvasPaste::Files(paths),
                    ImportGenerated { index, .. } => {
                        let job = self
                            .nodes
                            .iter()
                            .find(|n| n.id == source)
                            .and_then(|n| n.runtime.job.as_ref())
                            .ok_or("会话已结束")?;
                        let image = match index {
                            Some(i) => job.generated_images.get(i),
                            None => job.generated_images.last(),
                        }
                        .ok_or("本轮没有对应的生成图。可将图片保存到项目内，再调用 import")?;
                        let path = match image {
                            GeneratedImage::File(path) => {
                                local_path(path)?;
                                if !attachments::is_image(path) {
                                    return Err("已生成的图片文件不可用".into());
                                }
                                attachments::import_image(path)?
                            }
                            GeneratedImage::Inline(data) => attachments::import_generated(data)?,
                        };
                        CanvasPaste::Image(path)
                    }
                    _ => unreachable!(),
                };
                let mut cards = cards::import(ui, input, [0.0; 2], safe.width(), registry)?;
                let first = cards.first().ok_or("请选择至少一个文件")?.position;
                let pos = position.unwrap_or_else(|| {
                    let mut size = egui::Vec2::ZERO;
                    for c in &cards {
                        let s = c.size(ctx, safe.size(), registry);
                        size.x = (c.position[0] - first[0]) as f32 + s.x;
                        size.y = size.y.max(s.y);
                    }
                    placement(self, size.x, size.y)
                });
                let mut added = Vec::new();
                for card in &mut cards {
                    card.position = [pos[0] + (card.position[0] - first[0]), pos[1]];
                    added.push(
                        json!({"id":card.id, "kind":card.content.kind(), "position":card.position}),
                    );
                }
                self.add_cards(cards);
                return Ok(json!({"nodes":added}));
            }
            SetText { id, text, index } => {
                if self.history.is_editing(id) {
                    return Err("用户正在编辑此节点".into());
                }
                let Slot::Card(i) = slot(self, id)? else {
                    return Err("请用 chat_draft 修改草稿".into());
                };
                let (Content::Text(current) | Content::Custom { text: current, .. }) =
                    &mut self.cards[i].content
                else {
                    return Err("此节点没有文字内容".into());
                };
                let text = if let Some(index) = index {
                    let mut updated = String::with_capacity(current.len() + text.len());
                    updated.push_str(current);
                    updated.insert_text(&text, index);
                    updated
                } else {
                    text
                };
                if **current != text {
                    if let Some(edit) = Card::replace_text(ctx, id, current, text, false) {
                        self.history.record(edit);
                    }
                }
            }
            MoveText {
                id,
                start,
                end,
                target,
                index,
                position,
            } => {
                let to = match target {
                    Some(node) => Destination::Editor {
                        node,
                        index: index.unwrap_or(usize::MAX),
                    },
                    None => {
                        let content = Content::Text(Arc::default());
                        let width = content.width(registry, safe.width());
                        let [x, y] = position.unwrap_or_else(|| {
                            let card = Card::new(content, [0.0; 2], width);
                            placement(self, width, card.size(ctx, safe.size(), registry).y)
                        });
                        // The tool takes the top left, while a drag positions the header center.
                        Destination::Blank {
                            position: [
                                x + f64::from(width) * 0.5,
                                y + f64::from(cards::HEADER) * 0.5,
                            ],
                            width,
                        }
                    }
                };
                let id = self.move_text(ctx, id, start..end, None, to)?;
                return Ok(json!({"id": id}));
            }
            SetImage { id, path } => {
                let Slot::Card(i) = slot(self, id)? else {
                    return Err("需要图片节点".into());
                };
                let card = &mut self.cards[i];
                if !card.is_image() {
                    return Err("需要图片节点".into());
                }
                let mut edit = Interaction::default();
                card.set_image(ui, Ok(Some(attachments::import_image(&path)?)), &mut edit);
                card.focus = false;
                for step in edit.edits {
                    self.history.record(step);
                }
            }
            Move { id, position } => {
                let pos = match slot(self, id)? {
                    Slot::Chat(i) => self.nodes[i].position.as_mut().ok_or("节点尚未完成布局")?,
                    Slot::Card(i) => &mut self.cards[i].position,
                };
                if *pos != position {
                    self.history
                        .record(Edit::Move(id, std::mem::replace(pos, position)));
                }
            }
            Fold { id, enabled } => {
                let folded = match slot(self, id)? {
                    Slot::Chat(i) => &mut self.nodes[i].collapsed,
                    Slot::Card(i) => &mut self.cards[i].collapsed,
                };
                if *folded != enabled {
                    *folded = enabled;
                    self.history.record(Edit::Fold(id));
                }
            }
            Rename { id, text } => {
                let Slot::Chat(i) = slot(self, id)? else {
                    return Err("只有会话支持重命名".into());
                };
                let n = &mut self.nodes[i];
                if n.runtime.renaming.is_some() {
                    return Err("用户正在重命名会话".into());
                }
                let name = text.trim().lines().next().unwrap_or_default();
                if name != n.name {
                    self.history.record(Edit::Rename(
                        id,
                        std::mem::replace(&mut n.name, name.to_owned()),
                    ));
                }
            }
            Delete { ids } => {
                if ids.is_empty()
                    || ids.iter().any(|id| self.history.is_editing(*id))
                    || !self.delete_nodes(&ids)
                {
                    return Err("未删除。请检查节点是否存在、正在编辑或运行中".into());
                }
            }
            Undo {} | Redo {} => {
                let key = if matches!(action, Undo {}) {
                    Key::Z
                } else {
                    Key::Y
                };
                if !self.step_history(ctx, key) {
                    return Err("没有可操作的记录，或节点正在编辑、运行，或相关草稿已更改".into());
                }
                self.box_selection.clear();
            }
            Select { ids } => {
                for &id in &ids {
                    slot(self, id)?;
                }
                ctx.memory_mut(|m| m.stop_text_input());
                self.box_selection = ids.into_iter().collect();
            }
            Focus { id } | Preview { id } => {
                let (_, rect) = self
                    .bounds(ui, safe, settings)
                    .into_iter()
                    .find(|(key, _)| *key == id)
                    .ok_or(missing)?;
                if matches!(action, Focus { .. }) {
                    let center = rect.center()
                        - (safe.center() - layout.board.center()) / self.view.zoom() as f32;
                    self.view.set_center([center.x.into(), center.y.into()]);
                } else {
                    let Slot::Card(i) = slot(self, id)? else {
                        return Err("需要图片节点".into());
                    };
                    let Content::Image(Some(path)) = &self.cards[i].content else {
                        return Err("需要已有图片的节点".into());
                    };
                    let origin = self
                        .view
                        .world_to_screen(self.cards[i].position, layout.board);
                    let tile = Rect::from_min_size(origin, rect.size() * self.view.zoom() as f32);
                    images::open_preview(ui, tile, path, Card::editor_id(id));
                }
            }
            PreviewView { zoom, position } => images::adjust_preview(ctx, zoom, position, false)?,
            PreviewClose {} => images::adjust_preview(ctx, None, None, true)?,
            View {
                mode,
                position,
                zoom,
            } => {
                if let Some(mode) = mode {
                    let tool = match mode.as_str() {
                        "select" => controls::Action::Select,
                        "hand" => controls::Action::Hand,
                        "home" => controls::Action::Home,
                        "zoom_in" => controls::Action::ZoomIn,
                        "zoom_out" => controls::Action::ZoomOut,
                        "reset_zoom" => controls::Action::ResetZoom,
                        _ => return Err("未知视图操作".into()),
                    };
                    self.apply(tool, layout.board);
                }
                if let Some(pos) = position {
                    self.view.set_center(pos);
                }
                if let Some(z) = zoom {
                    self.view.zoom_to(z, layout.board.center(), layout.board);
                }
                return Ok(json!({"view":self.view, "hand":self.hand}));
            }
            NativeView { id, enabled } => {
                let (kind, menu) = match slot(self, id)? {
                    Slot::Chat(i) => ("chat", &mut self.nodes[i].runtime.menu),
                    Slot::Card(i) => {
                        let c = &mut self.cards[i];
                        (c.content.kind(), &mut c.menu)
                    }
                };
                if !registry.get(kind).is_some_and(|d| d.custom_view()) {
                    return Err("该节点没有插件视图".into());
                }
                menu.native = enabled;
            }
            ChatModels { id } => {
                let Slot::Chat(i) = slot(self, id)? else {
                    return Err("需要会话节点".into());
                };
                return self.models.list(ui, root, settings, &self.nodes[i].chat);
            }
            ChatRead { id, .. }
            | ChatDraft { id, .. }
            | ChatOptions { id, .. }
            | ChatSend { id }
            | ChatRetry { id }
            | ChatStop { id }
            | ChatQueue { id, .. } => {
                let Slot::Chat(i) = slot(self, id)? else {
                    return Err("需要会话节点".into());
                };
                if self.history.is_editing(id)
                    && !matches!(action, ChatRead { .. } | ChatStop { .. })
                {
                    return Err("用户正在编辑目标会话".into());
                }
                return self.nodes[i].chat_action(action, ui, root, settings, self.view.zoom());
            }
            _ => return Err("此操作不属于画布".into()),
        }
        Ok(json!({"ok":true}))
    }
}
