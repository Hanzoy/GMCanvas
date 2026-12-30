use super::{cards::Content, Interaction, Node};
pub(super) use crate::agents::Connection;
use crate::{
    agent_settings::Page,
    agents::{
        account::Profile, balance::Report, quota::QuotaReport, Agent, CodexPermission,
        Conversation, HarnessRoute, Provider, Settings,
    },
    node_plugins::Definition,
    settings::controls::{self as widgets, Symbol},
    theme::Palette,
    viewport::Viewport,
};
use eframe::egui::{
    self, vec2, CursorIcon, FontId, Key, Rect, Response, ScrollArea, Sense, Ui, WidgetInfo,
    WidgetType,
};

pub(super) fn popup(ui: &Ui, trigger: &Response, width: f32, body: impl FnOnce(&mut Ui)) -> bool {
    popup_frame(ui, trigger, width, |ui| {
        ScrollArea::vertical()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(width);
                body(ui);
            });
    })
}

pub(crate) fn popup_frame(
    ui: &Ui,
    trigger: &Response,
    width: f32,
    body: impl FnOnce(&mut Ui),
) -> bool {
    let id = trigger.id.with("choices");
    if trigger.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    if !ui.memory(|m| m.is_popup_open(id)) {
        return false;
    }
    let screen = ui.ctx().screen_rect();
    let anchor = ui
        .ctx()
        .layer_transform_to_global(trigger.layer_id)
        .unwrap_or_default()
        * trigger.rect;
    let above = anchor.top() - screen.top();
    let below = screen.bottom() - anchor.bottom();
    let side = if above > below {
        egui::AboveOrBelow::Above
    } else {
        egui::AboveOrBelow::Below
    };
    let height = (above.max(below) - 24.0).max(42.0);
    egui::popup_above_or_below_widget(
        ui,
        id,
        trigger,
        side,
        egui::PopupCloseBehavior::CloseOnClickOutside,
        |ui| {
            ui.set_width(width);
            ui.set_max_height(height);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            body(ui);
        },
    );
    // A context menu's pointer anchor is not a focusable widget.
    if trigger.sense.is_focusable() && ui.input(|i| i.key_pressed(Key::Escape)) {
        trigger.request_focus();
    }
    ui.memory(|m| m.is_popup_open(id))
}

const DETAIL_ROW_HEIGHT: f32 = 48.0;

pub(super) enum MenuStyle<'a> {
    Compact,
    Icon(Symbol),
    Account(widgets::AccountAvatar<'a>),
}

impl MenuStyle<'_> {
    fn paint_selector_icon(self, ui: &Ui, rect: Rect, colors: Palette, ink: egui::Color32) {
        let center = rect.left_center() + vec2(15.0, 0.0);
        match self {
            Self::Compact => {}
            Self::Account(portrait) => widgets::account_avatar(ui, center, 20.0, portrait, colors),
            Self::Icon(icon) => {
                let tint = match icon {
                    Symbol::Bolt => colors.accent,
                    Symbol::Effort | Symbol::Edit => colors.secondary,
                    Symbol::Unlock => colors.warning,
                    _ => ink,
                };
                widgets::glyph(ui.painter(), icon, center, 0.96, tint);
            }
        }
    }
}

pub(super) fn compact_option(ui: &mut Ui, label: &str, hint: Option<&str>, selected: bool) -> bool {
    option(ui, MenuStyle::Compact, label, hint, selected)
}

fn option(
    ui: &mut Ui,
    style: MenuStyle<'_>,
    label: &str,
    detail: Option<&str>,
    selected: bool,
) -> bool {
    matches!(
        option_row(ui, style, label, detail, selected, None),
        Some(RowAction::Pick)
    )
}

enum RowAction {
    Pick,
    Refresh,
}

