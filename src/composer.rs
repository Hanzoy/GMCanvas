mod actions;
mod activity;
mod app_actions;
mod board;
mod cards;
mod chat_actions;
mod draft;
mod highlight;
mod history;
mod images;
mod menus;
mod models;
mod plugin_view;
mod prose;
mod questions;
mod queue;
pub(crate) mod text_drag;
mod text_menu;
mod title;

use history::Edit;
pub(crate) use {
    cards::Card,
    history::History,
    images::{preview, preview_input},
    menus::{action_row, popup_frame},
    models::{ModelMenu, ModelSource},
};

use crate::{
    agent_settings::Page,
    agents::{
        Agent, ContextUsage, Conversation, Job, Message, Progress, Reply, Request, Settings,
        Steering, Turn,
    },
    attachments,
    settings::controls::{self as widgets, Symbol, Tone},
    theme::{self, Palette},
};
use eframe::egui::{
    self, pos2, vec2, Align, CursorIcon, Event, Id, ImeEvent, Key, KeyboardShortcut, Layout,
    Modifiers, Rect, ScrollArea, Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, UiBuilder,
    WidgetInfo, WidgetType,
};
use std::{
    collections::{BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, TryRecvError},
        Arc,
    },
    time::Instant,
};
use uuid::Uuid;

const HEADER: f32 = 54.0;
const NODE_INSET: f32 = 16.0;
const HISTORY_TOP: f32 = 4.0;
const CONNECTION_ROW: f32 = 36.0;
const INPUT_INSET: f32 = 12.0;
const COMPACT_INSET: f32 = 8.0;
const TOOL_HEIGHT: f32 = 30.0;
const LINE_HEIGHT: f32 = 22.0;
const INPUT_CHROME: f32 = TOOL_HEIGHT + 3.0 * INPUT_INSET;
const INPUT_MIN: f32 = TOOL_HEIGHT + 3.0 * COMPACT_INSET + LINE_HEIGHT;

#[derive(Default)]
pub struct Interaction {
    pub settings: Option<Page>,
    pub changed: bool,
    remove: Vec<Uuid>,
    rename: Option<Uuid>,
    edits: Vec<Edit>,
    editor: Option<(Uuid, Id, bool)>,
    note_start: Option<Arc<String>>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Node {
    id: Uuid,
    position: Option<[f64; 2]>,
    collapsed: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(deserialize_with = "Conversation::from_saved")]
    chat: Conversation,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    queue: Vec<Message>,
    #[serde(skip)]
    runtime: Runtime,
}

#[derive(Default)]
struct Runtime {
    auto_title: Option<String>,
    renaming: Option<String>,
    focus_editor: bool,
    composing: bool,
    history_height: f32,
    history_width: f32,
    turn_heights: Vec<f32>,
    draft_height: f32,
    copied: Option<(usize, std::time::Instant)>,
    job: Option<RunningJob>,
    notice: String,
    model_search: String,
    menu: menus::NodeMenu,
}

struct ChatContext<'a> {
    root: &'a Path,
    zoom: f64,
    input_height: f32,
    settings: &'a Settings,
    settings_ui: &'a mut crate::agent_settings::State,
    models: &'a mut ModelMenu,
}

struct RunningJob {
    permission: crate::agents::CodexPermission,
    generated_images: Vec<crate::agents::GeneratedImage>,
    worker: Job<Reply>,
    inbox: questions::Inbox,
    steering: Option<Steering>,
    pending: VecDeque<mpsc::Receiver<Result<(), String>>>,
    account: Option<(Agent, Option<Uuid>)>,
    started: Instant,
    progress: mpsc::Receiver<(Instant, Progress)>,
    context: Option<(Uuid, ContextUsage)>,
    config_warnings: BTreeSet<String>,
}

enum SendMessage {
    Draft,
    Retry,
    Queued,
}

impl Node {
    pub(crate) fn snapshot(&self) -> Self {
        Self {
            id: self.id,
            position: self.position,
            collapsed: self.collapsed,
            name: self.name.clone(),
            chat: self.chat.clone(),
            queue: self.queue.clone(),
            runtime: Runtime::default(),
        }
    }

