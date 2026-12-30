use crate::agents::{
    account,
    balance::{Cache, Report},
    cli_version, models,
    quota::QuotaReport,
    Agent, Job, Protocol, Provider, Settings,
};
use crate::composer::{action_row, popup_frame, ModelSource};
use crate::settings::accounts::AccountPanel;
use crate::settings::controls::{self, AccountAction, Symbol, Tone};
use crate::theme::Palette;
use eframe::egui::{self, Align, ComboBox, Layout, RichText, Stroke, TextEdit, Ui};
use std::{collections::BTreeMap, path::PathBuf};

const AGENT_CARD_GAP: f32 = 8.0;

pub(crate) struct HarnessAccount {
    pub title: String,
    pub detail: String,
    pub status: &'static str,
    pub has_key: bool,
    pub photo: Option<egui::TextureId>,
    pub balance: Option<Report>,
    pub key_balance: Option<Report>,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Page {
    Appearance,
    Agents,
    #[serde(alias = "Providers")]
    Plugins,
    About,
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Self::Appearance => "外观",
            Self::Agents => "Agent",
            Self::Plugins => "插件",
            Self::About => "关于",
        }
    }
}

#[derive(Default)]
pub struct State {
    pub page: Option<Page>,
    pub changed: bool,
    expanded_agent: Option<Agent>,
    reveal_agent: bool,
    refresh_requested: bool,
    detected: BTreeMap<String, Detection>,
    accounts: BTreeMap<String, AccountPanel>,
    pub(crate) balances: Cache,
    browsing_plugins: bool,
    plugin_message: Option<Result<String, String>>,
    form: Option<ProviderForm>,
    provider_error: String,
}

#[derive(Default)]
struct Detection {
    command: String,
    path: Option<PathBuf>,
    version: Option<Result<String, String>>,
    version_job: Option<Job>,
}

impl Detection {
    fn resolve(
        &mut self,
        settings: &Settings,
        agent: &Agent,
        panel: &mut AccountPanel,
        refresh: bool,
    ) {
        let command = settings.command(agent).unwrap_or_default();
        if !refresh && self.command == command {
            return;
        }
        let path = settings.executable(agent);
        if self.command != command || self.path != path {
            panel.clear_rows();
        }
        *self = Self {
            command: command.to_owned(),
            path,
            ..Default::default()
        };
    }
}

struct ProviderForm {
    agent: Agent,
    official: bool,
    original: Provider,
    provider: Provider,
    key: String,
    remove_key: bool,
    models: ModelSource,
    model_search: String,
    deleting: bool,
}

impl ProviderForm {
    fn new(agent: &Agent, provider: Provider) -> Self {
        Self {
            agent: agent.clone(),
            official: if *agent == Agent::DeepSeek {
                provider.deepseek_official()
            } else {
                provider.base_url == provider.protocol.official_base()
            },
            original: provider.clone(),
            provider,
            key: String::new(),
            remove_key: false,
            models: ModelSource::default(),
            model_search: String::new(),
            deleting: false,
        }
    }

    fn create(agent: &Agent, protocol: Protocol, official: bool) -> Self {
        let mut provider = Provider {
            id: uuid::Uuid::new_v4().to_string(),
            protocol,
            deepseek: *agent == Agent::DeepSeek,
            ..Default::default()
        };
        if official {
            provider.base_url = if provider.deepseek {
                Provider::DEEPSEEK_BASE
            } else {
                protocol.official_base()
            }
            .into();
        }
        Self::new(agent, provider)
    }

    fn needs_key(&self) -> bool {
        (self.official || self.agent == Agent::DeepSeek)
            && (!self.provider.has_key || self.provider.base_url != self.original.base_url)
            && self.key.trim().is_empty()
    }