enum Meter<'a> {
    Money(&'a Report),
    Quota(&'a QuotaReport),
}

fn option_row(
    ui: &mut Ui,
    style: MenuStyle<'_>,
    label: &str,
    detail: Option<&str>,
    selected: bool,
    meter: Option<Meter<'_>>,
) -> Option<RowAction> {
    let compact = matches!(style, MenuStyle::Compact);
    let colors = Palette::from_visuals(ui.visuals());
    let subtitle = detail.filter(|_| !compact);
    let height = if compact {
        28.0
    } else if subtitle.is_some() || matches!(style, MenuStyle::Account(_)) {
        DETAIL_ROW_HEIGHT
    } else {
        34.0
    };
    let (id, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let width = match meter {
        Some(Meter::Money(report)) => widgets::balance_width(ui, report),
        Some(Meter::Quota(_)) => 36.0,
        None => 0.0,
    };
    let meter_rect = Rect::from_center_size(
        rect.right_center() - vec2(29.0 + width * 0.5, 0.0),
        vec2(width, 36.0),
    );
    let pick = if meter.is_some() {
        rect.with_max_x(meter_rect.left())
    } else {
        rect
    };
    let r = ui.interact(pick, id, Sense::click());
    r.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            label,
        )
    });
    let p = ui.painter();
    let highlight = selected && !compact;
    if highlight {
        p.rect_filled(rect, 8, colors.selection);
    }
    colors.interaction(p, &r, rect, 8, highlight);
    let mut text = rect
        .shrink2(vec2(10.0, 0.0))
        .with_max_x(meter_rect.left() - if meter.is_some() { 6.0 } else { 1.0 });
    if let MenuStyle::Account(portrait) = style {
        widgets::account_avatar(
            ui,
            text.left_center() + vec2(14.0, 0.0),
            30.0,
            portrait,
            colors,
        );
        text.set_left(text.left() + 38.0);
    } else if let MenuStyle::Icon(icon) = style {
        widgets::glyph(
            p,
            icon,
            text.left_center() + vec2(9.0, 0.0),
            0.81,
            if matches!(icon, Symbol::Unlock) {
                colors.warning
            } else {
                colors.text
            },
        );
        text.set_left(text.left() + 28.0);
    }
    if selected {
        widgets::glyph(
            p,
            Symbol::Check,
            rect.right_center() - vec2(16.0, 0.0),
            if compact { 1.0 } else { 1.1 },
            colors.accent,
        );
    }
    let mut detail_clipped = false;
    if let Some(note) = subtitle {
        detail_clipped = widgets::text_line(
            ui,
            text.translate(vec2(0.0, 9.0)),
            note,
            FontId::proportional(12.0),
            colors.secondary,
        );
        text = text.translate(vec2(0.0, -9.0));
    }
    let font = FontId::proportional(if compact { 13.0 } else { 14.0 });
    let clipped = widgets::text_line(ui, text, label, font, colors.text);
    let mut r = r.on_hover_cursor(CursorIcon::PointingHand);
    if let Some(note) = subtitle.filter(|_| detail_clipped) {
        r = r.on_hover_text(format!("{label}\n{note}"));
    } else if clipped {
        r = r.on_hover_text(label);
    }
    if let Some(note) = detail.filter(|_| compact) {
        r = r.on_hover_text(note);
    }
    let refresh = match meter {
        Some(Meter::Money(report)) => {
            widgets::balance_control(ui, meter_rect, id.with("balance"), report, true)
        }
        Some(Meter::Quota(report)) => {
            widgets::quota_control(ui, meter_rect, id.with("quota"), Some(report), true, colors)
        }
        None => false,
    };
    if refresh {
        ui.ctx().request_repaint();
        Some(RowAction::Refresh)
    } else if r.clicked() {
        ui.memory_mut(|m| m.close_popup());
        Some(RowAction::Pick)
    } else {
        None
    }
}

