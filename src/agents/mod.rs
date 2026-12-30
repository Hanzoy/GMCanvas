pub(crate) mod account;
mod acp;
mod activity;
mod api;
pub(crate) mod avatar;
pub(crate) mod balance;
mod connections;
mod handoff;
mod local;
pub(crate) mod models;
pub(crate) mod quota;

use base64::{engine::general_purpose::STANDARD, Engine};
use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
};
use tokio::sync::oneshot;
use uuid::Uuid;

pub use activity::{Activity, ActivityKind, ActivityStatus, Step};
pub(crate) use connections::Connection;
pub use local::find_executable;
pub(crate) use local::{cli_version, redact, serve_canvas_mcp};

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    #[default]
    ChatCompletions,
    Responses,
    Anthropic,
}

impl Protocol {
    pub(crate) fn official_name(self) -> &'static str {
        match self {
            Self::ChatCompletions | Self::Responses => "OpenAI API",
            Self::Anthropic => "Anthropic API",
        }
    }

    pub(crate) fn official_base(self) -> &'static str {
        match self {
            Self::ChatCompletions | Self::Responses => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ChatCompletions => "OpenAI Chat Completions",
            Self::Responses => "OpenAI Responses",
            Self::Anthropic => "Anthropic Messages",
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub protocol: Protocol,
    pub base_url: String,
    pub model: String,
    pub has_key: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deepseek: bool,
}

impl Provider {
    pub(crate) const DEEPSEEK_BASE: &str = "https://api.deepseek.com/anthropic";

    // Reuse existing official accounts by origin. Never infer a relay's owner
    // from a model ID or from the user's editable account name.
    pub(crate) fn deepseek_official(&self) -> bool {
        matches!(
            self.base_url.trim_end_matches('/'),
            "https://api.deepseek.com"
                | "https://api.deepseek.com/v1"
                | "https://api.deepseek.com/anthropic"
                | "https://api.deepseek.com/anthropic/v1"
        )
    }

    pub(crate) fn compatible(&self, agent: &Agent, protocol: Option<Protocol>) -> bool {
        if *agent == Agent::DeepSeek {
            self.deepseek || self.deepseek_official()
        } else {
            !self.deepseek && (*agent == Agent::Api || protocol == Some(self.protocol))
        }
    }

    fn responses_base(&self) -> &str {
        self.base_url
            .trim_end_matches('/')
            .trim_end_matches("/responses")
    }

    fn credential(&self) -> Result<keyring::Entry, String> {
        let url = reqwest::Url::parse(&self.base_url).map_err(|e| format!("API 地址无效：{e}"))?;
        let account = format!("{}@{}", self.id, url.origin().ascii_serialization());
        keyring::Entry::new("GMCanvas", &account).map_err(|e| format!("无法打开系统凭据库：{e}"))
    }

    pub fn write_key(&self, key: &str) -> Result<(), String> {
        self.credential()?
            .set_password(key)
            .map_err(|e| format!("无法保存 API Key：{e}"))
    }