    fn previous_host<'a>(
        saved: Option<&'a Provider>,
        base_url: &str,
        keep_key: bool,
    ) -> Result<Option<&'a Provider>, String> {
        let url =
            reqwest::Url::parse(base_url).map_err(|_| "请输入完整的 HTTP 或 HTTPS API 地址。")?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("API 地址应为 HTTP 或 HTTPS 基础地址，凭据请填写在 API Key 中。".into());
        }
        let previous_host = saved.filter(|old| {
            reqwest::Url::parse(&old.base_url)
                .is_ok_and(|previous| previous.origin() != url.origin())
        });
        if previous_host.is_some() && keep_key {
            return Err("地址已更换，请重新输入 API Key。".into());
        }
        Ok(previous_host)
    }

    fn model_field(&mut self, ui: &mut Ui, label: egui::Id, settings: &Settings) {
        let p = &self.provider;
        let current = p.model.trim();
        let trigger = controls::model_selector(ui, label, current);
        let needs_key = self.needs_key();
        let load = || {
            if needs_key {
                return Err("请先填写 API Key。".into());
            }
            let mut draft = p.clone();
            draft.base_url = draft.base_url.trim().trim_end_matches('/').to_owned();
            let key = if self.remove_key {
                Some(String::new())
            } else if self.key.trim().is_empty() {
                None
            } else {
                Some(self.key.trim().to_owned())
            };
            let saved = settings.provider(&p.id).filter(|old| old.has_key);
            Self::previous_host(saved, &draft.base_url, key.is_none())?;
            if self.agent == Agent::DeepSeek {
                models::load_harness(
                    ui.ctx(),
                    settings,
                    Some(draft),
                    key,
                    crate::agents::HarnessRoute::ApiKey,
                    None,
                )
            } else {
                models::load_provider(ui.ctx(), draft, key)
            }
        };
        if let Some(model) = self.models.pick(
            ui,
            &trigger,
            current,
            "不指定默认模型",
            &mut self.model_search,
            Some(load),
        ) {
            self.provider.model = model;
            ui.memory_mut(|m| m.close_popup());
            trigger.request_focus();
        }
    }

    fn normalize_name(p: &mut Provider, official: bool) {
        p.name = p.name.trim().to_owned();
        if p.name.is_empty() {
            p.name = if p.deepseek_official() {
                "DeepSeek API".into()
            } else if official {
                p.protocol.official_name().into()
            } else {
                reqwest::Url::parse(&p.base_url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .unwrap_or_default()
            };
        }
    }

    fn save(&mut self, settings: &mut Settings) -> Result<(), String> {
        if self.needs_key() {
            return Err("请填写 API Key。".into());
        }
        let p = &mut self.provider;
        p.base_url = p.base_url.trim().trim_end_matches('/').to_owned();
        p.model = p.model.trim().to_owned();
        let saved = settings.provider(&p.id).filter(|p| p.has_key);
        let previous_host = Self::previous_host(
            saved,
            &p.base_url,
            !self.remove_key && self.key.trim().is_empty(),
        )?;
        Self::normalize_name(p, self.official);
        if self.remove_key {
            if let Some(old) = saved {
                old.forget_key()?;
            }
            p.has_key = false;
        } else if !self.key.trim().is_empty() {
            p.write_key(self.key.trim())?;
            if let Some(old) = previous_host {
                if let Err(e) = old.forget_key() {
                    let _ = p.forget_key();
                    return Err(e);
                }
            }
            p.has_key = true;
        }
        if let Some(slot) = settings.providers.iter_mut().find(|old| old.id == p.id) {
            *slot = p.clone();
        } else {
            settings.providers.push(p.clone());
        }
        Ok(())
    }
}

impl State {
    pub(crate) fn balance(
        &mut self,
        ctx: &egui::Context,
        settings: &Settings,
        agent: &Agent,
        connection: &str,
        refresh: bool,
    ) -> Result<Report, String> {
        if !settings.enabled(agent) {
            return Err("此 Agent 已停用。".into());
        }
        if *agent == Agent::DeepSeek && !connection.starts_with("provider:") {
            let account = match connection {
                "deepseek:local" | "deepseek:api-key" => None,
                _ => Some(
                    connection
                        .strip_prefix("account:")
                        .and_then(|id| uuid::Uuid::parse_str(id).ok())
                        .filter(|id| {
                            settings.local.get("deepseek").is_some_and(|l| {
                                l.accounts.iter().any(|p| p.id == *id && !p.needs_login)
                            })
                        })
                        .ok_or("请从 accounts 中选择已登录的 DeepSeek 账号。")?,
                ),
            };
            if refresh {
                self.account_panel("deepseek").refresh_harness(account);
            }
            let login = self.harness_account(ctx, settings, account);
            let report = if connection == "deepseek:api-key" {
                login.key_balance
            } else {
                login.balance
            };
            return Ok(report.unwrap_or(match login.status {
                "loading" => Report::Loading,
                "unavailable" => Report::Failed,
                _ => Report::Unsupported,
            }));
        }
        let provider = connection
            .strip_prefix("provider:")
            .and_then(|id| settings.provider(id))
            .filter(|p| settings.accepts(agent, p))
            .ok_or("请从 accounts 中选择有余额的连接。")?;
        if refresh {
            self.balances.refresh(Some(&provider.id));
        }
        Ok(self.balances.read(ctx, provider))
    }

    pub(crate) fn harness_account(
        &mut self,
        ctx: &egui::Context,
        settings: &Settings,
        account: Option<uuid::Uuid>,
    ) -> HarnessAccount {
        let agent = Agent::DeepSeek;
        let id = agent.id();
        let default = crate::agents::LocalOptions::default();
        let local = settings.local.get(&id).unwrap_or(&default);
        let panel = self.accounts.entry(id.clone()).or_default();
        let cached = self.detected.entry(id).or_default();
        cached.resolve(settings, &agent, panel, false);
        panel.harness_account(ctx, local, cached.path.as_deref(), account)
    }