pub(super) fn selector(
    ui: &Ui,
    bounds: Rect,
    kind: &str,
    label: &str,
    style: MenuStyle<'_>,
) -> Response {
    let colors = Palette::from_visuals(ui.visuals());
    let tool = matches!(kind, "模型" | "思考深度" | "生成速度" | "项目权限");
    let font = FontId::proportional(13.0);
    let ink = if tool { colors.text } else { colors.secondary };
    let p = ui.painter();
    let icon_only = matches!(kind, "思考深度" | "生成速度") && bounds.width() < 70.0;
    let start = if icon_only {
        26.0
    } else if !matches!(style, MenuStyle::Compact) {
        29.0
    } else if kind == "模型" {
        6.0
    } else {
        9.0
    };
    let w = if icon_only {
        0.0
    } else {
        p.layout_no_wrap(label.to_owned(), font.clone(), ink)
            .size()
            .x
    };
    let rect = bounds.with_max_x((bounds.left() + start + w + 24.0).min(bounds.right()));
    let r = ui.interact(rect, ui.id().with(kind), Sense::click());
    let hint = if kind == "思考深度" && matches!(style, MenuStyle::Icon(Symbol::Bolt)) {
        format!("{kind} · {label} · 快速模式已开启")
    } else if kind == "思考深度" && label.starts_with(kind) {
        label.to_owned()
    } else {
        format!("{kind} · {label}")
    };
    r.widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, ui.is_enabled(), &hint));
    let open = ui.memory(|m| m.is_popup_open(r.id.with("choices")));
    if open {
        p.rect_filled(rect, 9, colors.selection);
    }
    colors.interaction(p, &r, rect, 9, open);
    style.paint_selector_icon(ui, rect, colors, ink);
    if !icon_only {
        widgets::text_line(
            ui,
            rect.with_min_x(rect.left() + start)
                .with_max_x(rect.right() - 20.0),
            label,
            font,
            ink,
        );
    }
    widgets::glyph(
        p,
        Symbol::ChevronDown,
        rect.right_center() - vec2(12.0, 0.0),
        0.84,
        colors.muted,
    );
    r.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint)
}

pub(super) enum Add {
    Chat(Agent),
    Card(Content),
    Files,
}

pub(super) fn available_agents(settings: &Settings) -> Vec<Agent> {
    let default = settings.default_agent();
    let mut agents: Vec<_> = settings
        .targets()
        .filter(|agent| {
            settings.enabled(agent)
                && match agent {
                    Agent::Api => settings
                        .providers
                        .iter()
                        .any(|p| settings.accepts(agent, p)),
                    _ => settings.executable(agent).is_some(),
                }
        })
        .collect();
    agents.sort_by_key(|agent| *agent != default);
    agents
}

pub(super) fn add_node_menu(
    ui: &Ui,
    click: Option<egui::Pos2>,
    view: &Viewport,
    settings: &Settings,
    action: &mut Interaction,
) -> Option<(Add, [f64; 2])> {
    let id = ui.id().with("add_node");
    let menu = id.with("choices");
    let submenu = menu.with("agents");
    if let Some(pos) = click {
        // Keep the menu on screen and the insertion point on the canvas.
        let world = view.screen_to_world(pos, ui.max_rect());
        // Check local commands once when opening, not on every frame of the popup.
        let default = settings.default_agent();
        let agents = available_agents(settings);
        ui.memory_mut(|m| {
            m.data.insert_temp(id, (pos, world, agents, default));
            m.data.remove::<Rect>(submenu);
            m.open_popup(menu);
        });
    }
    if !ui.memory(|m| m.is_popup_open(menu)) {
        return None;
    }
    let (pos, world, agents, default) =
        ui.data(|d| d.get_temp::<(egui::Pos2, [f64; 2], Vec<Agent>, Agent)>(id))?;
    let point = Rect::from_center_size(pos, egui::Vec2::ZERO);
    let anchor = ui.interact(point, id, Sense::hover());
    let mut add = None;
    popup(ui, &anchor, 192.0, |ui| {
        let colors = Palette::from_visuals(ui.visuals());
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new("添加节点")
                    .small()
                    .color(colors.secondary),
            );
        });
        widgets::divider(ui);
        let chat = settings.node_plugins.get("chat").unwrap();
        agent_submenu(ui, submenu, chat, settings.name(&default), |ui| {
            if agents.is_empty() && action_row(ui, Symbol::Settings, "配置 Agent…").clicked() {
                action.settings = Some(Page::Agents);
                ui.memory_mut(|m| m.close_popup());
            }
            for agent in agents {
                let hint = (agent == default).then_some("默认");
                let row =
                    action_row_with_hint(ui, Symbol::agent(&agent), settings.name(&agent), hint);
                if row.clicked() {
                    ui.memory_mut(|m| m.close_popup());
                    add = Some((Add::Chat(agent), world));
                }
            }
        });
        for node in settings.node_plugins.nodes().filter(|n| n.id != "chat") {
            if action_row(ui, node.icon(), node.menu()).clicked() {
                ui.memory_mut(|m| m.close_popup());
                add = Some((Add::Card(Content::new(node)), world));
            }
        }
        widgets::divider(ui);
        if action_row(ui, Symbol::Plus, "从文件添加…").clicked() {
            ui.memory_mut(|m| m.close_popup());
            add = Some((Add::Files, world));
        }
    });
    add
}