    pub fn forget_key(&self) -> Result<(), String> {
        match self.credential()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("无法移除 API Key：{e}")),
        }
    }

    fn key(&self) -> Result<String, String> {
        if self.has_key {
            self.credential()?
                .get_password()
                .map_err(|e| format!("无法读取 API Key，请在「设置 → Agent」中重新保存：{e}"))
        } else {
            Ok(String::new())
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub windows_path: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub connection: Option<PluginConnection>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct PluginConnection {
    pub protocol: Protocol,
    pub base_url_env: String,
    pub api_key_env: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct LocalOptions {
    pub executable: String,
    pub disabled: bool,
    pub accounts: Vec<account::Profile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_connection: Option<String>,
    pub cli_active_account: Option<uuid::Uuid>,
    // The login in auth.json remains available while a custom provider is selected.
    #[serde(skip)]
    pub cli_provider: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub providers: Vec<Provider>,
    pub plugins: Vec<Plugin>,
    pub node_plugins: crate::node_plugins::Registry,
    pub local: BTreeMap<String, LocalOptions>,
    #[serde(default)]
    pub default_agent: Option<Agent>,
    // The native CLI and isolated accounts can use different config files.
    pub codex_warnings: BTreeMap<Option<Uuid>, BTreeSet<String>>,
}

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub enum Agent {
    #[default]
    Codex,
    DeepSeek,
    Claude,
    Antigravity,
    Api,
    Plugin(String),
}

impl Agent {
    pub fn id(&self) -> String {
        match self {
            Self::Codex => "codex".into(),
            Self::DeepSeek => "deepseek".into(),
            Self::Claude => "claude".into(),
            Self::Antigravity => "agy".into(),
            Self::Api => "api".into(),
            Self::Plugin(id) => format!("plugin/{id}"),
        }
    }
}

impl Settings {
    pub fn targets(&self) -> impl Iterator<Item = Agent> + '_ {
        [
            Agent::Codex,
            Agent::DeepSeek,
            Agent::Claude,
            Agent::Antigravity,
            Agent::Api,
        ]
        .into_iter()
        .chain(self.plugins.iter().map(|p| Agent::Plugin(p.id.clone())))
    }

    pub fn enabled(&self, agent: &Agent) -> bool {
        *agent == Agent::Api || self.local.get(&agent.id()).is_none_or(|o| !o.disabled)
    }

    pub fn default_agent(&self) -> Agent {
        if let Some(preferred) = &self.default_agent {
            if *preferred != Agent::Api
                && self.enabled(preferred)
                && self.targets().any(|agent| agent == *preferred)
            {
                return preferred.clone();
            }
        }
        self.targets()
            .find(|a| *a != Agent::Api && self.enabled(a))
            .unwrap_or(Agent::Api)
    }

    pub fn executable(&self, agent: &Agent) -> Option<PathBuf> {
        let plugin = match agent {
            Agent::Plugin(id) => Some(self.plugin(id)?),
            _ => None,
        };
        find_executable(self.command(agent)?, plugin)
    }

    pub fn plugin(&self, id: &str) -> Option<&Plugin> {
        self.plugins.iter().find(|p| p.id == id)
    }

    pub fn name<'a>(&'a self, agent: &'a Agent) -> &'a str {
        match agent {
            Agent::Codex => "Codex",
            Agent::DeepSeek => "DeepSeek Harness",
            Agent::Claude => "Claude Code",
            Agent::Antigravity => "Antigravity",
            Agent::Api => "模型 API",
            Agent::Plugin(id) => self.plugin(id).map_or("插件已卸载", |p| &p.name),
        }
    }

    pub fn command<'a>(&'a self, agent: &Agent) -> Option<&'a str> {
        if let Some(path) = self
            .local
            .get(&agent.id())
            .map(|o| o.executable.trim())
            .filter(|s| !s.is_empty())
        {
            return Some(path);
        }
        match agent {
            Agent::Codex => Some("codex"),
            Agent::DeepSeek => Some("dsh"),
            Agent::Claude => Some("claude"),
            Agent::Antigravity => Some("agy"),
            Agent::Plugin(id) => self.plugin(id).map(|p| p.command.as_str()),
            Agent::Api => None,
        }
    }

    pub fn api_protocol(&self, agent: &Agent) -> Option<Protocol> {
        match agent {
            Agent::Codex => Some(Protocol::Responses),
            Agent::Claude | Agent::DeepSeek => Some(Protocol::Anthropic),
            Agent::Antigravity | Agent::Api => None,
            Agent::Plugin(id) => self
                .plugin(id)
                .and_then(|p| p.connection.as_ref())
                .map(|c| c.protocol),
        }
    }

    pub fn accepts(&self, agent: &Agent, provider: &Provider) -> bool {
        provider.compatible(agent, self.api_protocol(agent))
    }

    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|p| p.id == id)
    }

    pub fn install(
        &mut self,
        bytes: &[u8],
        folder: Option<&Path>,
    ) -> Result<(String, Option<Agent>), String> {
        let raw = std::str::from_utf8(bytes)
            .map_err(|_| "请使用 UTF-8 编码的插件清单。")?
            .trim_start_matches('\u{feff}');
        let manifest: Value =
            serde_json::from_str(raw).map_err(|e| format!("无法读取插件清单：{e}"))?;
        if manifest["kind"] == "canvas" {
            return self
                .node_plugins
                .install(raw)
                .map(|message| (message, None));
        }
        let mut p: Plugin =
            serde_json::from_value(manifest).map_err(|e| format!("无法读取 ACP 插件清单：{e}"))?;
        if p.id.trim().is_empty() || p.name.trim().is_empty() || p.command.trim().is_empty() {
            return Err("插件清单需要 id、name 和 command。".into());
        }
        if self.plugin(&p.id).is_some() {
            return Err(format!("{} 已安装。", p.name));
        }
        let cmd = Path::new(&p.command);
        if cmd.is_relative() && cmd.components().count() > 1 {
            let folder = folder.ok_or("相对命令路径需要插件清单所在的目录。")?;
            p.command = folder.join(cmd).to_string_lossy().into_owned();
        }
        if let Some(folder) = folder {
            for arg in &mut p.args {
                if matches!(
                    Path::new(arg).components().next(),
                    Some(std::path::Component::CurDir | std::path::Component::ParentDir)
                ) {
                    *arg = folder.join(&*arg).to_string_lossy().into_owned();
                }
            }
        }
        let message = format!("{} 已加入画布的 Agent 列表。", p.name);
        let agent = Agent::Plugin(p.id.clone());
        self.plugins.push(p);
        Ok((message, Some(agent)))
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(from = "SavedMessage")]
pub struct Message {
    pub text: String,
    // A native tool answer needs its question when replayed outside the original thread.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PathBuf>,
    // Elapsed time in the running turn, on the same clock as Step::start_ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steered_at_ms: Option<u64>,
}