    pub fn new(chat: Conversation) -> Self {
        Self {
            id: Uuid::new_v4(),
            position: None,
            collapsed: false,
            name: String::new(),
            chat,
            queue: Vec::new(),
            runtime: Runtime::default(),
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        self.runtime.job.is_some()
    }

    pub(crate) fn running_account(&self) -> Option<(Agent, Option<Uuid>)> {
        self.runtime.job.as_ref()?.account.clone()
    }

    pub fn move_config_warnings(&mut self, settings: &mut Settings) {
        for turn in &mut self.chat.turns {
            Arc::make_mut(turn).steps.retain(|step| {
                if !step.item.is_config_warning() {
                    return true;
                }
                settings
                    .codex_warnings
                    .entry(None)
                    .or_default()
                    .insert(step.item.title.trim().to_owned());
                false
            });
        }
    }

    fn start_turn(
        &mut self,
        source: SendMessage,
        settings: &Settings,
        root: &Path,
        zoom: f64,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let mut question = self.outgoing_message(&source)?;
        if let Some(job) = &mut self.runtime.job {
            if job.worker.is_stopping() {
                return Err("正在停止回复。".into());
            }
            let steering = job.steering.as_ref().ok_or("当前 Agent 不支持中途补充。")?;
            job.inbox.notice = None;
            let sent_ms = job.started.elapsed().as_millis() as u64;
            job.pending.push_back(steering.send(question.clone()));
            question.steered_at_ms = Some(sent_ms);
            self.queue.push(question);
            self.chat.draft = Message::default();
            self.runtime.draft_height = 0.0;
            ctx.request_repaint();
            return Ok(());
        }
        let started =
            Request::new(settings, &self.chat, root, zoom, &question).and_then(|mut req| {
                if let SendMessage::Retry = source {
                    req.retry_after(self.chat.turns.last().unwrap());
                }
                let label = req.label(settings);
                let account = req.running_account();
                let (events, progress) = mpsc::channel();
                let started = Instant::now();
                let (worker, steering) = Job::start(req, ctx.clone(), events)?;
                let job = RunningJob {
                    permission: self.chat.permission(settings),
                    generated_images: Vec::new(),
                    worker,
                    inbox: questions::Inbox::default(),
                    steering,
                    pending: VecDeque::new(),
                    account,
                    started,
                    progress,
                    context: self
                        .chat
                        .current_thread(settings)
                        .and_then(|t| t.context.map(|usage| (t.id, usage))),
                    config_warnings: BTreeSet::new(),
                };
                Ok((job, label))
            });
        ctx.request_repaint();
        let (job, agent) = match started {
            Ok(started) => started,
            Err(e) => {
                self.runtime.notice = e;
                return Err("发送失败，请查看会话中的提示。".into());
            }
        };
        let mut turn = Turn {
            question,
            agent,
            ..Turn::default()
        };
        match source {
            SendMessage::Draft => {
                self.chat.draft = Message::default();
                self.runtime.draft_height = 0.0;
            }
            SendMessage::Retry => {
                // The request combines the messages, but the transcript keeps each image with its caption.
                let previous = Arc::unwrap_or_clone(self.chat.turns.pop().unwrap());
                turn.question = previous.question;
                turn.guidance = previous.guidance;
                // The retry sends all previous guidance before its first step.
                for message in &mut turn.guidance {
                    message.steered_at_ms = None;
                }
            }
            SendMessage::Queued => {
                self.queue.remove(0);
            }
        }
        self.chat.turns.push(Arc::new(turn));
        self.runtime.job = Some(job);
        self.runtime.notice.clear();
        Ok(())
    }

    fn stop_turn(&mut self) -> Result<(), String> {
        let job = self
            .runtime
            .job
            .as_mut()
            .ok_or("当前会话没有正在生成的回复。")?;
        if job.worker.is_stopping() {
            return Err("正在停止回复。".into());
        }
        job.worker.stop();
        Ok(())
    }

    pub(crate) fn poll(
        &mut self,
        settings: &mut Settings,
        root: &Path,
        calls: &mut Vec<(PathBuf, Uuid, crate::canvas_actions::Call)>,
    ) -> bool {
        let Some(job) = &mut self.runtime.job else {
            return false;
        };
        // Read completion first so the final batch of events can't race the reply.
        let result = job.worker.result.try_recv();
        let mut changed = false;
        // Codex accepts follow-ups in order. Keep them at the end of the saved
        // messages until acknowledged, even when several are sent in quick succession.
        while let Some(ack) = job.pending.front() {
            let response = match ack.try_recv() {
                Ok(response) => response,
                Err(TryRecvError::Empty) if matches!(result, Err(TryRecvError::Empty)) => break,
                Err(_) => Err("未收到 Codex 的发送确认。".into()),
            };
            match response {
                Ok(()) => {
                    let message = self.queue.remove(self.queue.len() - job.pending.len());
                    Arc::make_mut(self.chat.turns.last_mut().unwrap()).add_guidance(message);
                }
                Err(error) => {
                    self.runtime.notice = format!("{error} 消息已保留，可手动重发。");
                }
            }
            job.pending.pop_front();
            changed = true;
        }
        if let Some(turn) = self.chat.turns.last_mut() {
            for (at, event) in job.progress.try_iter() {
                let ms = at.duration_since(job.started).as_millis() as u64;
                match event {
                    Progress::Canvas(call) => calls.push((root.to_owned(), self.id, call)),
                    Progress::GeneratedImage(image) => job.generated_images.push(image),
                    Progress::Question(request) => changed |= job.inbox.push(request, turn, ms),
                    Progress::Resolved(id) => {
                        changed |= job.inbox.resolve(&id, turn);
                    }
                    Progress::Notice(text) => {
                        job.inbox.notice = Some(questions::Inbox::record_notice(
                            Arc::make_mut(turn),
                            text,
                            ms,
                        ));
                        changed = true;
                    }
                    Progress::Context(id, usage) => job.context = Some((id, usage)),
                    Progress::Compacted(count) => {
                        self.chat.summarized_turns = Some(count);
                        changed = true;
                    }
                    Progress::Activity(item) if item.is_config_warning() => {
                        job.config_warnings.insert(item.title.trim().to_owned());
                    }
                    Progress::Activity(item) => {
                        Arc::make_mut(turn).record(item, ms);
                        changed = true;
                    }
                }
            }
        }
        let result = match result {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return changed,
            Err(TryRecvError::Disconnected) => Err("对话进程已中断。".into()),
        };
        let scope = job.account.as_ref().and_then(|(_, account)| *account);
        if !job.config_warnings.is_empty() {
            settings
                .codex_warnings
                .insert(scope, std::mem::take(&mut job.config_warnings));
        } else if result.as_ref().is_ok_and(|reply| reply.codex.is_some()) {
            settings.codex_warnings.remove(&scope);
        }
        self.chat
            .finish(result, job.started.elapsed().as_millis() as u64);
        if let Some((id, usage)) = job.context {
            if let Some(thread) = self.chat.codex.as_mut().filter(|t| t.id == id) {
                thread.context = Some(usage);
            }
        }
        self.runtime.job = None;
        true
    }

    fn connection_height(&self, available: f32) -> f32 {
        // At minimum window height, give the disabled account row to the question.
        if self.panel_height() > 0.0 && available < 280.0 {
            8.0
        } else {
            CONNECTION_ROW
        }
    }

    fn heights(&self, available: f32) -> (f32, f32) {
        let empty = self.chat.turns.is_empty() && self.runtime.notice.is_empty();
        let base =
            HEADER + NODE_INSET + self.connection_height(available) + self.queue_height(available);
        let panel = self.panel_height();
        let reserve = if empty { 0.0 } else { HISTORY_TOP + 76.0 };
        // In short windows shrink the draft to one line before taking space from the reply.
        let attachments = if !self.chat.draft.has_attachments() {
            0.0
        } else {
            images::DRAFT_HEIGHT
        };
        let limit = (available - base - reserve - panel).clamp(INPUT_MIN, 184.0 + attachments);
        let input = (self.runtime.draft_height.max(3.0 * LINE_HEIGHT) + INPUT_CHROME + attachments)
            .min(limit);
        let history = if empty {
            0.0
        } else {
            (HISTORY_TOP + self.runtime.history_height).max(reserve)
        };
        ((base + input + history + panel).min(available), input)
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        expanded: f32,
        context: ChatContext<'_>,
        action: &mut Interaction,
    ) {
        let colors = Palette::from_visuals(ui.visuals());
        let bounds = ui.max_rect();
        let header = bounds.with_max_y(bounds.top() + HEADER);
        let handle = ui.interact(
            header,
            board::header_id(ui.layer_id()),
            Sense::click_and_drag(),
        );
        let def = context.settings.node_plugins.get("chat").unwrap();
        let mut agent = def
            .title
            .as_deref()
            .unwrap_or_else(|| context.settings.name(&self.chat.agent))
            .to_owned();
        if !context.settings.enabled(&self.chat.agent) {
            agent.push_str(" · 已停用");
        }
        let name = self.title(ui).to_owned();
        handle.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Label,
                ui.is_enabled(),
                format!("{agent} · {name}"),
            )
        });
        let icon = header.left_center() + vec2(32.0, 0.0);
        widgets::glyph(
            ui.painter(),
            Symbol::agent(&self.chat.agent),
            icon,
            0.90,
            colors.text,
        );
        let mut caption = header
            .with_min_x(icon.x + 19.0)
            .with_max_x(header.right() - NODE_INSET);
        let icon_only = header.width() < 360.0;
        let mut clipped = false;
        if !icon_only {
            let font = theme::title_font(ui, 14.0);
            let mut label = caption;
            let width = ui
                .painter()
                .layout_no_wrap(agent.clone(), font.clone(), colors.secondary)
                .size()
                .x;
            label.set_right(label.left() + width.min(144.0));
            clipped = widgets::text_line(ui, label, &agent, font, colors.secondary);
            caption.set_left(label.right() + 12.0);
            ui.painter().vline(
                caption.left(),
                caption.center().y - 7.0..=caption.center().y + 7.0,
                (1.0, colors.glass_divider),
            );
            caption.set_left(caption.left() + 12.0);
        }
        let over_meter = self.collapsed
            && self.chat.agent == Agent::Codex
            && self.context_meter(ui, &mut caption, context.settings);
        if self.collapsed {
            caption.set_right(caption.right() - 8.0);
            if let Some(status) = self.runtime.job.as_ref().and_then(|job| job.inbox.status()) {
                let badge = ui.painter().text(
                    caption.right_center(),
                    egui::Align2::RIGHT_CENTER,
                    status,
                    theme::title_font(ui, 12.0),
                    colors.accent,
                );
                caption.set_right(badge.left() - 8.0);
            } else if self.is_running() {
                let spinner = Rect::from_center_size(
                    caption.right_center() - vec2(6.0, 0.0),
                    vec2(14.0, 14.0),
                );
                ui.put(spinner, egui::Spinner::new().size(14.0));
                caption.set_right(spinner.left() - 6.0);
            }
        }
        if self.runtime.renaming.is_some() || action.rename == Some(self.id) {
            self.edit_title(ui, caption, &name, action);
        } else {
            let elided =
                widgets::text_line(ui, caption, &name, theme::title_font(ui, 14.0), colors.text);
            if !over_meter {
                let over_agent = handle.hover_pos().is_some_and(|p| p.x < caption.left());
                handle
                    .clone()
                    .on_hover_cursor(CursorIcon::Grab)
                    .on_hover_text(if (icon_only || clipped) && over_agent {
                        &agent
                    } else if elided && !over_agent {
                        &name
                    } else {
                        "拖动以移动，双击可折叠或展开，右键打开对话菜单"
                    });
            }
        }
        board::move_node(
            &handle,
            self.id,
            self.position.as_mut().unwrap(),
            &mut self.collapsed,
            &mut self.runtime.focus_editor,
            action,
        );
        if let Some(mut content) = board::body(ui, HEADER, expanded, self.collapsed) {
            if def.custom_view() && !self.runtime.menu.native {
                let last = self.chat.turns.last();
                let input = crate::node_plugins::Input {
                    id: "chat",
                    title: &name,
                    agent: context.settings.name(&self.chat.agent),
                    text: last.and_then(|t| t.answer.as_deref()).unwrap_or_default(),
                    question: last.map_or("", |t| t.question.text.as_str()),
                    draft: &self.chat.draft.text,
                    turns: self.chat.turns.len(),
                    running: self.is_running(),
                    dark: content.visuals().dark_mode,
                    ..Default::default()
                };
                let reserve = context.input_height
                    + CONNECTION_ROW
                    + NODE_INSET
                    + self.panel_height()
                    + self.queue_height(expanded)
                    + if last.is_some() {
                        HISTORY_TOP + 76.0
                    } else {
                        0.0
                    };
                let view = plugin_view::show(&mut content, def, input, context.root, None, reserve);
                if let Some(text) = view.set {
                    self.chat.draft.text = text;
                    self.runtime.focus_editor = true;
                    action.changed = true;
                    ui.ctx().request_repaint();
                }
                if !view.native {
                    return;
                }
            }
            self.edit(&mut content, context, action);
        }
    }

    fn send_on_enter(&mut self, ui: &Ui, focused: bool) -> bool {
        if !focused || !ui.is_enabled() || ui.memory(|m| m.any_popup_open()) {
            self.runtime.composing = false;
            return false;
        }
        ui.input(|i| {
            // Confirming an IME candidate can also produce Enter in the same frame.
            let mut ime = self.runtime.composing;
            let mut enter = false;
            for event in &i.events {
                match event {
                    Event::Ime(event) => {
                        ime = true;
                        self.runtime.composing =
                            matches!(event, ImeEvent::Preedit(text) if !text.is_empty());
                    }
                    Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                        ..
                    } => enter = true,
                    _ => {}
                }
            }
            enter && !ime
        })
    }

    fn attach_paths(&mut self, paths: Vec<PathBuf>) {
        let draft = &mut self.chat.draft;
        for path in paths {
            if attachments::is_image(&path) {
                draft.images.push(path);
            } else {
                draft.files.push(path);
            }
        }
    }

    fn attach(&mut self, ui: &Ui, action: &mut Interaction, files: Result<Vec<PathBuf>, String>) {
        match files {
            Ok(paths) if !paths.is_empty() => {
                self.attach_paths(paths);
                self.runtime.focus_editor = true;
                self.runtime.notice.clear();
                action.changed = true;
            }
            Err(error) => self.runtime.notice = error,
            _ => return,
        }
        ui.ctx().request_repaint();
    }

    fn draft_id(id: Uuid) -> Id {
        Id::new(("draft", id))
    }

    fn edit(&mut self, ui: &mut Ui, context: ChatContext<'_>, action: &mut Interaction) {
        let body = ui.max_rect();
        let colors = Palette::from_visuals(ui.visuals());
        let editor = Self::draft_id(self.id);
        let input = body
            .shrink(NODE_INSET)
            .with_min_y(body.bottom() - NODE_INSET - context.input_height);
        let row = input
            .with_min_y(input.top() - self.connection_height(body.height() + HEADER))
            .with_max_y(input.top());
        let queue = input
            .with_max_y(row.top())
            .with_min_y(row.top() - self.queue_height(body.height() + HEADER));
        let panel = queue
            .with_max_y(queue.top())
            .with_min_y((queue.top() - self.panel_height()).max(body.top() + HISTORY_TOP));
        let history = body
            .shrink2(vec2(22.0, HISTORY_TOP))
            .with_max_y(panel.top());
        let menu_was_open = ui.memory(|m| m.any_popup_open());
        let controls = row.shrink2(vec2(0.0, 4.0));
        let latest = controls.with_min_x(controls.right() - controls.height());
        let account = controls.with_max_x(latest.left() - 8.0);
        if account.is_positive() {
            let mut selector =
                ui.new_child(UiBuilder::new().id_salt("connection").max_rect(account));
            if self.is_running() {
                selector.disable();
            }
            self.connection(
                &mut selector,
                account,
                context.settings,
                context.settings_ui,
                action,
            );
        }
        let edit_command = text_menu::draft(ui, editor, &self.chat.draft.text);
        let preview = ui.memory(|m| m.top_modal_layer().is_some());
        let restore_focus = images::focus_to_restore(ui.ctx());
        let focused = !preview && ui.memory(|m| m.has_focus(editor));
        let can_edit = !preview && ui.is_enabled() && !ui.is_sizing_pass();
        let ready = can_edit && !ui.memory(|m| m.any_popup_open());
        let dropping = ready && attachments::drop_position(ui, input).is_some();
        if dropping {
            self.attach(ui, action, attachments::dropped_files(ui));
        } else if ready && focused {
            self.attach(
                ui,
                action,
                attachments::paste(ui, edit_command == Some(Key::V)),
            );
        }
        let shortcut = !menu_was_open && self.send_on_enter(ui, focused);
        let edge = if dropping {
            colors.accent
        } else if focused {
            colors.muted.gamma_multiply(0.64)
        } else {
            colors.glass_border
        };
        ui.painter().rect(
            input,
            15,
            colors.glass_recessed,
            Stroke::new(1.0_f32, edge),
            StrokeKind::Inside,
        );
        let has_attachments = self.chat.draft.has_attachments();
        let strip = if has_attachments && input.height() >= INPUT_MIN + 48.0 {
            (input.height() - INPUT_MIN).min(images::DRAFT_HEIGHT)
        } else {
            0.0
        };
        let padding = if input.height() - strip < INPUT_CHROME + LINE_HEIGHT {
            COMPACT_INSET
        } else {
            INPUT_INSET
        };
        let inner = input.shrink2(vec2(INPUT_INSET, padding));
        let toolbar = inner.with_min_y(inner.bottom() - TOOL_HEIGHT);
        let button = toolbar.with_min_x(toolbar.right() - TOOL_HEIGHT);
        // Keep one editable line even in a short window with a visible queue.
        let mut editor_rect = input;
        if has_attachments {
            let thumbnails = if strip > 0.0 {
                editor_rect.set_top(input.top() + strip);
                inner.with_max_y(inner.top() + strip)
            } else {
                editor_rect.set_left(input.left() + 86.0);
                inner
                    .with_max_x(inner.left() + 86.0)
                    .with_max_y(button.top())
            };
            let draft = &mut self.chat.draft;
            if let Some(index) = images::draft(ui, thumbnails, &draft.images, &draft.files, editor)
            {
                if index < draft.images.len() {
                    draft.images.remove(index);
                } else {
                    draft.files.remove(index - draft.images.len());
                }
                self.runtime.focus_editor = true;
                action.changed = true;
                ui.ctx().request_repaint();
            }
        }
        let attach =
            Rect::from_center_size(toolbar.left_center() + vec2(9.0, 0.0), vec2(28.0, 28.0));
        let mut picker = ui.new_child(UiBuilder::new().id_salt("attach").max_rect(attach));
        if widgets::icon_button(&mut picker, Symbol::Plus, "添加文件", 8)
            .on_hover_text("添加图片、文件、音频或视频")
            .clicked()
        {
            self.attach(ui, action, attachments::pick_files());
        }
        let mut bar = toolbar
            .with_min_x(attach.right())
            .with_max_x(button.left() - INPUT_INSET);
        let codex = self.chat.agent == Agent::Codex;
        if codex && !self.collapsed {
            self.context_meter(ui, &mut bar, context.settings);
        }
        let permissions = codex || self.chat.agent == Agent::DeepSeek;
        if !permissions && !self.is_running() && bar.width() >= 380.0 {
            if focused && !self.chat.draft.is_empty() {
                ui.painter().text(
                    bar.right_center() - vec2(4.0, 0.0),
                    egui::Align2::RIGHT_CENTER,
                    "Enter",
                    egui::FontId::proportional(12.0),
                    colors.muted,
                );
            }
            bar.set_right(bar.right() - 40.0);
        }
        let bar = if permissions {
            self.permission_menu(ui, bar, context.settings, action)
        } else {
            bar
        };
        if context.models.show(
            ui,
            bar,
            context.root,
            context.settings,
            &mut self.chat,
            &mut self.runtime.model_search,
        ) {
            self.runtime.notice.clear();
            self.runtime.focus_editor = !ui.memory(|m| m.any_popup_open());
            action.changed = true;
        }
        let ChatContext {
            root,
            zoom,
            settings: s,
            ..
        } = context;
        let send_queued = self.show_queue(ui, queue, action);
        if panel.is_positive() {
            self.show_panel(ui, panel, action);
        }
        let pending = &self.queue[self.unsent_count()..];
        let chat = &mut self.chat;
        let enabled = s.enabled(&chat.agent);
        if self.runtime.focus_editor && can_edit {
            ui.memory_mut(|m| m.request_focus(editor));
            self.runtime.focus_editor = false;
        }
        let mut retry = false;
        let mut history_id = None;
        if history.is_positive() && (!chat.turns.is_empty() || !self.runtime.notice.is_empty()) {
            // Keep the floating scrollbar in the margin, clear of text and copy buttons.
            let viewport = history.with_max_x(history.right() + 12.0);
            let mut log = ui.new_child(UiBuilder::new().id_salt("log").max_rect(viewport));
            log.set_clip_rect(ui.clip_rect().intersect(viewport));
            let scroll = ScrollArea::vertical()
                .id_salt("history")
                .stick_to_bottom(true)
                .auto_shrink([false; 2])
                .max_height(history.height())
                .min_scrolled_height(0.0);
            let heights = &mut self.runtime.turn_heights;
            if self.runtime.history_width != history.width() {
                self.runtime.history_width = history.width();
                heights.clear();
            }
            heights.resize(chat.turns.len(), 0.0);
            let log = text_menu::history(&mut log, scroll, |ui| {
                ui.set_width(history.width());
                for (i, turn) in chat.turns.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(18.0);
                    }
                    // While the preview owns input, reserve the measured space of
                    // offscreen replies instead of laying out their Markdown again.
                    let top = ui.cursor().top();
                    let height = heights[i];
                    // Restore the usual automatic widget IDs before returning focus.
                    if preview
                        && restore_focus.is_none()
                        && i + 1 < chat.turns.len()
                        && height > 0.0
                        && (top + height < ui.clip_rect().top() || top > ui.clip_rect().bottom())
                    {
                        // Keep the parser cache warm for the first frame after closing.
                        if let Some(answer) = &turn.answer {
                            prose::document(ui.ctx(), answer);
                        }
                        ui.add_space(height);
                        continue;
                    }
                    let running = self
                        .runtime
                        .job
                        .as_ref()
                        .filter(|_| i + 1 == chat.turns.len());
                    let sending = if running.is_some() { pending } else { &[] };
                    let row = activity::timeline(
                        ui,
                        i,
                        turn,
                        sending,
                        running,
                        i + 1 == chat.turns.len(),
                        root,
                    );
                    if let Some(answer) = &turn.answer {
                        let copied = self.runtime.copied.is_some_and(|(index, at)| {
                            index == i && at.elapsed().as_secs_f32() < 1.4
                        });
                        let mut tools = ui.new_child(
                            UiBuilder::new()
                                .id_salt(("answer", i))
                                .max_rect(row.with_min_x(row.right() - 28.0)),
                        );
                        let icon = if copied { Symbol::Check } else { Symbol::Copy };
                        if widgets::icon_button(&mut tools, icon, "复制回复", 8)
                            .on_hover_text(if copied { "已复制" } else { "复制回复" })
                            .clicked()
                        {
                            ui.ctx().copy_text(answer.clone());
                            self.runtime.copied = Some((i, std::time::Instant::now()));
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_millis(1400));
                        }
                        ui.push_id(("reply", i), |ui| prose::show(ui, answer, root, colors));
                    } else if running.is_none() {
                        ui.colored_label(
                            colors.destructive,
                            turn.error.as_deref().unwrap_or("上次对话在回复前中断。"),
                        );
                        if i + 1 == chat.turns.len() {
                            retry = ui
                                .add_enabled_ui(enabled, |ui| {
                                    widgets::button(ui, "重试", Some(Symbol::Refresh), Tone::Normal)
                                })
                                .inner
                                .clicked();
                        }
                    }
                    heights[i] = ui.cursor().top() - top;
                }
                if !self.runtime.notice.is_empty() {
                    ui.colored_label(colors.destructive, &self.runtime.notice);
                }
            });
            history_id = Some(log.id);
            let remaining = log.content_size.y - log.inner_rect.height() - log.state.offset.y;
            let fade = (history.height() * 0.12).min(14.0);
            if log.state.offset.y > 0.0 {
                fade_edge(
                    ui,
                    history,
                    history.top(),
                    log.state.offset.y.min(fade),
                    colors,
                );
            }
            if remaining > 0.0 {
                fade_edge(ui, history, history.bottom(), -remaining.min(fade), colors);
            }
            if remaining > LINE_HEIGHT && latest.is_positive() && back_to_latest(ui, latest, colors)
            {
                egui::scroll_area::State::default().store(ui.ctx(), log.id);
                ui.ctx().request_repaint();
            }
            if self.runtime.history_height != log.content_size.y {
                self.runtime.history_height = log.content_size.y;
                ui.ctx().request_repaint();
            }
        }
        let event = edit_command.and_then(text_menu::event);
        if let Some(event) = &event {
            ui.input_mut(|input| input.events.push(event.clone()));
        }
        let (draft, submit) = draft_input(
            ui,
            self.id,
            editor_rect,
            button,
            chat,
            self.runtime.job.as_ref(),
            enabled,
        );
        if event.is_some() {
            ui.input_mut(|input| input.events.pop());
        }
        if restore_focus == Some(draft.response.id) {
            draft.response.request_focus();
        }
        let text_height = draft.galley.size().y;
        if self.runtime.draft_height != text_height {
            self.runtime.draft_height = text_height;
            ui.ctx().request_repaint();
        }
        action.changed |= draft.response.changed();
        action.track_editor(
            self.id,
            &draft.response,
            chat.turns.is_empty() && chat.draft.is_empty(),
        );
        if !menu_was_open
            && draft.response.has_focus()
            && !ui.memory(|m| m.any_popup_open())
            && ui.input(|i| i.key_pressed(Key::Escape))
        {
            draft.response.surrender_focus();
        }
        let send = (submit.clicked() || shortcut) && submit.enabled() && !chat.draft.is_empty();
        if submit.clicked() && chat.draft.is_empty() && self.is_running() {
            let _ = self.stop_turn();
        } else if send_queued || retry || send {
            let source = if send_queued {
                SendMessage::Queued
            } else if retry {
                SendMessage::Retry
            } else {
                SendMessage::Draft
            };
            let focus = matches!(source, SendMessage::Draft);
            if self.start_turn(source, s, root, zoom, ui.ctx()).is_ok() {
                self.runtime.focus_editor |= focus;
                action.changed = true;
            }
            if let Some(id) = history_id {
                egui::scroll_area::State::default().store(ui.ctx(), id);
            }
        }
    }

    fn context_meter(&self, ui: &Ui, bar: &mut Rect, settings: &Settings) -> bool {
        let colors = Palette::from_visuals(ui.visuals());
        let thread = self.chat.current_thread(settings);
        let usage = match &self.runtime.job {
            Some(job) => job.context.map(|(_, usage)| usage),
            None => thread.and_then(|t| t.context),
        };
        let fraction = usage.and_then(|u| u.window.map(|window| u.used as f64 / window as f64));
        let value = match (fraction, usage) {
            (Some(f), _) if f > 0.0 && f < 0.01 => "<1%".into(),
            (Some(f), _) if f > 0.99 && f < 1.0 => ">99%".into(),
            (Some(f), _) => format!("{}%", (f * 100.0).round().min(100.0)),
            (None, Some(u)) if u.used >= 1000 => format!("{:.1}k", u.used as f64 / 1000.0),
            (None, Some(u)) => u.used.to_string(),
            _ => "—".into(),
        };
        // Keep the controls still as the percentage changes.
        let compact = !self.collapsed && bar.width() < 264.0;
        let width = if compact { 26.0 } else { 60.0 };
        let rect = Rect::from_center_size(
            bar.right_center() - vec2(width * 0.5, 0.0),
            vec2(width, TOOL_HEIGHT),
        );
        bar.set_right(rect.left());
        let p = ui.painter();
        let center = if compact {
            rect.center()
        } else {
            let text = p.layout_no_wrap(
                value.clone(),
                egui::FontId::proportional(12.0),
                colors.secondary,
            );
            let center = rect.center() - vec2((text.size().x + 6.0) * 0.5, 0.0);
            p.galley(
                center + vec2(14.0, -text.size().y * 0.5),
                text,
                colors.secondary,
            );
            center
        };
        let used = fraction.unwrap_or_default() as f32;
        let ink = if used >= 0.95 {
            colors.destructive
        } else if used >= 0.8 {
            colors.warning
        } else {
            colors.accent
        };
        widgets::progress_ring(
            p,
            center,
            6.5,
            used,
            Stroke::new(2.0_f32, ink),
            colors.quota_track,
        );
        let response = ui.interact(rect, ui.id().with("context_usage"), Sense::hover());
        response.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::ProgressIndicator,
                true,
                format!("上下文 {value}"),
            )
        });
        let over = response.contains_pointer();
        if !response.hovered()
            || ui.memory(|m| m.any_popup_open())
            || ui.input(|i| i.pointer.any_down())
        {
            return over;
        }
        response.show_tooltip_ui(|ui| {
            let cache = thread
                .and_then(|t| t.usage.as_ref())
                .filter(|u| u.input_tokens > 0);
            if usage.is_none() {
                ui.label("等待 Codex 上报上下文用量");
                if cache.is_none() {
                    return;
                }
            }
            let tokens = |n: u64| {
                let mut s = n.to_string();
                for i in (1..=s.len().saturating_sub(3)).rev().step_by(3) {
                    s.insert(i, ',');
                }
                s
            };
            ui.set_width(if cache.is_some() { 160.0 } else { 136.0 });
            let row = |ui: &mut Ui, label: &str, detail: String| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(label)
                            .size(13.0)
                            .color(colors.secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(egui::RichText::new(detail).size(13.0));
                    });
                });
            };
            if let Some(usage) = usage {
                if let Some(window) = usage.window {
                    row(ui, "上下文用量", value);
                    row(ui, "已用", tokens(usage.used));
                    row(ui, "上限", tokens(window));
                } else {
                    row(ui, "上下文已用", tokens(usage.used));
                    row(ui, "上限", "未提供".into());
                }
            }
            if let Some(cache) = cache {
                let rate = 100.0 * cache.cached_input_tokens as f64 / cache.input_tokens as f64;
                widgets::divider(ui);
                row(ui, "累计缓存命中率", format!("{rate:.1}%"));
            }
        });
        over
    }
}