fn agent_submenu(
    ui: &mut Ui,
    id: egui::Id,
    chat: &Definition,
    default_name: &str,
    body: impl FnOnce(&mut Ui),
) {
    let row = action_row(ui, chat.icon(), chat.menu());
    let colors = Palette::from_visuals(ui.visuals());
    widgets::glyph(
        ui.painter(),
        Symbol::Chevron,
        row.rect.right_center() - vec2(15.0, 0.0),
        1.0,
        colors.secondary,
    );
    let frame = egui::Frame::popup(ui.style());
    let margin = frame.total_margin();
    // Anchor at the popup's outer edge, including its padding and stroke.
    let parent = row.rect + margin;
    if !row.hovered() && !row.clicked() {
        let Some(child) = ui.data(|d| d.get_temp::<Rect>(id)) else {
            return;
        };
        // Keep the submenu open while moving diagonally towards a lower item.
        let (inside, approaching) = ui.input(|i| {
            let p = &i.pointer;
            let Some(pos) = p.hover_pos() else {
                return (false, false);
            };
            (
                child.contains(pos)
                    || (parent.x_range().contains(pos.x) && row.rect.y_range().contains(pos.y)),
                !p.is_still() && child.intersects_ray(pos, p.direction()),
            )
        });
        if !inside {
            if !approaching {
                ui.data_mut(|d| d.remove::<Rect>(id));
                return;
            }
            ui.ctx().request_repaint();
        }
        ui.painter()
            .rect_filled(row.rect, 8, colors.text.gamma_multiply(0.065));
    }
    let screen = ui.ctx().screen_rect().shrink(4.0);
    let left = parent.left() - screen.left();
    let right = screen.right() - parent.right();
    // Allow the default row to show both the Agent name and its trailing hint.
    let name_width = ui
        .painter()
        .layout_no_wrap(default_name.into(), FontId::proportional(14.0), colors.text)
        .size()
        .x;
    let preferred = (name_width.ceil() + 82.0).clamp(184.0, 216.0);
    let width = (left.max(right) - margin.sum().x).clamp(120.0, preferred);
    let (pivot, pos) = if right >= width + margin.sum().x {
        (egui::Align2::LEFT_TOP, parent.right_top())
    } else {
        (egui::Align2::RIGHT_TOP, parent.left_top())
    };
    let child = egui::Area::new(id)
        .kind(egui::UiKind::Popup)
        .order(egui::Order::Foreground)
        .pivot(pivot)
        .fixed_pos(pos)
        .constrain_to(screen)
        .sense(Sense::hover())
        .show(ui.ctx(), |ui| {
            frame.show(ui, |ui| {
                ui.set_width(width);
                ui.set_max_height(screen.height() - margin.sum().y);
                ui.spacing_mut().item_spacing.y = 2.0;
                ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .show(ui, body);
            });
        });
    ui.data_mut(|d| d.insert_temp(id, child.response.rect));
}