// Existing drafts, queued messages and questions were saved as plain strings.
#[derive(Deserialize)]
#[serde(untagged)]
enum SavedMessage {
    Text(String),
    Parts {
        text: String,
        #[serde(default)]
        in_reply_to: Option<String>,
        #[serde(default)]
        images: Vec<PathBuf>,
        #[serde(default)]
        files: Vec<PathBuf>,
        #[serde(default)]
        steered_at_ms: Option<u64>,
    },
}

impl From<SavedMessage> for Message {
    fn from(saved: SavedMessage) -> Self {
        match saved {
            SavedMessage::Text(text) => Self {
                text,
                ..Self::default()
            },
            SavedMessage::Parts {
                text,
                in_reply_to,
                images,
                files,
                steered_at_ms,
            } => Self {
                text,
                in_reply_to,
                images,
                files,
                steered_at_ms,
            },
        }
    }
}

impl Message {
    pub fn is_empty(&self) -> bool {
        !self.has_attachments() && self.text.trim().is_empty()
    }

    pub fn has_attachments(&self) -> bool {
        !self.images.is_empty() || !self.files.is_empty()
    }

    pub fn trimmed(&self) -> Self {
        Self {
            text: self.with_question().trim().to_owned(),
            in_reply_to: None,
            images: self.images.clone(),
            files: self.files.clone(),
            steered_at_ms: None,
        }
    }