fn fade_edge(ui: &Ui, rect: Rect, y: f32, depth: f32, colors: Palette) {
    let mut fade = egui::Mesh::default();
    fade.colored_vertex(pos2(rect.left(), y), colors.surface);
    fade.colored_vertex(pos2(rect.right(), y), colors.surface);
    fade.colored_vertex(pos2(rect.right(), y + depth), egui::Color32::TRANSPARENT);
    fade.colored_vertex(pos2(rect.left(), y + depth), egui::Color32::TRANSPARENT);
    fade.add_triangle(0, 1, 2);
    fade.add_triangle(0, 2, 3);
    ui.painter().add(Shape::mesh(fade));
}

fn back_to_latest(ui: &mut Ui, rect: Rect, colors: Palette) -> bool {
    let center = rect.center();
    let r = ui.interact(rect, ui.id().with("latest"), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "回到最新消息"));
    ui.painter().circle_filled(center, 10.0, colors.selection);
    colors.interaction(ui.painter(), &r, rect, 12, false);
    widgets::glyph(ui.painter(), Symbol::ChevronDown, center, 1.05, colors.text);
    r.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text("回到最新消息")
        .clicked()
}

fn draft_input(
    ui: &mut Ui,
    node: Uuid,
    input: Rect,
    button: Rect,
    chat: &mut Conversation,
    job: Option<&RunningJob>,
    enabled: bool,
) -> (egui::text_edit::TextEditOutput, egui::Response) {
    let colors = Palette::from_visuals(ui.visuals());
    let draft = &mut chat.draft;
    let p = ui.painter().clone();
    let area = input.with_max_y(button.top());
    let padding = input.bottom() - button.bottom();
    let text = area.shrink2(vec2(INPUT_INSET + 4.0, padding));
    let newline = if ui.input(|i| i.modifiers.shift_only()) {
        Modifiers::SHIFT
    } else {
        Modifiers::CTRL
    };
    let hint = if !draft.files.is_empty() {
        "补充附件说明…"
    } else if !draft.images.is_empty() {
        "添加图片说明…"
    } else if job.is_some_and(|job| job.worker.is_stopping()) {
        "正在停止回复…"
    } else if job.is_some_and(|job| job.steering.is_some()) {
        "补充要求，按 Enter 发送…"
    } else if job.is_some() {
        "可先输入，回复结束后发送…"
    } else if !chat.turns.is_empty() {
        "继续追问，或补充要求…"
    } else {
        "描述任务，或询问当前项目…"
    };
    // The attachment strip owns its entire hit area, including the floating scrollbar.
    let selection = if !draft.has_attachments() {
        area
    } else {
        area.with_min_x(text.left() - 4.0).with_min_y(text.top())
    };
    let mut buffer = draft::Buffer {
        text: &mut draft.text,
        ctx: ui.ctx().clone(),
    };
    let mut input = multiline(
        ui,
        node,
        text,
        selection,
        TextEdit::multiline(&mut buffer)
            .id(Node::draft_id(node))
            .layouter(&mut prose::draft)
            .return_key(KeyboardShortcut::new(newline, Key::Enter))
            .hint_text(hint),
    );
    text_drag::drop_in_editor(ui, node, selection, &mut input, &mut buffer);
    // Decide after editing so typing or clearing the last character updates this frame.
    let stop = job.is_some() && draft.is_empty();
    let active = match job {
        Some(job) => !job.worker.is_stopping() && (stop || job.steering.is_some()),
        None => enabled && !draft.is_empty(),
    };
    let mut send = ui.new_child(
        UiBuilder::new()
            .id_salt(("submit", job.is_some(), stop))
            .max_rect(button),
    );
    if !active {
        send.disable();
    }
    let r = send.interact(button, send.id(), Sense::click());
    let label = if stop { "停止" } else { "发送" };
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, send.is_enabled(), label));
    let center = button.center();
    p.circle_filled(
        center,
        15.0,
        if active {
            colors.switch_on
        } else {
            colors.selection
        },
    );
    colors.interaction(&p, &r, button, 15, false);
    if stop {
        p.rect_filled(
            Rect::from_center_size(center, vec2(8.0, 8.0)),
            2,
            colors.on_accent,
        );
    } else {
        let pen = Stroke::new(
            1.7_f32,
            if active {
                colors.on_accent
            } else {
                colors.muted
            },
        );
        p.line_segment([center + vec2(0.0, 5.0), center - vec2(0.0, 5.0)], pen);
        p.add(Shape::line(
            vec![
                center + vec2(-4.0, -1.0),
                center - vec2(0.0, 5.0),
                center + vec2(4.0, -1.0),
            ],
            pen,
        ));
    }
    let submit = r
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_disabled_hover_text(if job.is_some_and(|job| job.worker.is_stopping()) {
            "正在停止回复"
        } else if job.is_some() {
            "当前 Agent 不支持中途补充，回复结束后可发送"
        } else if enabled {
            "输入消息或粘贴图片后发送"
        } else {
            "请在设置中启用此 Agent，或用其他 Agent 新建对话。"
        })
        .on_hover_text(if stop {
            "停止回复"
        } else if job.is_some() {
            "发送到当前任务，不打断回复"
        } else if chat.agent == Agent::Codex {
            "使用 Codex 原生会话续聊。新会话会带入已有问答和项目信息。\nEnter 发送，Shift+Enter 或 Ctrl+Enter 换行。"
        } else {
            "随消息发送对话记录、项目名、目录与缩放。\nEnter 发送，Shift+Enter 或 Ctrl+Enter 换行。"
        });
    (input, submit)
}