impl Node {
    pub(super) fn permission_menu(
        &mut self,
        ui: &mut Ui,
        bar: Rect,
        settings: &Settings,
        action: &mut Interaction,
    ) -> Rect {
        use CodexPermission::{FullAccess, ReadOnly, WorkspaceWrite};
        let current = self.chat.permission(settings);
        let label = current.label();
        let icon = |mode| match mode {
            ReadOnly => Symbol::Lock,
            WorkspaceWrite => Symbol::Edit,
            FullAccess => Symbol::Unlock,
        };
        let compact = bar.width() < 300.0;
        let width = if compact {
            30.0
        } else if current == ReadOnly {
            81.0
        } else {
            107.0
        };
        let bounds = bar.with_min_x(bar.right() - width);
        let mut controls = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("permissions")
                .max_rect(bounds),
        );
        if self.is_running() {
            controls.disable();
        }
        let button = if compact {
            widgets::icon_button(&mut controls, icon(current), label, 8)
                .on_hover_text(format!("项目权限 · {label}"))
        } else {
            selector(
                &controls,
                bounds,
                "项目权限",
                label,
                MenuStyle::Icon(icon(current)),
            )
        };
        let button = button.on_disabled_hover_text("回复结束后可切换权限");
        popup(ui, &button, 302.0, |ui| {
            for (mode, detail) in [
                (ReadOnly, "查看项目、分析代码，不修改文件"),
                (WorkspaceWrite, "允许修改项目文件、运行构建和测试"),
                (FullAccess, "可联网、修改项目外文件，不逐条确认"),
            ] {
                if option(
                    ui,
                    MenuStyle::Icon(icon(mode)),
                    mode.label(),
                    Some(detail),
                    current == mode,
                ) && current != mode
                {
                    self.chat.set_permission(settings, mode);
                    self.runtime.focus_editor = true;
                    action.changed = true;
                }
            }
        });
        bar.with_max_x(bounds.left() - 7.0)
    }

    pub(super) fn connection(
        &mut self,
        ui: &mut Ui,
        bounds: Rect,
        settings: &Settings,
        settings_ui: &mut crate::agent_settings::State,
        action: &mut Interaction,
    ) {
        let chat = &mut self.chat;
        let (profiles, current) = chat.profiles(settings);
        let has_providers = chat.providers(settings).next().is_some();
        let harness = (chat.agent == Agent::DeepSeek
            && chat.provider.is_none()
            && ui.is_rect_visible(bounds))
        .then(|| settings_ui.harness_account(ui.ctx(), settings, chat.account_id));
        let (account, style) = if let Some(id) = &chat.provider {
            match settings.provider(id) {
                Some(p) => (
                    p.name.as_str(),
                    MenuStyle::Account(widgets::AccountAvatar::Initials(&p.name)),
                ),
                None => ("API 账号已删除", MenuStyle::Icon(Symbol::Server)),
            }
        } else if let Some(login) = &harness {
            match chat.harness_route() {
                HarnessRoute::Account => (login.title.as_str(), harness_avatar(login)),
                HarnessRoute::ApiKey => ("本机 API Key", MenuStyle::Icon(Symbol::Server)),
            }
        } else if chat.agent == Agent::Api {
            let label = if has_providers {
                "选择 API 账号"
            } else {
                "尚未添加 API 账号"
            };
            (label, MenuStyle::Icon(Symbol::Server))
        } else {
            let selected = chat
                .account_id
                .or(current.filter(|_| chat.agent == Agent::Codex));
            let profile = selected.and_then(|id| profiles.iter().find(|p| p.id == id));
            let label = match (profile, selected) {
                (Some(p), _) => p.name.as_str(),
                (None, Some(_)) => "账号已移除",
                (None, None) if chat.agent == Agent::Claude && current.is_some() => "原本机账号",
                (None, None) => "本机 CLI",
            };
            let native =
                selected.is_none() && matches!(chat.agent, Agent::Claude | Agent::Antigravity);
            let style = if (profile.is_some() || native) && ui.is_rect_visible(bounds) {
                MenuStyle::Account(
                    settings_ui
                        .account_display(ui.ctx(), settings, &chat.agent, profile, false)
                        .0,
                )
            } else {
                MenuStyle::Icon(Symbol::Account)
            };
            (label, style)
        };
        // A deleted last account must still leave a way back to the native login.
        let can_return = matches!(chat.agent, Agent::Claude | Agent::DeepSeek)
            && (chat.account_id.is_some() || chat.provider.is_some());
        if profiles.is_empty() && !has_providers && harness.is_none() && !can_return {
            let colors = Palette::from_visuals(ui.visuals());
            style.paint_selector_icon(ui, bounds, colors, colors.secondary);
            widgets::text_line(
                ui,
                bounds.with_min_x(bounds.left() + 29.0),
                account,
                FontId::proportional(13.0),
                colors.secondary,
            );
            return;
        }
        let connection = selector(ui, bounds, "账号与连接", account, style);
        popup(ui, &connection, 304.0, |ui| {
            if let Some(picked) =
                connection_menu(ui, settings, settings_ui, chat, profiles, current)
            {
                chat.select_connection(settings, picked, CodexPermission::default());
                self.runtime.notice.clear();
                self.runtime.focus_editor = true;
                action.changed = true;
            }
        });
    }
}

