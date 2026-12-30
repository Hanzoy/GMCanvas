use super::{
    board, images,
    menus::{ImageAction, NodeMenu, Target},
    multiline, text_menu, widgets, Edit, Interaction, Palette, Symbol, LINE_HEIGHT, NODE_INSET,
};
use crate::{
    attachments::{self, CanvasPaste},
    node_plugins::{Definition, Input, Registry},
    theme,
};
use eframe::egui::{
    self, vec2, Align2, CursorIcon, FontId, Id, Key, Pos2, Rect, Sense, TextEdit, Ui, Vec2,
    WidgetInfo, WidgetType,
};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

pub(super) const HEADER: f32 = 44.0;
const WIDTH: f32 = 352.0;
const NOTICE_HEIGHT: f32 = 26.0;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) enum Content {
    Text(Arc<String>),
    Image(Option<PathBuf>),
    Custom {
        kind: String,
        text: Arc<String>,
        source: Option<PathBuf>,
    },
}

impl Content {
    pub fn new(def: &Definition) -> Self {
        match def.id.as_str() {
            "image" => Self::Image(None),
            "text" => Self::Text(Arc::new(def.initial_text())),
            _ => Self::Custom {
                kind: def.id.clone(),
                text: Arc::new(def.initial_text()),
                source: None,
            },
        }
    }

    pub fn kind(&self) -> &str {
        match self {
            Self::Text(_) => "text",
            Self::Image(_) => "image",
            Self::Custom { kind, .. } => kind,
        }
    }

    pub fn width(&self, registry: &Registry, available: f32) -> f32 {
        registry
            .get(self.kind())
            .and_then(|n| n.width)
            .unwrap_or(WIDTH)
            .max(180.0)
            .min(available)
    }