    fn with_question(&self) -> std::borrow::Cow<'_, str> {
        match &self.in_reply_to {
            Some(prompt) => format!("Agent 提问：{prompt}\n用户回答：{}", self.text).into(),
            None => self.text.as_str().into(),
        }
    }

    // Local agents read documents and video using their own tools and permissions.
    // Quote paths as data, including spaces, newlines and the original file name.
    fn text_with_files(&self) -> String {
        let mut text = self.text.clone();
        if !self.files.is_empty() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str("用户附加的本地文件（可用当前工具读取）\n");
            text.push_str(&json!(self.files).to_string());
        }
        text
    }

    fn blocks(
        &self,
        text_type: &str,
        image: impl Fn(String) -> Value,
    ) -> Result<Vec<Value>, String> {
        let mut blocks = Vec::new();
        if !self.text.is_empty() {
            blocks.push(json!({"type": text_type, "text": self.text}));
        }
        for path in &self.images {
            let bytes = std::fs::read(path).map_err(|e| format!("无法读取附图：{e}"))?;
            blocks.push(image(STANDARD.encode(bytes)));
        }
        Ok(blocks)
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum HarnessRoute {
    Account,
    ApiKey,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Conversation {
    pub agent: Agent,
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessRoute>,
    pub account_id: Option<uuid::Uuid>,
    pub model: String,
    pub effort: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fast: Option<bool>,
    #[serde(skip)]
    pub audio_input: bool,
    pub draft: Message,
    // Background saves share completed turns. Only a live turn needs copy-on-write.
    pub turns: Vec<Arc<Turn>>,
    pub codex: Option<CodexThread>,
    // Completed canvas turns before the latest compaction, independent of account.
    // None means an older node may still need its native history checked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summarized_turns: Option<usize>,
    write_scope: Option<CodexScope>,
    full_access_scope: Option<CodexScope>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum CodexPermission {
    ReadOnly,
    #[default]
    WorkspaceWrite,
    FullAccess,
}

impl CodexPermission {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "只读",
            Self::WorkspaceWrite => "项目可写",
            Self::FullAccess => "完全访问",
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct CodexScope {
    home: Option<PathBuf>,
    account: Option<Uuid>,
    provider: Option<(String, String, bool)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    harness: Option<HarnessRoute>,
}

impl CodexScope {
    fn new(account: Option<Uuid>, home: Option<PathBuf>, provider: Option<&Provider>) -> Self {
        Self {
            home: home.or_else(account::native_codex_home),
            account,
            provider: provider.map(|p| (p.id.clone(), p.base_url.clone(), p.has_key)),
            harness: None,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct CodexThread {
    pub id: Uuid,
    scope: CodexScope,
    pub usage: Option<CodexUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUsage>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct ContextUsage {
    pub used: u64,
    pub window: Option<u64>,
}

pub enum GeneratedImage {
    File(PathBuf),
    Inline(String),
}

pub enum Progress {
    Canvas(crate::canvas_actions::Call),
    GeneratedImage(GeneratedImage),
    Activity(Activity),
    Context(Uuid, ContextUsage),
    Compacted(usize),
    Question(UserInputRequest),
    Resolved(Value),
    Notice(String),
}

// A request belongs to the current app-server connection, never to saved history.
pub struct UserInputRequest {
    pub id: Value,
    pub questions: Vec<UserQuestion>,
    pub is_blocking: bool,
    pub reply: InputReply,
}

// Async agent messages have no outstanding RPC. The answer is a normal follow-up.
pub enum InputReply {
    Request(tokio::sync::mpsc::UnboundedSender<Value>),
    Async(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    #[serde(default, deserialize_with = "user_options")]
    pub options: Vec<UserOption>,
    #[serde(default)]
    pub is_other: bool,
    #[serde(default)]
    pub is_secret: bool,
}

#[derive(Deserialize)]
pub struct UserOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

fn user_options<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<UserOption>, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or_default())
}

impl UserInputRequest {
    pub fn answer(&self, answers: Vec<String>) -> bool {
        let InputReply::Request(reply) = &self.reply else {
            return false;
        };
        let answers: Value = self
            .questions
            .iter()
            .zip(answers)
            .map(|(question, answer)| (question.id.clone(), json!({ "answers": [answer] })))
            .collect();
        reply
            .send(json!({ "id": self.id, "result": { "answers": answers } }))
            .is_ok()
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct CodexUsage {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
}

pub struct Reply {
    pub text: String,
    pub codex: Option<CodexThread>,
}

impl Reply {
    fn plain(text: String) -> Self {
        Self { text, codex: None }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Turn {
    pub question: Message,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub guidance: Vec<Message>,
    pub agent: String,
    pub answer: Option<String>,
    pub error: Option<String>,
    pub steps: Vec<Step>,
    pub elapsed_ms: Option<u64>,
}

impl Turn {
    pub fn add_guidance(&mut self, message: Message) {
        // Steering and native tool answers can be acknowledged out of order.
        let at = self
            .guidance
            .partition_point(|m| m.steered_at_ms <= message.steered_at_ms);
        self.guidance.insert(at, message);
    }

    pub fn full_question(&self) -> Message {
        let mut question = self.question.clone();
        for message in &self.guidance {
            if !question.text.is_empty() && !message.text.is_empty() {
                question.text.push_str("\n\n");
            }
            question.text.push_str(&message.with_question());
            question.images.extend_from_slice(&message.images);
            question.files.extend_from_slice(&message.files);
        }
        question
    }
}

impl Conversation {
    pub fn from_saved<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut chat = Self::deserialize(deserializer)?;
        if chat.agent == Agent::DeepSeek && chat.provider.is_none() && chat.harness.is_none() {
            // Older nodes saved account model IDs as ACP tuples. Plain IDs and
            // successful conversations with ACP's old default used the local API key.
            let route = if let Some(id) = HarnessRoute::Account.model_id(&chat.model) {
                chat.model = id;
                HarnessRoute::Account
            } else if !chat.model.is_empty() || chat.turns.iter().any(|t| t.answer.is_some()) {
                HarnessRoute::ApiKey
            } else {
                HarnessRoute::Account
            };
            chat.harness = Some(route);
            if let Some(scope) = &mut chat.write_scope {
                scope.harness = Some(route);
            }
        }
        Ok(chat)
    }

    pub fn harness_route(&self) -> HarnessRoute {
        if self.provider.is_some() {
            HarnessRoute::ApiKey
        } else {
            self.harness.unwrap_or(HarnessRoute::Account)
        }
    }

    fn selected_account(&self, local: &LocalOptions, provider: Option<&Provider>) -> Option<Uuid> {
        match (&self.agent, provider) {
            (Agent::Codex, Some(p)) if !p.has_key => local.cli_active_account,
            (_, Some(_)) => None,
            (Agent::Codex, None) => self.account_id.or(local.cli_active_account),
            _ => self.account_id,
        }
    }

    fn permission_scope(&self, settings: &Settings) -> Option<CodexScope> {
        if !matches!(self.agent, Agent::Codex | Agent::DeepSeek) {
            return None;
        }
        let default = LocalOptions::default();
        let local = settings.local.get(&self.agent.id()).unwrap_or(&default);
        let provider = match &self.provider {
            Some(id) => Some(settings.provider(id)?),
            None => None,
        };
        if self.agent == Agent::DeepSeek {
            let id = self.selected_account(local, provider);
            return Some(CodexScope {
                home: account::effective_home(&self.agent, local, id)
                    .ok()?
                    .or_else(|| account::original_home(&self.agent)),
                account: id,
                provider: provider.map(|p| (p.id.clone(), p.base_url.clone(), p.has_key)),
                harness: provider.is_none().then(|| self.harness_route()),
            });
        }
        let id = self.selected_account(local, provider);
        let home = account::effective_home(&self.agent, local, id).ok()?;
        Some(CodexScope::new(id, home, provider))
    }

    pub fn current_thread(&self, settings: &Settings) -> Option<&CodexThread> {
        let thread = self.codex.as_ref()?;
        (self.agent == Agent::Codex && thread.scope == self.permission_scope(settings)?)
            .then_some(thread)
    }

    pub fn permission(&self, settings: &Settings) -> CodexPermission {
        let (permission, scope) = match (&self.write_scope, &self.full_access_scope) {
            (Some(scope), None) => (CodexPermission::WorkspaceWrite, scope),
            (None, Some(scope)) => (CodexPermission::FullAccess, scope),
            _ => return CodexPermission::ReadOnly,
        };
        if self.permission_scope(settings).as_ref() == Some(scope) {
            permission
        } else {
            CodexPermission::ReadOnly
        }
    }

    pub fn set_permission(&mut self, settings: &Settings, permission: CodexPermission) {
        (self.write_scope, self.full_access_scope) = match permission {
            CodexPermission::ReadOnly => (None, None),
            CodexPermission::WorkspaceWrite => (self.permission_scope(settings), None),
            CodexPermission::FullAccess => (None, self.permission_scope(settings)),
        };
    }

    pub fn finish(&mut self, result: Result<Reply, String>, elapsed_ms: u64) {
        let Some(turn) = self.turns.last_mut().map(Arc::make_mut) else {
            return;
        };
        turn.finish_steps(&result, elapsed_ms);
        match result {
            Ok(reply) => {
                turn.answer = Some(reply.text);
                if let Some(thread) = &reply.codex {
                    if self.codex.as_ref().map(|old| old.id) != Some(thread.id) {
                        self.summarized_turns.get_or_insert(0);
                    }
                }
                self.codex = reply.codex;
            }
            Err(error) => {
                // Only detach a missing rollout. A network error or cancellation keeps the thread.
                if self.codex.as_ref().is_some_and(|t| {
                    error.contains(&format!("no rollout found for thread id {}", t.id))
                }) {
                    self.codex = None;
                    turn.error = Some(
                        "找不到原 Codex 会话。点击重试，会用节点中已有的问答新建会话。".into(),
                    );
                } else {
                    turn.error = Some(error);
                }
            }
        }
    }
}

pub struct Request {
    agent: Agent,
    plugin: Option<Plugin>,
    command: Option<String>,
    account_home: Option<PathBuf>,
    account_id: Option<uuid::Uuid>,
    provider: Option<Provider>,
    harness: HarnessRoute,
    model: String,
    effort: String,
    fast: Option<bool>,
    audio_input: bool,
    permission: CodexPermission,
    root: PathBuf,
    context: Value,
    history: Vec<(Message, String)>,
    question: Message,
    thread_id: Option<Uuid>,
    previous_thread: Option<(Uuid, Option<PathBuf>)>,
    summarized_turns: Option<usize>,
    completed_turns: usize,
}

impl LocalOptions {
    fn account_home(
        &self,
        agent: &Agent,
        id: Option<uuid::Uuid>,
    ) -> Result<Option<PathBuf>, String> {
        if !matches!(agent, Agent::Codex | Agent::Claude | Agent::DeepSeek) {
            return Ok(None);
        }
        if let Some(id) = id {
            let profile = self
                .accounts
                .iter()
                .find(|p| p.id == id)
                .ok_or("此对话绑定的账号已移除，请重新选择账号。")?;
            if profile.needs_login {
                return Err("所选账号需要登录，请前往 Agent 设置完成登录。".into());
            }
        }
        let home = account::request_home(agent, self, id)?;
        if home.as_ref().is_some_and(|home| !home.is_dir()) {
            return Err("所选账号的配置目录不存在，请在 Agent 设置中重新登录。".into());
        }
        Ok(home)
    }
}

impl Request {
    pub fn new(
        settings: &Settings,
        chat: &Conversation,
        root: &Path,
        zoom: f64,
        question: &Message,
    ) -> Result<Self, String> {
        let agent = chat.agent.clone();
        if !settings.enabled(&agent) {
            return Err(format!(
                "{} 已停用，可在 Agent 设置中重新启用。",
                settings.name(&agent)
            ));
        }
        let plugin = match &agent {
            Agent::Plugin(id) => Some(
                settings
                    .plugin(id)
                    .ok_or("此对话的插件已卸载，请重新安装，或用其他 Agent 新建对话。")?
                    .clone(),
            ),
            _ => None,
        };
        let provider = match &chat.provider {
            Some(id) => {
                let p = settings
                    .provider(id)
                    .ok_or("所选 API 账号已删除，请重新选择。")?;
                if !settings.accepts(&agent, p) {
                    return Err("API 协议已变更，请重新选择兼容的账号。".into());
                }
                Some(p.clone())
            }
            None if agent == Agent::Api => {
                return Err("请先在「设置 → Agent → 模型 API」添加账号，再选择 API 账号。".into())
            }
            None => None,
        };
        let model = [
            Some(chat.model.as_str()),
            provider.as_ref().map(|p| p.model.as_str()),
        ]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_owned();
        if agent == Agent::Api && model.is_empty() {
            return Err("请填写模型 ID，或在「设置 → Agent」的 API 账号中指定默认模型。".into());
        }
        let (effort, fast) = if agent == Agent::Codex && provider.is_none() {
            (chat.effort.trim().to_owned(), chat.fast)
        } else if agent == Agent::DeepSeek {
            (chat.effort.trim().to_owned(), None)
        } else {
            (String::new(), None)
        };
        let default = LocalOptions::default();
        let local = settings.local.get(&agent.id()).unwrap_or(&default);
        let account_id = chat.selected_account(local, provider.as_ref());
        let account_home = if provider.is_none() {
            local.account_home(&agent, account_id)?
        } else {
            None
        };
        let current = chat.current_thread(settings);
        let previous = chat
            .codex
            .as_ref()
            .filter(|_| agent == Agent::Codex && current.is_none());
        // Only native Codex accounts can share a session. Keep authorization and
        // connection-specific settings tied to the exact scope above.
        let thread_id = current
            .or_else(|| previous.filter(|t| t.scope.provider.is_none() && provider.is_none()))
            .map(|thread| thread.id);
        // Keep a fallback for an account switch, but never replay it on resume.
        let history = if current.is_some() {
            Vec::new()
        } else {
            chat.turns
                .iter()
                .filter_map(|t| Some((t.full_question(), t.answer.as_ref()?.clone())))
                .collect()
        };
        if matches!(agent, Agent::Api | Agent::Antigravity) {
            if history.iter().any(|(q, _)| !q.files.is_empty()) {
                return Err(
                    "历史消息包含当前连接无法读取的本地文件。请新建对话，使用 Codex 发送文件。"
                        .into(),
                );
            }
            if !question.files.is_empty() {
                return Err(
                    "当前连接无法读取本地文件。请移除文件，或新建 Codex 对话发送文件。".into(),
                );
            }
        }
        if agent == Agent::Antigravity {
            if history
                .iter()
                .any(|(message, _)| !message.images.is_empty())
            {
                return Err(
                    "此对话的历史记录包含图片。请新建纯文字对话，或用支持图片的 Agent 新建对话。"
                        .into(),
                );
            }
            if !question.images.is_empty() {
                return Err(
                    "Antigravity 的流式输入仅支持文字。请移除图片，或用支持图片的 Agent 新建对话。"
                        .into(),
                );
            }
        }
        Ok(Self {
            command: settings.command(&agent).map(str::to_owned),
            harness: chat.harness_route(),
            account_home,
            account_id,
            agent,
            plugin,
            provider,
            model,
            effort,
            fast,
            audio_input: chat.audio_input,
            permission: chat.permission(settings),
            root: root.to_owned(),
            context: json!({
                "project": root.file_name().unwrap_or(root.as_os_str()).to_string_lossy(),
                "directory": crate::home::display_path(root), "zoom_percent": (zoom * 100.0).round()
            }),
            history,
            question: question.clone(),
            thread_id,
            previous_thread: previous.map(|t| (t.id, t.scope.home.clone())),
            summarized_turns: chat.summarized_turns,
            completed_turns: chat.turns.iter().filter(|t| t.answer.is_some()).count(),
        })
    }

    pub fn retry_after(&mut self, turn: &Turn) {
        // Keep the original thread available if the user switches back instead.
        if self.previous_thread.is_some()
            && turn
                .error
                .as_deref()
                .is_some_and(|e| e.contains("invalid_encrypted_content"))
        {
            self.thread_id = None;
        }
    }

    pub fn running_account(&self) -> Option<(Agent, Option<uuid::Uuid>)> {
        if self.agent == Agent::Codex && self.provider.as_ref().is_some_and(|p| !p.has_key) {
            // A keyless connection still launches Codex in the native configuration.
            return Some((Agent::Codex, None));
        }
        if self.provider.is_some() || matches!(self.agent, Agent::Plugin(_) | Agent::Api) {
            return None;
        }
        let isolated = self.account_id.filter(|_| self.account_home.is_some());
        Some((self.agent.clone(), isolated))
    }

    fn instructions(&self) -> String {
        format!(
            "你正在 GMCanvas 中与用户协作。发送这条消息时的画布信息如下。\n{}",
            self.context
        )
    }

    pub fn label(&self, settings: &Settings) -> String {
        let mut parts = vec![settings.name(&self.agent)];
        if let Some(p) = &self.provider {
            parts.push(&p.name);
        }
        if !self.model.is_empty() {
            parts.push(&self.model);
        }
        if !self.effort.is_empty() {
            parts.push(models::effort_name(&self.effort));
        }
        if let Some(fast) = self.fast {
            parts.push(if fast { "Fast" } else { "标准速度" });
        }
        if matches!(self.agent, Agent::Codex | Agent::DeepSeek) {
            parts.push(self.permission.label());
        }
        parts.join(" · ")
    }

    fn prompt(&self) -> Message {
        let mut prompt = self.prompt_with_summary(0);
        if !prompt.files.is_empty() {
            prompt.text = prompt.text_with_files();
            prompt.files.clear();
        }
        prompt
    }

    fn prompt_with_summary(&self, summarized_turns: usize) -> Message {
        let mut images = Vec::new();
        let mut text = self.instructions();
        let (earlier, recent) = self
            .history
            .split_at(summarized_turns.min(self.history.len()));
        if !earlier.is_empty() {
            text.push_str("\n较早对话的本地摘要（仅供参考，旧图已省略）：\n");
            text.push_str(&handoff::summary(earlier));
        }
        // Single-prompt clients receive the pictures together, after all the text.
        let mut with_images = |message: &Message, mut line: String| {
            for path in &message.images {
                images.push(path.clone());
                line.push_str(&format!(" [附图 {}]", images.len()));
            }
            line
        };
        if !recent.is_empty() {
            let history: Vec<_> = recent
                .iter()
                .map(|(question, answer)| {
                    (with_images(question, question.text_with_files()), answer)
                })
                .collect();
            text.push_str("\n此前对话（按时间排序的用户问题与回复）：\n");
            text.push_str(&json!(history).to_string());
        }
        text.push_str("\n用户当前的消息：\n");
        text.push_str(&with_images(&self.question, self.question.text.clone()));
        Message {
            text,
            in_reply_to: None,
            images,
            files: self.question.files.clone(),
            steered_at_ms: None,
        }
    }

    async fn run(
        self,
        stopped: oneshot::Receiver<()>,
        steer: tokio::sync::mpsc::UnboundedReceiver<Steer>,
        progress: impl Fn(Progress),
    ) -> Result<Reply, String> {
        let key = self
            .provider
            .as_ref()
            .map(Provider::key)
            .transpose()?
            .unwrap_or_default();
        let emit = |mut event: Progress| {
            match &mut event {
                Progress::Activity(item) => item.prepare(&key),
                Progress::Notice(message) => activity::prepare_text(message, &key),
                Progress::Question(request) if !key.is_empty() => {
                    if let InputReply::Async(text) = &mut request.reply {
                        activity::prepare_text(text, &key);
                    }
                    for q in &mut request.questions {
                        q.header = q.header.replace(&key, "•••");
                        q.question = q.question.replace(&key, "•••");
                        for option in &mut q.options {
                            option.label = option.label.replace(&key, "•••");
                            option.description = option.description.replace(&key, "•••");
                        }
                    }
                }
                _ => {}
            }
            progress(event);
        };
        let result = match self.agent {
            Agent::Api => until_stopped(stopped, api::reply(&self, &key, &emit))
                .await
                .map(Reply::plain),
            _ => local::reply(&self, &key, stopped, steer, emit).await,
        };
        result
            .and_then(|mut reply| {
                if reply.text.trim().is_empty() {
                    Err("Agent 返回了空回复。".into())
                } else {
                    reply.text = reply.text.trim().to_owned();
                    if !key.is_empty() {
                        reply.text = reply.text.replace(&key, "•••");
                    }
                    Ok(reply)
                }
            })
            .map_err(|e| {
                let redacted = if key.is_empty() {
                    e
                } else {
                    e.replace(&key, "•••")
                };
                local::redact(&redacted).chars().take(1600).collect()
            })
    }
}

pub struct Job<T = String> {
    pub result: mpsc::Receiver<Result<T, String>>,
    cancel: Option<oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

pub struct Steering {
    tx: tokio::sync::mpsc::UnboundedSender<Steer>,
    ctx: egui::Context,
}

struct Steer {
    message: Message,
    result: mpsc::Sender<Result<(), String>>,
    ctx: egui::Context,
}

impl Steering {
    pub fn send(&self, message: Message) -> mpsc::Receiver<Result<(), String>> {
        let (result, rx) = mpsc::channel();
        let _ = self.tx.send(Steer {
            message,
            result,
            ctx: self.ctx.clone(),
        });
        rx
    }
}

impl Steer {
    fn finish(self, result: Result<(), String>) {
        let _ = self.result.send(result);
        self.ctx.request_repaint();
    }
}

impl Job<Reply> {
    pub fn start(
        request: Request,
        ctx: egui::Context,
        progress: mpsc::Sender<(std::time::Instant, Progress)>,
    ) -> Result<(Self, Option<Steering>), String> {
        let viewport = ctx.viewport_id();
        let repaint = ctx.clone();
        let emit = move |item| {
            if progress.send((std::time::Instant::now(), item)).is_ok() {
                repaint.request_repaint_of(viewport);
            }
        };
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let steering = (request.agent == Agent::Codex).then(|| Steering {
            tx,
            ctx: ctx.clone(),
        });
        let worker = Self::spawn_cancellable(move |stopped| request.run(stopped, rx, emit), ctx)?;
        Ok((worker, steering))
    }
}

async fn until_stopped<T>(
    stopped: oneshot::Receiver<()>,
    task: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::select! { biased;
        _ = stopped => Err("已停止。".into()),
        result = task => result,
    }
}

impl<T> Job<T> {
    pub(crate) fn spawn(
        task: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
        ctx: egui::Context,
    ) -> Result<Self, String>
    where
        T: Send + 'static,
    {
        Self::spawn_cancellable(move |stopped| until_stopped(stopped, task), ctx)
    }

    fn spawn_cancellable<F>(
        task: impl FnOnce(oneshot::Receiver<()>) -> F + Send + 'static,
        ctx: egui::Context,
    ) -> Result<Self, String>
    where
        F: std::future::Future<Output = Result<T, String>>,
        T: Send + 'static,
    {
        let (send, result) = mpsc::channel();
        let (cancel, stopped) = oneshot::channel();
        let viewport = ctx.viewport_id();
        let worker = std::thread::Builder::new()
            .name("gmcanvas-agent".into())
            .spawn(move || {
                let reply = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())
                    .and_then(|rt| {
                        let result = rt.block_on(task(stopped));
                        // On Windows a cancelled child-pipe read can outlive the CLI.
                        // Let Tokio retire that blocking read without delaying the UI.
                        rt.shutdown_background();
                        result
                    });
                let _ = send.send(reply);
                ctx.request_repaint_of(viewport);
                if viewport != egui::ViewportId::ROOT {
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
            })
            .map_err(|e| format!("无法启动对话：{e}"))?;
        Ok(Self {
            result,
            cancel: Some(cancel),
            worker: Some(worker),
        })
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.cancel.take() {
            let _ = tx.send(());
        }
    }

    pub fn is_stopping(&self) -> bool {
        self.cancel.is_none()
    }

    pub(crate) fn take_result(slot: &mut Option<Self>) -> Option<Result<T, String>> {
        let result = match slot.as_ref()?.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("后台任务已结束".into()),
        };
        *slot = None;
        Some(result)
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