#[derive(Clone, Default)]
pub(super) struct NodeMenu {
    position: egui::Pos2,
    pub native: bool,
}

pub(super) enum Target {
    Chat { running: bool },
    Text,
    Image { loaded: bool },
}

pub(super) enum ImageAction {
    Pick,
    Paste,
}

impl NodeMenu {
    pub(super) fn show(
        &mut self,
        ui: &Ui,
        node: uuid::Uuid,
        click: Option<egui::Pos2>,
        target: Target,
        custom_view: bool,
        action: &mut Interaction,
    ) -> Option<ImageAction> {
        let id = egui::Id::new(("node_actions", node));
        let menu = id.with("choices");
        if let Some(pos) = click {
            self.position = pos;
            ui.memory_mut(|m| m.open_popup(menu));
        }
        if !ui.memory(|m| m.is_popup_open(menu)) {
            return None;
        }
        let point = Rect::from_center_size(self.position, egui::Vec2::ZERO);
        let anchor = ui.interact(point, id, Sense::hover());
        let running = matches!(target, Target::Chat { running: true });
        let mut image = None;
        popup(ui, &anchor, 192.0, |ui| {
            if custom_view {
                let label = if self.native {
                    "显示插件视图"
                } else {
                    "显示原始节点"
                };
                if action_row(ui, Symbol::Plug, label).clicked() {
                    self.native = !self.native;
                    ui.memory_mut(|m| m.close_popup());
                }
                widgets::divider(ui);
            }
            let label = match target {
                Target::Chat { .. } => {
                    if action_row(ui, Symbol::Edit, "重命名").clicked() {
                        action.rename = Some(node);
                        ui.memory_mut(|m| m.close_popup());
                    }
                    if action_row(ui, Symbol::Settings, "Agent 设置").clicked() {
                        action.settings = Some(Page::Agents);
                        ui.memory_mut(|m| m.close_popup());
                    }
                    widgets::divider(ui);
                    "删除对话"
                }
                Target::Image { loaded } => {
                    let label = if loaded {
                        "更换图片…"
                    } else {
                        "选择图片…"
                    };
                    if action_row(ui, Symbol::Image, label).clicked() {
                        image = Some(ImageAction::Pick);
                    }
                    if action_row(ui, Symbol::Copy, "粘贴图片").clicked() {
                        image = Some(ImageAction::Paste);
                    }
                    if image.is_some() {
                        ui.memory_mut(|m| m.close_popup());
                    }
                    widgets::divider(ui);
                    "删除节点"
                }
                Target::Text => "删除节点",
            };
            let remove = ui
                .add_enabled_ui(!running, |ui| {
                    action_row_with_hint(ui, Symbol::Trash, label, Some("Delete"))
                        .on_disabled_hover_text("请先停止回复")
                })
                .inner;
            if remove.clicked() {
                action.remove.push(node);
                ui.memory_mut(|m| m.close_popup());
            }
        });
        image
    }
}

pub(crate) fn action_row(ui: &mut Ui, icon: Symbol, label: &str) -> Response {
    action_row_with_hint(ui, icon, label, None)
}