    pub(crate) fn account_panel(&mut self, agent: &str) -> &mut AccountPanel {
        self.accounts.entry(agent.to_owned()).or_default()
    }

    pub(crate) fn set_provider_remark(&mut self, provider: &mut Provider, text: String) {
        let official = provider.base_url == provider.protocol.official_base();
        provider.name = text;
        ProviderForm::normalize_name(provider, official);
        // A dismissed, unchanged form must not restore the old name on its next save.
        if self
            .form
            .as_ref()
            .is_some_and(|form| form.original.id == provider.id)
        {
            self.form = None;
        }
        self.changed = true;
    }

    pub(crate) fn editing_api(&self) -> bool {
        self.form.is_some()
    }

    pub(crate) fn account_display<'a>(
        &'a mut self,
        ctx: &egui::Context,
        settings: &Settings,
        agent: &Agent,
        profile: Option<&'a crate::agents::account::Profile>,
        show_quota: bool,
    ) -> (controls::AccountAvatar<'a>, Option<&'a QuotaReport>) {
        let id = agent.id();
        let default = crate::agents::LocalOptions::default();
        let local = settings.local.get(&id).unwrap_or(&default);
        let panel = self.accounts.entry(id.clone()).or_default();
        let cached = self.detected.entry(id).or_default();
        cached.resolve(settings, agent, panel, false);
        panel.account_display(
            ctx,
            agent,
            local,
            profile,
            cached.path.as_deref(),
            show_quota,
        )
    }

    pub(crate) fn has_pending_edits(&self, open: bool) -> bool {
        let editing_provider = self.form.as_ref().is_some_and(|form| {
            // The form survives closing settings. Only a changed draft should block a restart then.
            (open && self.page == Some(Page::Agents))
                || !form.key.is_empty()
                || form.remove_key
                || form.provider != form.original
        });
        editing_provider || self.accounts.values().any(AccountPanel::has_pending_edits)
    }

    pub(crate) fn open_agents(&mut self, agent: Option<Agent>, refresh: bool) {
        self.page = Some(Page::Agents);
        // The caller has already ruled out uncommitted settings and login work.
        self.form = None;
        self.refresh_requested |= refresh;
        if agent.is_some() {
            self.expanded_agent = agent;
            self.reveal_agent = true;
        }
    }

    pub(crate) fn set_agent_enabled(
        &mut self,
        ctx: &egui::Context,
        s: &mut Settings,
        agent: &Agent,
        enabled: bool,
    ) {
        let panel = self.accounts.entry(agent.id()).or_default();
        let local = s.local.entry(agent.id()).or_default();
        self.changed |= panel.set_enabled(local, enabled);
        if *agent == Agent::Codex {
            panel.sync_renewals(ctx, local, self.changed);
        }
    }

    pub fn sync_cli(&mut self, ctx: &egui::Context, s: &mut Settings, force: bool) {
        for agent in [Agent::Codex, Agent::Claude, Agent::DeepSeek] {
            let id = agent.id();
            let panel = self.accounts.entry(id.clone()).or_default();
            let local = s.local.entry(id).or_default();
            if agent == Agent::DeepSeek {
                self.changed |= panel.sync_harness(local);
            }
            if agent != Agent::Codex && !cfg!(windows) {
                continue;
            }
            let changed = panel.reconcile_cli(ctx, &agent, local, force);
            if agent == Agent::Codex {
                panel.sync_renewals(ctx, local, changed);
            }
            self.changed |= changed;
        }
    }

    pub(super) fn dismiss_row_actions(&mut self) {
        for panel in self.accounts.values_mut() {
            panel.dismiss_row_actions();
        }
    }

    pub fn agents(
        &mut self,
        ui: &mut Ui,
        s: &mut Settings,
        entering: bool,
        busy: &[(Agent, Option<uuid::Uuid>)],
    ) {
        ui.spacing_mut().item_spacing.y = 0.0;
        if self.form.is_some() {
            self.api_account(ui, s);
            return;
        }
        let refresh =
            controls::agent_list_heading(ui) | std::mem::take(&mut self.refresh_requested);
        if entering || refresh {
            s.refresh_codex_warnings();
        }
        self.sync_cli(ui.ctx(), s, entering || refresh);
        if refresh {
            self.balances.refresh(None);
            for panel in self.accounts.values_mut() {
                panel.refresh_all();
            }
        }
        let default = s.default_agent();
        let agents: Vec<_> = [
            Agent::Claude,
            Agent::Codex,
            Agent::DeepSeek,
            Agent::Antigravity,
        ]
        .into_iter()
        .chain(s.plugins.iter().map(|p| Agent::Plugin(p.id.clone())))
        .chain([Agent::Api])
        .map(|agent| {
            let header_id = ui.make_persistent_id(("local_agent_header", agent.id()));
            (agent, header_id)
        })
        .collect();
        // Resolve the click before layout so every card sees the same expanded agent.
        if let Some((agent, _)) = agents
            .iter()
            .find(|(_, id)| controls::agent_disclosure_clicked(ui.ctx(), *id))
        {
            ui.memory_mut(|m| m.close_popup());
            self.changed |= self.expanded_agent.is_some();
            self.expanded_agent =
                (self.expanded_agent.as_ref() != Some(agent)).then(|| agent.clone());
        }
        for (i, (agent, header_id)) in agents.into_iter().enumerate() {
            if i > 0 {
                ui.add_space(AGENT_CARD_GAP);
            }
            let collapsed = self.expanded_agent.as_ref() != Some(&agent);
            if !collapsed && std::mem::take(&mut self.reveal_agent) {
                ui.scroll_to_cursor(Some(Align::Min));
            }
            controls::group(ui, collapsed, |ui| {
                self.agent_row(ui, s, agent, header_id, &default, refresh, busy)
            });
        }
    }

    pub fn plugins(&mut self, ui: &mut Ui, s: &mut Settings) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let import = controls::section(ui, "插件管理", Some((Symbol::Plus, "从文件安装…")));
        let mut install = false;
        if s.plugin("opencode").is_none() {
            controls::group(ui, false, |ui| {
                install = controls::item(
                    ui,
                    Symbol::OpenCode,
                    "OpenCode",
                    "通过 ACP 插件连接本机的 OpenCode",
                    Some(("安装插件", Tone::Normal)),
                );
            });
            ui.add_space(AGENT_CARD_GAP);
        }
        controls::group(ui, false, |ui| {
            let installed = s.plugins.len() + s.node_plugins.installed().count();
            let detail = if installed == 0 {
                "浏览画布节点示例，或从文件安装插件。".to_owned()
            } else {
                format!("已安装 {installed} 个插件")
            };
            let label = if self.browsing_plugins {
                "收起列表"
            } else {
                "浏览插件"
            };
            if controls::item(
                ui,
                Symbol::Plug,
                "Agent 与画布节点",
                &detail,
                Some((label, Tone::Normal)),
            ) {
                self.browsing_plugins = !self.browsing_plugins;
            }
        });
        let mut example = false;
        let mut remove = None;
        let mut remove_canvas = None;
        if self.browsing_plugins {
            if !s
                .node_plugins
                .installed()
                .any(|(id, _, _)| id == "example.tasks")
            {
                ui.add_space(AGENT_CARD_GAP);
                controls::group(ui, false, |ui| {
                    example = controls::item(
                        ui,
                        Symbol::Check,
                        "任务清单",
                        "画布节点示例 · 支持 TODO.md 和 .todo 文件",
                        Some(("安装示例", Tone::Normal)),
                    );
                });
            }
            let mut plugin_row = |name: &str, detail: &str| {
                ui.add_space(AGENT_CARD_GAP);
                let mut uninstall = false;
                controls::group(ui, false, |ui| {
                    uninstall = controls::item(
                        ui,
                        Symbol::Package,
                        name,
                        detail.trim(),
                        Some(("卸载", Tone::Quiet)),
                    );
                });
                uninstall
            };
            for p in &s.plugins {
                let detail = format!("Agent · ACP · {} {}", p.command, p.args.join(" "));
                if plugin_row(&p.name, &detail) {
                    remove = Some(p.id.clone());
                }
            }
            for (id, name, count) in s.node_plugins.installed() {
                let detail = format!("画布 · {count} 种节点 · {id}");
                if plugin_row(name, &detail) {
                    remove_canvas = Some(id.to_owned());
                }
            }
        }
        if let Some(id) = remove_canvas {
            self.remove_canvas_plugin(s, &id);
        } else if let Some(id) = remove {
            let target = Agent::Plugin(id.clone());
            s.plugins.retain(|p| p.id != id);
            s.local.remove(&target.id());
            self.detected.remove(&target.id());
            if s.default_agent.as_ref() == Some(&target) {
                s.default_agent = None;
            }
            if self.expanded_agent.as_ref() == Some(&target) {
                self.expanded_agent = None;
            }
            self.plugin_message = Some(Ok("插件已卸载。".into()));
            self.changed = true;
        } else if example {
            self.install(s, include_bytes!("../plugins/canvas-tasks.json"), None);
        } else if install {
            self.install(s, include_bytes!("../plugins/opencode.json"), None);
        } else if import {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Agent 或画布插件清单", &["json"])
                .pick_file()
            {
                match std::fs::read(&path) {
                    Ok(bytes) => self.install(s, &bytes, path.parent()),
                    Err(e) => self.plugin_message = Some(Err(format!("读取插件清单失败：{e}"))),
                }
            }
        }
        if let Some(message) = &self.plugin_message {
            let c = Palette::from_visuals(ui.visuals());
            let (ink, text) = match message {
                Ok(s) => (c.secondary, s),
                Err(s) => (c.destructive, s),
            };
            ui.add_space(8.0);
            ui.colored_label(ink, text);
        }
    }

    pub(crate) fn remove_canvas_plugin(&mut self, s: &mut Settings, id: &str) {
        s.node_plugins.remove(id);
        self.plugin_message = Some(Ok("画布插件已卸载，已有节点数据已保留。".into()));
        self.changed = true;
    }

    pub(crate) fn install_canvas_plugin(
        &mut self,
        s: &mut Settings,
        raw: &str,
    ) -> Result<(), String> {
        let manifest: serde_json::Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("无法读取插件清单：{e}"))?;
        if manifest["kind"] != "canvas" {
            return Err("此操作只允许安装画布节点插件。".into());
        }
        self.plugin_message = Some(Ok(s.node_plugins.install(raw)?));
        self.browsing_plugins = true;
        self.changed = true;
        Ok(())
    }

    fn install(&mut self, s: &mut Settings, bytes: &[u8], folder: Option<&std::path::Path>) {
        self.plugin_message = Some(s.install(bytes, folder).map(|(message, agent)| {
            self.browsing_plugins = true;
            if let Some(agent) = agent {
                self.expanded_agent = Some(agent);
            }
            self.changed = true;
            message
        }));
    }

    fn agent_row(
        &mut self,
        ui: &mut Ui,
        settings: &mut Settings,
        agent: Agent,
        header_id: egui::Id,
        default: &Agent,
        refresh: bool,
        busy: &[(Agent, Option<uuid::Uuid>)],
    ) {
        let id = agent.id();
        let cached = self.detected.entry(id.clone()).or_default();
        let panel = self.accounts.entry(id.clone()).or_default();
        cached.resolve(settings, &agent, panel, refresh);
        if let Some(path) = cached
            .path
            .as_ref()
            .filter(|_| cached.version.is_none() && cached.version_job.is_none())
        {
            match Job::spawn(cli_version(path.clone(), agent.clone()), ui.ctx().clone()) {
                Ok(job) => cached.version_job = Some(job),
                Err(e) => cached.version = Some(Err(e)),
            }
        }
        if let Some(result) = Job::take_result(&mut cached.version_job) {
            cached.version = Some(result);
        }
        let symbol = Symbol::agent(&agent);
        let name = settings.name(&agent).to_owned();
        let expanded = self.expanded_agent.as_ref() == Some(&agent);
        let direct = agent == Agent::Api;
        let protocol = settings.api_protocol(&agent);
        let is_default = !direct && &agent == default;
        let other_default =
            (expanded && !direct && !is_default).then(|| settings.name(default).to_owned());
        let mut choices = if expanded && agent != Agent::Antigravity {
            settings.connection_choices(&agent)
        } else {
            Vec::new()
        };
        let current = settings
            .local
            .get(&id)
            .and_then(|l| l.default_connection.clone());
        let mut picked = None;
        let mut standalone = crate::agents::LocalOptions::default();
        let local = if direct {
            &mut standalone
        } else {
            settings.local.entry(id.clone()).or_default()
        };
        let mut enabled = !local.disabled;
        let path = cached.path.as_deref();
        self.changed |= panel.poll(ui.ctx(), &agent, local, path);
        if !expanded {
            panel.dismiss_row_actions();
        }
        ui.push_id(&id, |ui| {
            let cli = local
                .cli_provider
                .as_deref()
                .filter(|_| agent == Agent::Codex)
                .and_then(|id| settings.providers.iter().find(|p| p.id == id));
            let balance = if enabled && !expanded {
                if agent == Agent::DeepSeek && path.is_some() {
                    let login =
                        panel.harness_account(ui.ctx(), local, path, local.cli_active_account);
                    login.balance.or(login.key_balance)
                } else {
                    cli.map(|provider| self.balances.read(ui.ctx(), provider))
                }
            } else {
                None
            };
            let status;
            let quota = match (&agent, path, enabled, expanded) {
                (_, _, false, _) => {
                    status = QuotaReport::Status("已停用".into());
                    Some(&status)
                }
                (Agent::Plugin(_), Some(_), _, _) => {
                    status = QuotaReport::Status("插件未提供额度".into());
                    Some(&status)
                }
                (Agent::DeepSeek, _, _, _) => None,
                (Agent::Codex, _, true, false)
                    if local.cli_active_account.is_none() || local.cli_provider.is_some() =>
                {
                    None
                }
                (_, Some(path), true, false) => panel.default_quota(ui.ctx(), &agent, local, path),
                _ => None,
            };
            let refresh_quota = controls::agent_header(
                ui,
                controls::AgentHeader {
                    id: header_id,
                    name: &name,
                    symbol,
                    installed: path.is_some(),
                    version: cached.version.as_ref().and_then(|v| v.as_deref().ok()),
                    is_default,
                    quota,
                    balance: balance.as_ref(),
                },
                expanded,
                (!direct).then_some(&mut enabled),
            );
            if refresh_quota {
                if agent == Agent::DeepSeek {
                    panel.refresh_harness(local.cli_active_account);
                } else if let Some(p) = cli {
                    self.balances.refresh(Some(&p.id));
                } else {
                    panel.refresh_quota(local.cli_active_account);
                }
                ui.ctx().request_repaint();
            }
            if expanded {
                controls::divider(ui);
                if let Some(current) = other_default.as_deref().filter(|_| enabled) {
                    if controls::default_agent_row(ui, current) {
                        panel.dismiss_row_actions();
                        settings.default_agent = Some(agent.clone());
                        self.changed = true;
                        ui.ctx().request_repaint();
                    }
                    controls::divider(ui);
                }
                let supports_api = direct || protocol.is_some();
                let login = matches!(agent, Agent::Codex | Agent::Claude | Agent::DeepSeek);
                if agent == Agent::DeepSeek
                    && !panel.harness_account(ui.ctx(), local, path, None).has_key
                {
                    choices.retain(|(key, _)| key != "deepseek:api-key");
                }
                if current.is_some() || choices.iter().any(|(id, _)| !id.ends_with(":local")) {
                    let automatic = if direct { "自动选择" } else { "跟随 CLI" };
                    let selected = current.as_deref().map_or(automatic, |key| {
                        choices
                            .iter()
                            .find(|(id, _)| key == id)
                            .map_or("账号不可用", |(_, name)| name)
                    });
                    controls::form_row(ui, "新会话账号", |ui, label| {
                        let trigger = controls::model_selector(ui, label, selected);
                        popup_frame(
                            ui,
                            &trigger,
                            (trigger.rect.width() - 16.0).max(120.0),
                            |ui| {
                                egui::ScrollArea::vertical().show(ui, |ui| {
                                    let options = std::iter::once((None, automatic)).chain(
                                        choices
                                            .iter()
                                            .map(|(id, name)| (Some(id.as_str()), name.as_str())),
                                    );
                                    for (option, name) in options {
                                        let icon = if current.as_deref() == option {
                                            Symbol::Check
                                        } else {
                                            Symbol::Account
                                        };
                                        if action_row(ui, icon, name).clicked() {
                                            picked = Some(option.map(str::to_owned));
                                            ui.memory_mut(|m| m.close_popup());
                                        }
                                    }
                                });
                            },
                        );
                    });
                    controls::divider(ui);
                }
                ui.add_space(6.0);
                let add = supports_api && panel.can_add();
                if let Some(mut trigger) =
                    controls::section_button(ui, "账号", add.then_some((Symbol::Plus, "添加账号")))
                {
                    let width = 166.0;
                    trigger.rect.set_left(
                        trigger.rect.right()
                            - width
                            - egui::Frame::popup(ui.style()).total_margin().sum().x,
                    );
                    popup_frame(ui, &trigger, width, |ui| {
                        if login
                            && ui
                                .add_enabled_ui(path.is_some(), |ui| {
                                    action_row(ui, Symbol::Account, "官方账号登录")
                                        .on_disabled_hover_text("请先安装对应的 CLI")
                                        .clicked()
                                })
                                .inner
                        {
                            panel.begin_login();
                            ui.memory_mut(|m| m.close_popup());
                        }
                        for (label, icon, official) in [
                            ("官方 API", Symbol::Lock, true),
                            ("自定义 API", Symbol::Server, false),
                        ] {
                            if action_row(ui, icon, label).clicked() {
                                panel.dismiss_row_actions();
                                let protocol = protocol.unwrap_or(if official {
                                    Protocol::Responses
                                } else {
                                    Protocol::ChatCompletions
                                });
                                self.form = Some(ProviderForm::create(&agent, protocol, official));
                                ui.memory_mut(|m| m.close_popup());
                            }
                        }
                    });
                }
                let show_local = !direct && (!matches!(agent, Agent::Plugin(_)) || !supports_api);
                if show_local {
                    self.changed |= panel.show(ui, &agent, local, path, enabled, busy);
                }
                let mut has_rows =
                    show_local && (agent != Agent::Codex || !local.accounts.is_empty());
                for provider in settings
                    .providers
                    .iter()
                    .filter(|p| p.compatible(&agent, protocol))
                {
                    if has_rows {
                        controls::inset_divider(ui, controls::AGENT_TEXT_INSET);
                    }
                    let active = (agent == Agent::Codex)
                        .then(|| local.cli_provider.as_ref() == Some(&provider.id));
                    let balance = enabled.then(|| self.balances.read(ui.ctx(), provider));
                    match controls::provider_item(ui, provider, active, balance.as_ref()) {
                        Some(AccountAction::RefreshQuota) => {
                            self.balances.refresh(Some(&provider.id));
                            ui.ctx().request_repaint();
                        }
                        Some(AccountAction::Switch) => {
                            self.changed |= panel.switch_provider(local, provider, busy);
                            ui.ctx().request_repaint();
                        }
                        Some(action @ (AccountAction::Edit | AccountAction::AskRemove)) => {
                            panel.dismiss_row_actions();
                            let mut form = ProviderForm::new(&agent, provider.clone());
                            form.deleting = matches!(action, AccountAction::AskRemove);
                            self.form = Some(form);
                        }
                        _ => {}
                    }
                    has_rows = true;
                }
                if !has_rows && panel.can_add() {
                    ui.weak("暂无账号");
                    ui.add_space(8.0);
                }
            }
        });
        self.changed |= panel.set_enabled(local, enabled);
        if agent == Agent::Codex {
            panel.sync_renewals(ui.ctx(), local, self.changed);
        }
        if let Some(key) = picked {
            if key != current {
                match settings.set_default_connection(&agent, key.as_deref()) {
                    Ok(()) => self.changed = true,
                    Err(error) => panel.show_notice(error),
                }
                ui.ctx().request_repaint();
            }
        }
    }

    fn api_account(&mut self, ui: &mut Ui, s: &mut Settings) {
        let Some(form) = &mut self.form else { return };
        let existing = s.provider(&form.provider.id).is_some();
        let current =
            s.local.get("codex").and_then(|l| l.cli_provider.as_ref()) == Some(&form.provider.id);
        let key_field = ui.id().with(("provider_secret", &form.provider.id));
        let kind = if form.official {
            "官方 API"
        } else {
            "自定义 API"
        };
        let title = if existing {
            format!("{} · 编辑 API 账号", s.name(&form.agent))
        } else {
            format!("{} · {kind}", s.name(&form.agent))
        };
        controls::section(ui, &title, None);
        let c = Palette::from_visuals(ui.visuals());
        let mut connection_changed = false;
        ui.push_id(form.provider.id.clone(), |ui| {
            controls::group(ui, false, |ui| {
                controls::form_row(ui, "账号备注", |ui, id| {
                    controls::input(
                        ui,
                        id,
                        ui.available_width(),
                        TextEdit::singleline(&mut form.provider.name),
                        if form.official && form.agent == Agent::DeepSeek {
                            "DeepSeek API"
                        } else if form.official {
                            form.provider.protocol.official_name()
                        } else {
                            "可选，留空使用服务器名称"
                        },
                    );
                });
                controls::divider(ui);
                if form.agent == Agent::Api {
                    controls::form_row(ui, "API 协议", |ui, label| {
                        ui.spacing_mut().interact_size.y = 29.0;
                        let widgets = &mut ui.visuals_mut().widgets;
                        for (state, fill) in [
                            (&mut widgets.inactive, c.glass_recessed),
                            (&mut widgets.hovered, c.glass_well_hover),
                            (&mut widgets.active, c.glass_well_hover),
                            (&mut widgets.open, c.glass_well_hover),
                        ] {
                            state.weak_bg_fill = fill;
                            state.bg_stroke = Stroke::new(1.0_f32, c.glass_border);
                            state.corner_radius = 8.into();
                            state.expansion = 0.0;
                        }
                        ComboBox::from_id_salt("protocol")
                            .width(ui.available_width())
                            .truncate()
                            .icon(|ui, r, v, _, _| {
                                controls::combo_arrows(ui, r.center(), v.fg_stroke.color)
                            })
                            .selected_text(
                                RichText::new(form.provider.protocol.name())
                                    .size(13.0)
                                    .color(c.text),
                            )
                            .show_ui(ui, |ui| {
                                ui.visuals_mut().selection.bg_fill = c.selection;
                                ui.visuals_mut().selection.stroke = Stroke::new(1.0_f32, c.text);
                                for protocol in [
                                    Protocol::ChatCompletions,
                                    Protocol::Responses,
                                    Protocol::Anthropic,
                                ] {
                                    connection_changed |= ui
                                        .selectable_value(
                                            &mut form.provider.protocol,
                                            protocol,
                                            protocol.name(),
                                        )
                                        .changed();
                                }
                            })
                            .response
                            .labelled_by(label);
                    });
                    controls::divider(ui);
                }
                controls::form_row(ui, "基础地址", |ui, id| {
                    if form.official {
                        if form.agent == Agent::DeepSeek {
                            ui.label(
                                RichText::new(&form.provider.base_url)
                                    .size(13.0)
                                    .color(c.secondary),
                            )
                            .labelled_by(id);
                            return;
                        }
                        let base = form.provider.protocol.official_base();
                        if form.provider.base_url != base {
                            form.provider.base_url = base.into();
                            form.key.clear();
                            form.provider.model.clear();
                            ui.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(key_field));
                        }
                        ui.label(RichText::new(base).size(13.0).color(c.secondary))
                            .labelled_by(id);
                        return;
                    }
                    let hint = if form.agent == Agent::DeepSeek {
                        "兼容 Anthropic Messages 的基础地址"
                    } else if form.provider.protocol == Protocol::Anthropic {
                        "https://api.anthropic.com"
                    } else {
                        "https://api.example.com/v1"
                    };
                    connection_changed |= controls::input(
                        ui,
                        id,
                        ui.available_width(),
                        TextEdit::singleline(&mut form.provider.base_url),
                        hint,
                    )
                    .changed();
                });
                controls::divider(ui);
                controls::form_row(ui, "API Key", |ui, id| {
                    let width = ui.available_width();
                    ui.add_enabled_ui(!form.remove_key, |ui| {
                        connection_changed |= controls::input(
                            ui,
                            id,
                            width,
                            TextEdit::singleline(&mut form.key)
                                .id(key_field)
                                .password(true),
                            if form.provider.has_key
                                && (!form.official
                                    || form.original.base_url == form.provider.base_url)
                            {
                                "已保存，留空保留密钥"
                            } else if form.agent == Agent::DeepSeek {
                                "填写 API Key"
                            } else if form.official {
                                "填写官方 API Key"
                            } else {
                                "可选，保存在系统凭据库中"
                            },
                        )
                        .changed();
                    });
                });
                if form.provider.has_key && !form.official && form.agent != Agent::DeepSeek {
                    controls::divider(ui);
                    ui.add_space(8.0);
                    connection_changed |= ui
                        .checkbox(&mut form.remove_key, "移除已保存的密钥")
                        .changed();
                    ui.add_space(8.0);
                }
                if connection_changed {
                    form.models = ModelSource::default();
                    self.provider_error.clear();
                }
                controls::divider(ui);
                controls::form_row(ui, "默认模型", |ui, id| form.model_field(ui, id, s));
            })
        });
        if !self.provider_error.is_empty() {
            ui.add_space(9.0);
            ui.colored_label(c.destructive, &self.provider_error);
        }
        let mut close = false;
        ui.add_space(13.0);
        if current {
            ui.horizontal_wrapped(|ui| {
                if controls::button(ui, "恢复原 CLI", None, Tone::Normal).clicked() {
                    let Some(local) = s.local.get_mut("codex") else {
                        return;
                    };
                    match account::set_cli_provider(local, None) {
                        Ok(()) => {
                            self.changed = true;
                            self.provider_error.clear();
                        }
                        Err(e) => self.provider_error = e,
                    }
                }
                ui.weak("更改连接或删除账号前，请先恢复原 CLI。");
            });
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if existing
                && !current
                && !form.deleting
                && controls::button(ui, "删除…", None, Tone::Destructive).clicked()
            {
                form.deleting = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if controls::button(ui, "保存", None, Tone::Primary).clicked() {
                    if current
                        && (form.provider.base_url != form.original.base_url
                            || form.provider.model != form.original.model
                            || form.provider.protocol != form.original.protocol
                            || form.remove_key
                            || (!form.provider.has_key && !form.key.is_empty()))
                    {
                        self.provider_error = "更改连接前，请先恢复原 CLI。".into();
                        return;
                    }
                    match form.save(s) {
                        Ok(()) => {
                            self.balances.forget(&form.provider.id);
                            self.changed = true;
                            close = true;
                        }
                        Err(e) => self.provider_error = e,
                    }
                }
                if controls::button(ui, "取消", None, Tone::Normal).clicked() {
                    close = true;
                }
            });
        });
        if form.deleting && !current {
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("从所有兼容的 Agent 中删除此 API 账号及其密钥？");
                if controls::button(ui, "删除账号", None, Tone::Destructive).clicked() {
                    let removed = match s.provider(&form.provider.id).filter(|p| p.has_key) {
                        Some(saved) => saved.forget_key(),
                        None => Ok(()),
                    };
                    match removed {
                        Ok(()) => {
                            s.providers.retain(|p| p.id != form.provider.id);
                            self.balances.forget(&form.provider.id);
                            self.changed = true;
                            close = true;
                        }
                        Err(e) => self.provider_error = e,
                    }
                }
                if controls::button(ui, "保留", None, Tone::Normal).clicked() {
                    form.deleting = false;
                }
            });
        }
        if close {
            ui.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(key_field));
            self.form = None;
            self.provider_error.clear();
        }
    }
}
