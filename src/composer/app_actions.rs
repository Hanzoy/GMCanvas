use super::menus::Connection;
use crate::{
    agent_settings::Page,
    agents::{Agent, Settings},
    canvas_actions::Action,
    home::display_path,
    shell, theme, CanvasApp,
};
use eframe::egui::{ThemePreference, Ui, ViewportCommand};
use serde_json::{json, Value};
use std::path::Path;

fn agent_by_id(settings: &Settings, id: &str) -> Result<Agent, String> {
    settings
        .targets()
        .find(|agent| agent.id() == id)
        .ok_or_else(|| "找不到对应的 Agent，请先调用 agents。".into())
}

impl CanvasApp {
    pub(super) fn app_action(
        &mut self,
        action: Action,
        ui: &Ui,
        layout: &shell::Layout,
        frame: &mut eframe::Frame,
    ) -> Result<Value, String> {
        let ctx = ui.ctx();
        match action {
            Action::Agents {} => {
                let available = super::menus::available_agents(&self.agents);
                let agents: Vec<_> = self.agents.targets().map(|agent| json!({
                    "id": agent.id(), "name": self.agents.name(&agent),
                    "enabled": self.agents.enabled(&agent), "available": available.contains(&agent)
                })).collect();
                let plugins: Vec<_> = self
                    .agents
                    .node_plugins
                    .installed()
                    .map(|(id, name, _)| json!({"id":id, "name":name}))
                    .collect();
                return Ok(
                    json!({"agents":agents, "default":self.agents.default_agent().id(), "canvas_plugins":plugins}),
                );
            }
            Action::Accounts { agent } => {
                let target = agent_by_id(&self.agents, &agent)?;
                let accounts = self
                    .settings_ui
                    .account_summaries(ctx, &self.agents, &target, true);
                let local = self.agents.local.get(&agent);
                let cli = local
                    .and_then(|l| {
                        l.cli_provider
                            .as_ref()
                            .map(|p| format!("provider:{p}"))
                            .or_else(|| l.cli_active_account.map(|id| format!("account:{id}")))
                    })
                    .or_else(|| match target {
                        Agent::Claude => Some(Connection::ClaudeLocal.id()),
                        Agent::DeepSeek => Some("deepseek:local".into()),
                        _ => None,
                    });
                let default = local
                    .and_then(|l| l.default_connection.as_deref())
                    .unwrap_or("auto");
                return Ok(
                    json!({"agent":agent, "accounts":accounts, "cli_connection":cli,
                    "default_connection":default,
                    "new_connection":self.agents.new_conversation(target).connection_id(&self.agents)}),
                );
            }
            Action::Balance {
                agent,
                connection,
                mode,
            } => {
                let target = agent_by_id(&self.agents, &agent)?;
                let refresh = match mode.as_deref() {
                    None => false,
                    Some("refresh") => true,
                    _ => return Err("余额查询仅支持 mode=refresh 或省略 mode。".into()),
                };
                let report =
                    self.settings_ui
                        .balance(ctx, &self.agents, &target, &connection, refresh)?;
                return Ok(json!(report));
            }
            Action::Projects {} => {
                let paths: Vec<_> = self
                    .sidebar_projects
                    .iter()
                    .map(|p| display_path(p))
                    .collect();
                return Ok(json!({"projects":paths}));
            }
            Action::Sidebar { enabled } => layout.set_sidebar(ui, enabled),
            Action::ReorderProject { path, index } => {
                let projects = &mut self.sidebar_projects;
                let from = projects
                    .iter()
                    .position(|p| p == &path || Path::new(&display_path(p)) == path)
                    .ok_or("侧栏中没有此项目。")?;
                if index >= projects.len() {
                    return Err("项目位置超出侧栏范围。".into());
                }
                shell::reorder_project(projects, from, index);
                self.flush_settings(frame);
            }
            _ if self.settings_ui.has_pending_edits(self.settings_open) => {
                return Err("请先完成设置编辑或账号登录，再执行此操作。".into());
            }
            Action::AccountDefault { agent, connection } => {
                let target = agent_by_id(&self.agents, &agent)?;
                if target == Agent::Antigravity
                    || (matches!(target, Agent::Plugin(_))
                        && self.agents.api_protocol(&target).is_none())
                {
                    return Err("此 Agent 仅使用本机登录。".into());
                }
                if connection == "deepseek:api-key"
                    && target == Agent::DeepSeek
                    && !self
                        .settings_ui
                        .harness_account(ctx, &self.agents, None)
                        .has_key
                {
                    return Err("未检测到本机 API Key，请刷新账号后重试。".into());
                }
                self.agents.set_default_connection(
                    &target,
                    (connection != "auto").then_some(connection.as_str()),
                )?;
                self.settings_ui.changed = true;
            }
            Action::AccountRemark {
                agent,
                connection,
                text,
            } => {
                let target = agent_by_id(&self.agents, &agent)?;
                if let Some(profile) = self.agents.local.get_mut(&agent).and_then(|local| {
                    local
                        .accounts
                        .iter_mut()
                        .find(|p| Connection::Account(p).id() == connection)
                }) {
                    let changed = self
                        .settings_ui
                        .account_panel(&agent)
                        .save_remark(profile, &text);
                    self.settings_ui.changed |= changed;
                } else {
                    let index = self
                        .agents
                        .providers
                        .iter()
                        .position(|p| {
                            self.agents.accepts(&target, p) && Connection::Api(p).id() == connection
                        })
                        .ok_or("此 Agent 没有对应的可编辑账号。")?;
                    self.settings_ui
                        .set_provider_remark(&mut self.agents.providers[index], text);
                }
            }
            Action::Settings { mode, agent } => {
                if agent.is_some() && mode != "agents" {
                    return Err("仅 agents 页面支持指定 Agent。".into());
                }
                match mode.as_str() {
                    "appearance" => self.settings_ui.page = Some(Page::Appearance),
                    "agents" => {
                        let target = agent
                            .as_deref()
                            .map(|id| agent_by_id(&self.agents, id))
                            .transpose()?;
                        self.settings_ui.open_agents(target, false);
                    }
                    "plugins" => self.settings_ui.page = Some(Page::Plugins),
                    "about" => self.settings_ui.page = Some(Page::About),
                    "close" => self.settings_ui.dismiss_row_actions(),
                    _ => return Err("未知的设置页面。".into()),
                }
                self.settings_open = mode != "close";
                ctx.memory_mut(|m| m.close_popup());
            }
            Action::Refresh {} => {
                self.settings_open = true;
                self.settings_ui.open_agents(None, true);
                ctx.memory_mut(|m| m.close_popup());
                ctx.request_repaint();
                return Ok(json!({"refresh":"requested"}));
            }
            Action::Appearance { mode } => {
                match mode.as_str() {
                    "clear" | "soft" => {
                        let glass = self.glass.as_mut().ok_or("当前窗口不支持玻璃效果。")?;
                        self.clear_glass = mode == "clear";
                        glass.set_clear(self.clear_glass);
                        self.settings_ui.changed = true;
                    }
                    _ => {
                        ctx.set_theme(match mode.as_str() {
                            "system" => ThemePreference::System,
                            "light" => ThemePreference::Light,
                            "dark" => ThemePreference::Dark,
                            _ => return Err("未知的外观选项。".into()),
                        });
                        theme::sync_window_theme(ctx);
                    }
                }
                ctx.request_discard("settings appearance changed");
            }
            Action::AgentConfig { agent, mode } => {
                let agent = agent_by_id(&self.agents, &agent)?;
                if agent == Agent::Api {
                    return Err("模型 API 由账号配置管理，不能设为默认 Agent 或切换开关。".into());
                }
                match mode.as_str() {
                    "enable" | "disable" => self.settings_ui.set_agent_enabled(
                        ctx,
                        &mut self.agents,
                        &agent,
                        mode == "enable",
                    ),
                    "default" if self.agents.enabled(&agent) => {
                        self.agents.default_agent = Some(agent);
                        self.settings_ui.changed = true;
                    }
                    "default" => return Err("请先启用该 Agent。".into()),
                    _ => return Err("未知的 Agent 配置操作。".into()),
                }
            }
            Action::InstallPlugin { path } => {
                let raw =
                    std::fs::read_to_string(path).map_err(|e| format!("读取插件清单失败：{e}"))?;
                self.settings_ui
                    .install_canvas_plugin(&mut self.agents, &raw)?;
            }
            Action::RemovePlugin { kind } => {
                if !self
                    .agents
                    .node_plugins
                    .installed()
                    .any(|(id, _, _)| id == kind)
                {
                    return Err("找不到已安装的画布节点插件。".into());
                }
                self.settings_ui
                    .remove_canvas_plugin(&mut self.agents, &kind);
            }
            Action::OpenProject { path, enabled } => {
                let path = self.active.as_ref().ok_or("当前项目已关闭。")?.join(path);
                self.open_project(&path, enabled.unwrap_or(false), frame);
                if let Some(error) = self.project_error.take() {
                    return Err(error);
                }
                if self.settings_open {
                    self.settings_open = false;
                    self.settings_ui.changed = true;
                }
                ctx.memory_mut(|m| m.close_popup());
                ctx.send_viewport_cmd(ViewportCommand::Title(crate::window_title(
                    self.active.as_deref(),
                )));
            }
            Action::Home {} => {
                self.active = None;
                self.settings_open = false;
                self.project_error = None;
                ctx.memory_mut(|m| m.close_popup());
                self.flush_settings(frame);
            }
            _ => return Err("此操作不属于应用设置或项目管理。".into()),
        }
        ctx.request_repaint();
        Ok(json!({"ok":true}))
    }
}