fn action_row_with_hint(ui: &mut Ui, icon: Symbol, label: &str, hint: Option<&str>) -> Response {
    let colors = Palette::from_visuals(ui.visuals());
    let ink = if matches!(icon, Symbol::Trash) {
        colors.destructive
    } else {
        colors.text
    };
    let (row, r) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    colors.interaction(ui.painter(), &r, row, 8, false);
    widgets::glyph(
        ui.painter(),
        icon,
        row.left_center() + vec2(19.0, 0.0),
        0.9,
        ink,
    );
    let mut text = row
        .with_min_x(row.left() + 38.0)
        .with_max_x(row.right() - 10.0);
    if let Some(hint) = hint {
        let detail = ui.painter().text(
            text.right_center(),
            egui::Align2::RIGHT_CENTER,
            hint,
            FontId::proportional(12.0),
            colors.muted,
        );
        text.set_right(detail.left() - 8.0);
    }
    let clipped = widgets::text_line(ui, text, label, FontId::proportional(14.0), ink);
    let r = r.on_hover_cursor(CursorIcon::PointingHand);
    if clipped {
        r.on_hover_text(label)
    } else {
        r
    }
}

impl Conversation {
    pub(super) fn profiles<'a>(
        &self,
        settings: &'a Settings,
    ) -> (&'a [Profile], Option<uuid::Uuid>) {
        let local = settings
            .local
            .get(&self.agent.id())
            .filter(|_| matches!(self.agent, Agent::Codex | Agent::Claude | Agent::DeepSeek));
        let profiles = local.map_or(&[][..], |l| l.accounts.as_slice());
        let current = local.and_then(|l| l.cli_active_account);
        (profiles, current)
    }

    pub(super) fn providers<'a: 'b, 'b>(
        &'b self,
        settings: &'a Settings,
    ) -> impl Iterator<Item = &'a Provider> + 'b {
        settings
            .providers
            .iter()
            .filter(move |p| settings.accepts(&self.agent, p))
    }
}

fn harness_avatar(login: &crate::agent_settings::HarnessAccount) -> MenuStyle<'_> {
    MenuStyle::Account(login.photo.map_or(
        widgets::AccountAvatar::Initials(&login.title),
        widgets::AccountAvatar::Picture,
    ))
}