fn multiline(
    ui: &mut Ui,
    node: Uuid,
    text: Rect,
    selection: Rect,
    editor: TextEdit<'_>,
) -> egui::text_edit::TextEditOutput {
    let mut edit = ui.new_child(UiBuilder::new().id_salt("draft_text").max_rect(text));
    // The caret is centered on the text edge. Keep TextEdit's 1 pt paint margin.
    edit.set_clip_rect(ui.clip_rect().intersect(text.expand2(vec2(1.0, 0.0))));
    ScrollArea::vertical()
        .id_salt("text_scroll")
        .max_height(text.height())
        .min_scrolled_height(0.0)
        .auto_shrink([false; 2])
        .show(&mut edit, |content| {
            let mut output = editor
                .frame(false)
                .margin(egui::Margin::ZERO)
                .desired_rows(1)
                .min_size(text.size())
                .font(egui::TextStyle::Body)
                .desired_width(content.available_width())
                .text_color(Palette::from_visuals(ui.visuals()).text)
                .show(content);
            draft_selection(ui, selection, &mut output, Some(node));
            output
        })
        .inner
}

fn draft_selection(
    ui: &Ui,
    area: Rect,
    output: &mut egui::text_edit::TextEditOutput,
    node: Option<Uuid>,
) {
    // egui 0.31 TextEdit reads global pointer coordinates. The response gives
    // us the position in the node's layer, including canvas pan and zoom.
    let editor = output.response.id;
    let pointer = ui
        .interact(
            area,
            editor.with("selection"),
            Sense::click_and_drag() - Sense::focusable_noninteractive(),
        )
        .on_hover_cursor(CursorIcon::Text);
    if node.is_some_and(|node| text_drag::from_editor(ui, node, output, &pointer)) {
        return;
    }
    let Some(pos) = pointer.interact_pointer_pos() else {
        return;
    };
    if pointer.secondary_clicked() {
        text_menu::open_draft(ui, output, pos);
        return;
    }
    if !ui.input(|i| i.pointer.primary_down() || i.pointer.primary_released()) {
        return;
    }
    let cursor = output.galley.cursor_from_pos(pos - output.galley_pos);
    if output.state.cursor.pointer_interaction(
        ui,
        &pointer,
        cursor,
        &output.galley,
        pointer.dragged() || pointer.drag_stopped(),
    ) {
        output.response.request_focus();
        output.state.clone().store(ui.ctx(), editor);
        let caret = output.galley.pos_from_cursor(&cursor);
        ui.scroll_to_rect(caret.translate(output.galley_pos.to_vec2()), None);
        ui.ctx().request_repaint();
    }
}