    fn from_file(path: PathBuf, registry: &Registry) -> Result<Self, String> {
        if !path.is_file() {
            return Err("请选择本地文件".into());
        }
        let def = registry
            .for_file(&path)
            .or_else(|| {
                if attachments::is_image(&path) {
                    registry.get("image")
                } else {
                    None
                }
            })
            .ok_or_else(|| "没有匹配该文件的节点插件".to_string())?;
        match def.id.as_str() {
            "chat" => Err("会话附件请拖入输入框".into()),
            "image" => Ok(Self::Image(Some(attachments::import_image(&path)?))),
            "text" => Ok(Self::Text(Arc::new(def.read_file(&path)?))),
            _ => Ok(Self::Custom {
                kind: def.id.clone(),
                text: Arc::new(def.read_file(&path)?),
                source: Some(path),
            }),
        }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Card {
    pub(super) id: Uuid,
    pub(super) position: [f64; 2],
    pub(super) collapsed: bool,
    pub(super) content: Content,
    #[serde(skip)]
    pub(super) focus: bool,
    #[serde(skip)]
    text_height: f32,
    #[serde(skip)]
    pub(super) notice: String,
    #[serde(skip)]
    pub(super) menu: NodeMenu,
}

pub(super) fn import(
    ui: &Ui,
    content: CanvasPaste,
    [x, y]: [f64; 2],
    width: f32,
    registry: &Registry,
) -> Result<Vec<Card>, String> {
    let mut cards = Vec::new();
    let mut left = None;
    let mut add = |content: Content| {
        let width = content.width(registry, width);
        let center = left.map_or(x, |edge: f64| edge + f64::from(width) / 2.0);
        left = Some(center + f64::from(width) / 2.0 + f64::from(NODE_INSET));
        let mut card = Card::new(content, [center, y], width);
        // Keep keyboard focus on the canvas so Ctrl+Z can undo the paste.
        card.focus = false;
        cards.push(card);
    };
    match content {
        CanvasPaste::Text => {
            ui.input_mut(|input| {
                input.events.retain_mut(|event| {
                    let egui::Event::Paste(text) = event else {
                        return true;
                    };
                    if !text.trim().is_empty() {
                        add(Content::Text(std::mem::take(text).into()));
                    }
                    false
                });
            });
        }
        CanvasPaste::Selection(text) => add(Content::Text(text.into())),
        CanvasPaste::Image(path) => add(Content::Image(Some(path))),
        CanvasPaste::Files(paths) => {
            for path in paths {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                add(Content::from_file(path, registry).map_err(|e| format!("{name}：{e}"))?);
            }
        }
    }
    Ok(cards)
}

impl Card {
    pub(super) fn new(content: Content, [x, y]: [f64; 2], width: f32) -> Self {
        Self {
            id: Uuid::new_v4(),
            position: [x - f64::from(width) * 0.5, y - f64::from(HEADER) * 0.5],
            collapsed: false,
            content,
            focus: true,
            text_height: 0.0,
            notice: String::new(),
            menu: NodeMenu::default(),
        }
    }

    pub(super) fn size(&self, ctx: &egui::Context, available: Vec2, registry: &Registry) -> Vec2 {
        let width = self.content.width(registry, available.x);
        let def = registry.get(self.content.kind());
        let notice = if self.notice.is_empty() {
            0.0
        } else {
            NOTICE_HEIGHT
        };
        let limit = (available.y - HEADER - NODE_INSET - notice).min(400.0);
        let height = match &self.content {
            Content::Text(_) | Content::Custom { .. } => self.text_height.max(4.0 * LINE_HEIGHT),
            Content::Image(None) => 152.0,
            Content::Image(Some(path)) => {
                let bounds = vec2(width - 2.0 * NODE_INSET, limit);
                images::fitted(ctx, path, bounds, 144.0).y.max(64.0)
            }
        };
        let preferred = def.and_then(|d| d.height).or_else(|| {
            (def.is_some_and(Definition::custom_view) && !self.menu.native).then_some(240.0)
        });
        vec2(
            width,
            preferred.map_or(HEADER + height.min(limit) + notice + NODE_INSET, |h| {
                h.max(128.0).min(available.y)
            }),
        )
    }

    pub(super) fn is_image(&self) -> bool {
        matches!(self.content, Content::Image(_))
    }

    pub(super) fn actions(
        &mut self,
        ui: &Ui,
        click: Option<Pos2>,
        def: Option<&Definition>,
        action: &mut Interaction,
    ) {
        let target = match &self.content {
            Content::Text(_) | Content::Custom { .. } => Target::Text,
            Content::Image(path) => Target::Image {
                loaded: path.is_some(),
            },
        };
        if let Some(command) = self.menu.show(
            ui,
            self.id,
            click,
            target,
            def.is_some_and(Definition::custom_view),
            action,
        ) {
            let result = match command {
                ImageAction::Pick => attachments::pick_image(),
                ImageAction::Paste => attachments::paste_image(ui, true),
            };
            self.set_image(ui, result, action);
        }
    }

    pub(super) fn set_image(
        &mut self,
        ui: &Ui,
        result: Result<Option<PathBuf>, String>,
        action: &mut Interaction,
    ) {
        match result {
            Ok(Some(path)) => {
                if let Content::Image(current) = &mut self.content {
                    if current.as_ref() != Some(&path) || self.collapsed {
                        action.edits.push(Edit::Image(
                            self.id,
                            current.replace(path),
                            self.collapsed,
                        ));
                    }
                }
                self.notice.clear();
            }
            Ok(None) => return,
            Err(message) => {
                self.notice = message;
                if self.collapsed {
                    action.edits.push(Edit::Fold(self.id));
                }
            }
        }
        self.collapsed = false;
        self.focus = true;
        ui.ctx().request_repaint();
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        expanded: f32,
        editing: bool,
        def: Option<&Definition>,
        root: &Path,
        action: &mut Interaction,
    ) {
        let colors = Palette::from_visuals(ui.visuals());
        let bounds = ui.max_rect();
        let header = bounds.with_max_y(bounds.top() + HEADER);
        let handle = ui
            .interact(
                header,
                board::header_id(ui.layer_id()),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::Grab)
            .on_hover_text("拖动以移动，双击可折叠或展开，右键打开节点菜单");
        let (text, source) = match &self.content {
            Content::Text(text) => (text.as_str(), None),
            Content::Image(path) => ("", path.as_deref()),
            Content::Custom { text, source, .. } => (text.as_str(), source.as_deref()),
        };
        let name = source
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let symbol = def.map_or(Symbol::Package, Definition::icon);
        let title = match &self.content {
            Content::Text(_) if self.collapsed && !text.trim().is_empty() => {
                text.trim().lines().next().unwrap_or("文字")
            }
            Content::Text(_) => def.and_then(|d| d.title.as_deref()).unwrap_or("文字"),
            Content::Image(_) => def.and_then(|d| d.title.as_deref()).unwrap_or("图片"),
            Content::Custom { .. } if def.is_none() => "插件未安装 · 原始内容",
            Content::Custom { .. } => def
                .and_then(|d| d.title.as_deref())
                .unwrap_or(self.content.kind()),
        };
        let icon = header.left_center() + vec2(24.0, 0.0);
        widgets::glyph(ui.painter(), symbol, icon, 0.95, colors.secondary);
        widgets::text_line(
            ui,
            header
                .with_min_x(icon.x + 16.0)
                .with_max_x(header.right() - NODE_INSET),
            title,
            theme::title_font(ui, 14.0),
            colors.text,
        );
        board::move_node(
            &handle,
            self.id,
            &mut self.position,
            &mut self.collapsed,
            &mut self.focus,
            action,
        );
        let Some(mut body) = board::body(ui, HEADER, expanded, self.collapsed) else {
            return;
        };
        let editor = Self::editor_id(self.id);
        let mut native = true;
        if let Some(def) = def.filter(|d| d.custom_view() && !self.menu.native) {
            let input = Input {
                id: &def.id,
                title,
                text,
                name,
                dark: body.visuals().dark_mode,
                ..Default::default()
            };
            let image = if self.is_image() { source } else { None };
            let view = super::plugin_view::show(&mut body, def, input, root, image, 56.0);
            if let Some(value) = view.set.filter(|v| v != text) {
                if let Content::Text(current) | Content::Custom { text: current, .. } =
                    &mut self.content
                {
                    if let Some(edit) =
                        Self::replace_text(body.ctx(), self.id, current, value, editing)
                    {
                        action.edits.push(edit);
                    }
                    action.changed = true;
                    body.ctx().request_repaint();
                }
            }
            native = view.native;
        }
        let ready = body.is_enabled()
            && !body.is_sizing_pass()
            && body.memory(|m| m.allows_interaction(body.layer_id()));
        if ready && self.focus && (native || self.is_image()) {
            body.memory_mut(|m| m.request_focus(editor));
            self.focus = false;
        }
        if self.is_image()
            && ready
            && body
                .memory(|m| (m.has_focus(editor) || m.has_focus(handle.id)) && !m.any_popup_open())
        {
            self.set_image(ui, attachments::paste_image(&body, false), action);
        }
        if !native {
            self.focus = false;
            return;
        }
        let mut rect = body.max_rect().shrink2(vec2(NODE_INSET, 0.0));
        rect.set_bottom(rect.bottom() - NODE_INSET);
        match &mut self.content {
            Content::Text(text) | Content::Custom { text, .. } => {
                // Preserve the pre-edit text even if the first input arrives with focus.
                let before = (!editing).then(|| Arc::clone(text));
                let output = if let Some(value) = Arc::get_mut(text) {
                    edit_text(&mut body, rect, self.id, editor, value, action)
                } else {
                    // A save or the open editing session still references this text.
                    // TextEdit can read it directly and only copies it on a change.
                    let mut value = Cow::Borrowed(text.as_str());
                    let height = edit_text(&mut body, rect, self.id, editor, &mut value, action);
                    if let Cow::Owned(updated) = value {
                        *text = Arc::new(updated);
                    }
                    height
                };
                if action.editor.is_some_and(|(id, _, _)| id == self.id) {
                    action.note_start = before;
                }
                if self.text_height != output {
                    self.text_height = output;
                    ui.ctx().request_repaint();
                }
            }
            Content::Image(path) => {
                if !self.notice.is_empty() {
                    let row = rect.with_min_y(rect.bottom() - NOTICE_HEIGHT);
                    let clipped = widgets::text_line(
                        &body,
                        row,
                        &self.notice,
                        FontId::proportional(12.0),
                        colors.destructive,
                    );
                    if clipped {
                        body.interact(row, editor.with("error"), Sense::hover())
                            .on_hover_text(&self.notice);
                    }
                    rect.set_bottom(row.top());
                }
                if let Some(path) = path {
                    let size = images::fitted(body.ctx(), path, rect.size(), 144.0);
                    images::thumbnail(
                        &body,
                        Rect::from_center_size(rect.center(), size),
                        editor,
                        path,
                        false,
                        editor,
                    );
                } else if choose_image(&body, rect, editor, colors) {
                    self.set_image(ui, attachments::pick_image(), action);
                }
            }
        }
    }
    pub(super) fn editor_id(id: Uuid) -> Id {
        Id::new(("node_content", id))
    }

    pub(super) fn replace_text(
        ctx: &egui::Context,
        id: Uuid,
        current: &mut Arc<String>,
        value: String,
        editing: bool,
    ) -> Option<Edit> {
        let editor = Self::editor_id(id);
        let edit = (!editing).then(|| Edit::text(id, editor, current, &value));
        *current = Arc::new(value);
        ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(editor));
        edit
    }
}

fn edit_text(
    ui: &mut Ui,
    rect: Rect,
    node: Uuid,
    editor: Id,
    text: &mut dyn egui::TextBuffer,
    action: &mut Interaction,
) -> f32 {
    let menu_open = ui.memory(|m| m.any_popup_open());
    let command = text_menu::draft(ui, editor, text.as_str());
    if command == Some(Key::V) {
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
    }
    let event = command.and_then(text_menu::event);
    if let Some(event) = &event {
        ui.input_mut(|i| i.events.push(event.clone()));
    }
    let selection = rect.expand2(vec2(3.0, 0.0));
    let mut output = multiline(
        ui,
        node,
        rect,
        selection,
        TextEdit::multiline(&mut *text)
            .id(editor)
            .hint_text("输入文字…"),
    );
    super::text_drag::drop_in_editor(ui, node, selection, &mut output, text);
    if event.is_some() {
        ui.input_mut(|i| i.events.pop());
    }
    if !menu_open && output.response.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
        output.response.surrender_focus();
    }
    action.changed |= output.response.changed();
    action.track_editor(node, &output.response, text.as_str().is_empty());
    output.galley.size().y
}

fn choose_image(ui: &Ui, rect: Rect, id: Id, colors: Palette) -> bool {
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "选择图片"));
    let painter = ui.painter();
    painter.rect_filled(rect, 12, colors.glass_recessed);
    colors.interaction(painter, &response, rect, 12, false);
    let center = rect.center();
    widgets::glyph(
        painter,
        Symbol::Image,
        center - vec2(0.0, 24.0),
        1.55,
        colors.secondary,
    );
    painter.text(
        center + vec2(0.0, 3.0),
        Align2::CENTER_CENTER,
        "选择图片",
        FontId::proportional(14.0),
        colors.accent,
    );
    painter.text(
        center + vec2(0.0, 25.0),
        Align2::CENTER_CENTER,
        if cfg!(target_os = "macos") {
            "或按 ⌘V 粘贴"
        } else {
            "或按 Ctrl+V 粘贴"
        },
        FontId::proportional(12.0),
        colors.secondary,
    );
    response.clicked()
}