fn connection_menu<'a>(
    ui: &mut Ui,
    settings: &'a Settings,
    settings_ui: &mut crate::agent_settings::State,
    chat: &Conversation,
    profiles: &'a [Profile],
    current: Option<uuid::Uuid>,
) -> Option<Connection<'a>> {
    let mut picked = None;
    let selected = chat
        .account_id
        .or(current.filter(|_| chat.agent == Agent::Codex));
    let cli_provider = settings
        .local
        .get("codex")
        .filter(|_| chat.agent == Agent::Codex)
        .and_then(|local| local.cli_provider.as_deref());
    if chat.agent == Agent::Claude {
        let (portrait, quota) =
            settings_ui.account_display(ui.ctx(), settings, &chat.agent, None, true);
        match option_row(
            ui,
            MenuStyle::Account(portrait),
            if current.is_some() {
                "原本机账号"
            } else {
                "本机 CLI"
            },
            Some("Claude Code"),
            chat.provider.is_none() && selected.is_none(),
            quota.map(Meter::Quota),
        ) {
            Some(RowAction::Pick) => picked = Some(Connection::ClaudeLocal),
            Some(RowAction::Refresh) => settings_ui.account_panel("claude").refresh_quota(None),
            None => {}
        }
    }
    if chat.agent == Agent::DeepSeek {
        let login = settings_ui.harness_account(ui.ctx(), settings, None);
        let local = (chat.provider.is_none() && selected.is_none()).then(|| chat.harness_route());
        let account_click = option_row(
            ui,
            harness_avatar(&login),
            &login.title,
            Some(&login.detail),
            local == Some(HarnessRoute::Account),
            login.balance.as_ref().map(Meter::Money),
        );
        match account_click {
            Some(RowAction::Pick) => picked = Some(Connection::Harness(HarnessRoute::Account)),
            Some(RowAction::Refresh) => settings_ui.account_panel("deepseek").refresh_harness(None),
            None => {}
        }
        if login.has_key || local == Some(HarnessRoute::ApiKey) {
            match option_row(
                ui,
                MenuStyle::Icon(Symbol::Server),
                "本机 API Key",
                Some("由 DeepSeek Harness 管理"),
                local == Some(HarnessRoute::ApiKey),
                login.key_balance.as_ref().map(Meter::Money),
            ) {
                Some(RowAction::Pick) => picked = Some(Connection::Harness(HarnessRoute::ApiKey)),
                Some(RowAction::Refresh) => {
                    settings_ui.account_panel("deepseek").refresh_harness(None)
                }
                None => {}
            }
        }
    }
    for profile in profiles {
        if chat.agent == Agent::DeepSeek {
            let login = settings_ui.harness_account(ui.ctx(), settings, Some(profile.id));
            let detail = if current == Some(profile.id) {
                format!("当前 CLI · {}", login.detail)
            } else {
                login.detail.clone()
            };
            match option_row(
                ui,
                harness_avatar(&login),
                &login.title,
                Some(&detail),
                chat.provider.is_none() && selected == Some(profile.id),
                login.balance.as_ref().map(Meter::Money),
            ) {
                Some(RowAction::Pick) => picked = Some(Connection::Account(profile)),
                Some(RowAction::Refresh) => settings_ui
                    .account_panel("deepseek")
                    .refresh_harness(Some(profile.id)),
                None => {}
            }
            continue;
        }
        let mut details = Vec::new();
        if let Some(method) = &profile.method {
            details.push(method.clone());
        }
        if profiles.iter().any(|other| {
            other.id != profile.id
                && other.name.eq_ignore_ascii_case(&profile.name)
                && other.method == profile.method
        }) {
            details.push(profile.id.to_string()[..8].to_owned());
        }
        if cli_provider.is_none() && current == Some(profile.id) {
            details.push("当前 CLI".to_owned());
        }
        if profile.needs_login {
            details.push("需登录".to_owned());
        }
        let detail = details.join(" · ");
        let bounds = Rect::from_min_size(
            ui.next_widget_position(),
            vec2(ui.available_width(), DETAIL_ROW_HEIGHT),
        );
        let (portrait, quota) = if ui.is_rect_visible(bounds) {
            settings_ui.account_display(ui.ctx(), settings, &chat.agent, Some(profile), true)
        } else {
            (widgets::AccountAvatar::Placeholder, None)
        };
        match option_row(
            ui,
            MenuStyle::Account(portrait),
            &profile.name,
            (!detail.is_empty()).then_some(&detail),
            chat.provider.is_none() && selected == Some(profile.id),
            quota.map(Meter::Quota),
        ) {
            Some(RowAction::Pick) => picked = Some(Connection::Account(profile)),
            Some(RowAction::Refresh) => settings_ui
                .account_panel(&chat.agent.id())
                .refresh_quota(Some(profile.id)),
            None => {}
        }
    }
    for provider in chat.providers(settings) {
        let detail = if cli_provider == Some(&provider.id) {
            format!("{} · 当前 CLI", provider.base_url)
        } else {
            provider.base_url.clone()
        };
        let bounds = Rect::from_min_size(
            ui.next_widget_position(),
            vec2(ui.available_width(), DETAIL_ROW_HEIGHT),
        );
        let balance = (settings.enabled(&chat.agent) && ui.is_rect_visible(bounds))
            .then(|| settings_ui.balances.read(ui.ctx(), provider));
        match option_row(
            ui,
            MenuStyle::Account(widgets::AccountAvatar::Initials(&provider.name)),
            &provider.name,
            Some(&detail),
            chat.provider.as_ref() == Some(&provider.id),
            balance.as_ref().map(Meter::Money),
        ) {
            Some(RowAction::Pick) => picked = Some(Connection::Api(provider)),
            Some(RowAction::Refresh) => settings_ui.balances.refresh(Some(&provider.id)),
            None => {}
        }
    }
    picked
}
