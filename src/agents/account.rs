use super::{avatar::Source, balance::Balance, Agent};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{mpsc, Arc, Weak},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::{Mutex, OnceCell},
};
use uuid::Uuid;

mod cli_home;
mod cli_provider;
mod native;
mod renewals;
pub(crate) use cli_home::{original_home, reconcile_cli_home, switch_cli_home};
pub(crate) use cli_provider::{serve_key, set_cli_provider};
pub(crate) use native::{
    effective_home, isolated_home, logout_native_cli, native_codex_home, reconcile_native_cli,
    request_home, switch_native_cli,
};
pub(crate) use renewals::Renewals;

pub(crate) const READ_RETRY: Duration = Duration::from_secs(15);
pub(super) const CODEX_READ_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Deserialize, Serialize)]
pub struct Profile {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub needs_login: bool,
    #[serde(default)]
    pub identity_key: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
}

#[derive(PartialEq)]
pub(crate) enum LoginStatus {
    SignedIn {
        identity: AccountIdentity,
        avatar: Option<Source>,
    },
    Harness(HarnessProfile),
    SignedOut,
    RefreshFailed,
    External,
    Unavailable,
    TimedOut,
}

// The desktop account and the CLI API key can be present independently.
#[derive(Deserialize, PartialEq)]
pub(crate) struct HarnessProfile {
    pub signed_in: Option<bool>,
    pub user_id: Option<String>,
    pub name: Option<String>,
    pub contact: Option<String>,
    avatar_url: Option<String>,
    pub has_key: bool,
    pub balance: Option<Vec<Balance>>,
    #[serde(
        default,
        deserialize_with = "super::balance::deepseek::deserialize_key_balance"
    )]
    pub key_balance: Option<Vec<Balance>>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct AccountIdentity {
    pub email: Option<String>,
    pub method: String,
    #[serde(default)]
    pub key: Option<String>,
}

impl AccountIdentity {
    pub(crate) fn detail_for_title(&self, title: &str) -> String {
        match &self.email {
            Some(email) if !email.eq_ignore_ascii_case(title) => {
                format!("{email} · {}", self.method)
            }
            _ => self.method.clone(),
        }
    }
}

impl LoginStatus {
    pub(crate) fn avatar(&self) -> Option<Source> {
        match self {
            Self::SignedIn { avatar, .. } => avatar.clone(),
            Self::Harness(profile) => profile.avatar_url.as_deref().and_then(Source::from_url),
            _ => None,
        }
    }

    pub(crate) fn identity(&self) -> Option<&AccountIdentity> {
        match self {
            Self::SignedIn { identity, .. } => Some(identity),
            _ => None,
        }
    }

    pub(crate) fn email(&self) -> Option<&str> {
        self.identity()?.email.as_deref()
    }

    pub(crate) fn detail_for_title(&self, title: &str) -> String {
        match self {
            Self::SignedIn { identity, .. } => identity.detail_for_title(title),
            Self::Harness(profile) => match profile.signed_in {
                Some(true) => match profile.contact.as_deref().filter(|c| *c != title) {
                    Some(contact) => format!("{contact} · 已登录"),
                    None => "DeepSeek Harness · 已登录".into(),
                },
                Some(false) => "请在 DeepSeek Harness 中登录".into(),
                None => "暂时无法读取 DeepSeek 账号资料".into(),
            },
            Self::SignedOut => "未登录".into(),
            Self::RefreshFailed => "自动续期失败，请检查网络或重新登录".into(),
            Self::External => "由服务商管理".into(),
            Self::Unavailable => "暂时无法读取登录状态".into(),
            Self::TimedOut => "读取登录状态超时，稍后重试".into(),
        }
    }
}

// Only account operations replace ACP. The official dsh services own both
// the browser callback and the credential store, including in isolated homes.
fn harness_command(cmd: &mut Command, login: bool) -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let (script, plugins) = if login {
        (
            include_str!("account/login.mjs"),
            json!([
                {"id":"webserver","name":"@deepseek-ai/dsh-host-webserver","config":{"host":"127.0.0.1","port":0}},
                {"id":"gmcanvas-login","name":"./account.mjs","inject":["deepseekAccount","webServer"]}
            ]),
        )
    } else {
        (
            include_str!("account/identity.mjs"),
            json!([
                {"id":"gmcanvas-account","name":"./account.mjs","inject":["deepseekAccount","credentials"]}
            ]),
        )
    };
    let patch = json!([{"id":"acp","disabled":true},{"insert":plugins}]);
    std::fs::write(dir.path().join("account.mjs"), script)?;
    let path = dir.path().join("account.json");
    std::fs::write(&path, patch.to_string())?;
    cmd.env("DSH_PERMISSION_MODE", "read-only")
        .env("DSH_TELEMETRY_MODE", "DISABLED")
        .env("GMC_VERSION", env!("CARGO_PKG_VERSION"))
        .args(["acp", "--patch"])
        .arg(path);
    Ok(dir)
}

async fn harness_profile(mut cmd: Command) -> Option<LoginStatus> {
    let _plugin = harness_command(&mut cmd, false).ok()?;
    let output = cmd.output().await.ok()?;
    serde_json::from_slice(&output.stdout)
        .ok()
        .map(LoginStatus::Harness)
}

pub(super) fn cli_command(path: &Path, agent: &Agent, home: Option<&Path>) -> Command {
    let mut cmd = match agent {
        #[cfg(windows)]
        Agent::DeepSeek => super::local::dsh_command(path),
        _ => Command::new(path),
    };
    cmd.kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        // A rebuild launched from Codex Desktop can inherit its registration flag.
        // Our standalone CLI has no connection to Desktop's sandbox provisioning service.
        if *agent == Agent::Codex {
            cmd.env_remove("CODEX_WINDOWS_REGISTERED_CORE");
        }
        // agy's detached updater opens a separate console when it runs agy --version.
        if *agent == Agent::Antigravity {
            cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
        }
    }
    let Some(home) = home else {
        cli_home::native_env(&mut cmd, agent);
        if *agent == Agent::Codex {
            cli_provider::native_overrides(&mut cmd);
        }
        return cmd;
    };
    match agent {
        Agent::Codex => {
            cmd.env("CODEX_HOME", home)
                .args(["-c", "cli_auth_credentials_store=\"file\""]);
            for key in [
                "OPENAI_API_KEY",
                "CODEX_API_KEY",
                "CODEX_ACCESS_TOKEN",
                "OPENAI_BASE_URL",
                "CHATGPT_BASE_URL",
            ] {
                cmd.env_remove(key);
            }
        }
        Agent::DeepSeek => {
            cmd.env("DSH_HOME", home)
                .env_remove("DEEPSEEK_API_KEY")
                .env_remove("DEEPSEEK_BASE_URL");
        }
        Agent::Claude => {
            cmd.env("CLAUDE_CONFIG_DIR", home)
                .env("ANTHROPIC_CONFIG_DIR", home.join("anthropic"));
            for key in [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_PROFILE",
                "ANTHROPIC_FEDERATION_RULE_ID",
                "ANTHROPIC_ORGANIZATION_ID",
                "ANTHROPIC_IDENTITY_TOKEN",
                "ANTHROPIC_IDENTITY_TOKEN_FILE",
                "ANTHROPIC_WORKSPACE_ID",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
                "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
                "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
                "CLAUDE_CODE_USE_FOUNDRY",
                "CLAUDE_CODE_USE_MANTLE",
            ] {
                cmd.env_remove(key);
            }
        }
        _ => {}
    }
    cmd
}

pub(super) fn probe_command(path: &Path, agent: &Agent, home: Option<&Path>) -> Command {
    let mut cmd = cli_command(path, agent, home);
    cmd.current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

pub(crate) async fn logout_agy(path: PathBuf) -> Result<(), String> {
    let mut cmd = probe_command(&path, &Agent::Antigravity, None);
    let status = tokio::time::timeout(
        Duration::from_secs(30),
        cmd.arg("logout").stdout(Stdio::null()).status(),
    )
    .await
    .map_err(|_| "Antigravity 退出超时，请刷新登录状态".to_owned())?
    .map_err(|e| format!("无法启动 Antigravity：{e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("Antigravity 未能退出登录，请刷新后重试".into())
    }
}

pub(crate) async fn login(
    agent: Agent,
    path: PathBuf,
    dir: Option<PathBuf>,
    expected_key: Option<String>,
    links: mpsc::Sender<String>,
) -> Result<LoginStatus, String> {
    if let Some(dir) = &dir {
        if dir.is_dir() {
            match read(agent.clone(), path.clone(), Some(dir.clone())).await {
                Ok(s @ LoginStatus::SignedIn { .. })
                    if expected_key.as_ref().is_none_or(|key| {
                        s.identity().and_then(|i| i.key.as_ref()) == Some(key)
                    }) =>
                {
                    return Ok(s)
                }
                Ok(LoginStatus::Harness(p))
                    if p.signed_in == Some(true)
                        && (expected_key.is_none() || expected_key == p.user_id) =>
                {
                    return Ok(LoginStatus::Harness(p))
                }
                _ => {}
            }
        }
        let mut create = std::fs::DirBuilder::new();
        create.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            create.mode(0o700);
        }
        create
            .create(dir)
            .map_err(|e| format!("无法创建账号目录：{e}"))?;
    }
    let mut cmd = probe_command(&path, &agent, dir.as_deref());
    let _plugin;
    match agent {
        Agent::Codex | Agent::Antigravity => {
            cmd.arg("login");
        }
        Agent::Claude => {
            cmd.args(["auth", "login"]);
        }
        Agent::DeepSeek => {
            _plugin = harness_command(&mut cmd, true)
                .map_err(|e| format!("无法准备 DeepSeek 登录：{e}"))?;
            // Closing stdin cancels the exact browser attempt via dsh's account service.
            cmd.stdin(Stdio::piped()).kill_on_drop(false);
        }
        _ => return Err("此插件自行管理账号".into()),
    }
    let mut child = cmd
        .env("NO_COLOR", "1")
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动登录：{e}"))?;
    // Child::wait closes stdin unless we retain our end of the cancellation pipe.
    let _login_pipe = child.stdin.take();
    let stdout = child.stdout.take().ok_or("无法读取登录进程输出")?;
    let stderr = child.stderr.take().ok_or("无法读取登录进程输出")?;
    let watch = async {
        tokio::join!(
            login_links(stdout, &links, &agent),
            login_links(stderr, &links, &agent)
        );
    };
    let wait = async {
        tokio::select! { status = child.wait() => status, _ = watch => child.wait().await }
    };
    let status = tokio::time::timeout(Duration::from_secs(600), wait)
        .await
        .map_err(|_| "登录已超时，可以重试".to_owned())?
        .map_err(|e| format!("无法启动登录：{e}"))?;
    if !status.success() {
        return Err("登录未完成，请重试".into());
    }
    match read(agent, path, dir).await {
        Ok(s @ LoginStatus::SignedIn { .. }) => Ok(s),
        Ok(LoginStatus::Harness(p)) if p.signed_in == Some(true) => Ok(LoginStatus::Harness(p)),
        _ => Err("尚未确认此账号已登录，请刷新或重试".into()),
    }
}

async fn login_links(input: impl AsyncRead + Unpin, links: &mpsc::Sender<String>, agent: &Agent) {
    let mut lines = BufReader::new(input).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Some(start) = line.find("https://") else {
            continue;
        };
        let raw = line[start..]
            .split(|c: char| c.is_whitespace() || c.is_control())
            .next()
            .unwrap_or("");
        let Ok(url) = reqwest::Url::parse(raw) else {
            continue;
        };
        if *agent == Agent::DeepSeek {
            if line == raw
                && url.origin().ascii_serialization() == "https://platform.deepseek.com"
                && url.username().is_empty()
                && url.password().is_none()
                && url.path() == "/dsh/authorize"
            {
                let _ = links.send(url.to_string());
                return;
            }
            continue;
        }
        let official = match agent {
            Agent::Codex => url.host_str() == Some("auth.openai.com"),
            Agent::Claude => matches!(
                url.host_str(),
                Some("claude.ai" | "platform.claude.com" | "console.anthropic.com")
            ),
            _ => false,
        };
        if official && url.path().trim_end_matches('/').ends_with("/authorize") {
            let _ = links.send(url.to_string());
        }
    }
}

pub(crate) async fn read(
    agent: Agent,
    path: PathBuf,
    home: Option<PathBuf>,
) -> Result<LoginStatus, String> {
    let timeout = match agent {
        Agent::Codex => CODEX_READ_TIMEOUT,
        Agent::DeepSeek => Duration::from_secs(15),
        _ => Duration::from_secs(8),
    };
    tokio::time::timeout(timeout, async {
        let mut cmd = probe_command(&path, &agent, home.as_deref());
        match agent {
            Agent::DeepSeek => Ok(harness_profile(cmd)
                .await
                .unwrap_or(LoginStatus::Unavailable)),
            Agent::Codex => {
                if refresh_if_due(&path, home.as_deref()).await.is_err() {
                    return Ok(LoginStatus::RefreshFailed);
                }
                if let Some(identity) = home
                    .clone()
                    .or_else(|| native::file_home().ok())
                    .and_then(|dir| native::read_identity(&dir.join("auth.json")).ok().flatten())
                {
                    return Ok(LoginStatus::SignedIn {
                        avatar: (identity.method != "OpenAI API Key").then_some(Source::ChatGpt),
                        identity,
                    });
                }
                let reply =
                    codex_request(cmd, "account/read", json!({"refreshToken": false})).await?;
                if let Some(error) = reply.get("error") {
                    let message = error["message"]
                        .as_str()
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    return Ok(
                        if message.contains("timed out") || message.contains("timeout") {
                            LoginStatus::TimedOut
                        } else {
                            LoginStatus::Unavailable
                        },
                    );
                }
                let data = &reply["result"];
                let account = &data["account"];
                let method = match account["type"].as_str() {
                    Some("chatgpt") => native::plan_name(account["planType"].as_str()),
                    Some("apiKey") => "OpenAI API Key",
                    Some("amazonBedrock") => "Amazon Bedrock",
                    _ if data.get("account") == Some(&Value::Null) => {
                        return Ok(match data["requiresOpenaiAuth"].as_bool() {
                            Some(true) => LoginStatus::SignedOut,
                            Some(false) => LoginStatus::External,
                            None => LoginStatus::Unavailable,
                        })
                    }
                    _ => return Ok(LoginStatus::Unavailable),
                };
                let avatar = (account["type"] == "chatgpt").then_some(Source::ChatGpt);
                Ok(signed_in(account, method, avatar))
            }
            Agent::Claude => {
                let out = cmd
                    .args(["auth", "status", "--json"])
                    .output()
                    .await
                    .map_err(|e| e.to_string())?;
                let data: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
                match data["loggedIn"].as_bool() {
                    Some(false) => Ok(LoginStatus::SignedOut),
                    Some(true) if out.status.success() => {
                        let method =
                            match (data["apiProvider"].as_str(), data["authMethod"].as_str()) {
                                (Some("bedrock"), _) => "Amazon Bedrock",
                                (Some("vertex"), _) => "Google Vertex AI",
                                (Some("foundry"), _) => "Microsoft Foundry",
                                (_, Some("api_key" | "api_key_helper" | "apiKey")) => {
                                    "Anthropic API Key"
                                }
                                (_, Some("claude.ai" | "oauth_token")) => "Claude",
                                _ => "Claude Code",
                            };
                        let avatar = data["picture"]
                            .as_str()
                            .or_else(|| data["avatarUrl"].as_str())
                            .and_then(Source::from_url);
                        Ok(signed_in(&data, method, avatar))
                    }
                    _ => Ok(LoginStatus::Unavailable),
                }
            }
            Agent::Antigravity => {
                let out = cmd
                    .args(["login", "--status"])
                    .stderr(Stdio::piped())
                    .output()
                    .await
                    .map_err(|e| e.to_string())?;
                if !out.status.success() {
                    // agy also exits with 1 when it cannot reach the login service.
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let signed_out = out.status.code() == Some(1)
                        && !stderr.contains("could not verify saved credentials");
                    return Ok(if signed_out {
                        LoginStatus::SignedOut
                    } else {
                        LoginStatus::Unavailable
                    });
                }
                // agy reports "Signed in as name@example.com (Google OAuth)." on stdout.
                let text = String::from_utf8_lossy(&out.stdout);
                let account = text
                    .trim()
                    .strip_prefix("Signed in as ")
                    .unwrap_or_default();
                let (email, method) = account
                    .trim_end_matches(").")
                    .split_once(" (")
                    .unwrap_or((account, "Antigravity"));
                Ok(LoginStatus::SignedIn {
                    identity: AccountIdentity {
                        email: email.contains('@').then(|| email.to_owned()),
                        method: method.into(),
                        key: None,
                    },
                    avatar: None,
                })
            }
            _ => Ok(LoginStatus::External),
        }
    })
    .await
    .unwrap_or(Ok(LoginStatus::TimedOut))
}

fn signed_in(account: &Value, method: &str, avatar: Option<Source>) -> LoginStatus {
    LoginStatus::SignedIn {
        identity: AccountIdentity {
            email: account["email"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            method: method.into(),
            key: None,
        },
        avatar,
    }
}

pub(super) const REFRESH_FAILED: &str =
    "Codex 登录续期失败，请重试。若仍失败，请在 Agent 设置中重新登录。";

pub(super) async fn renew_codex(path: &Path, home: Option<&Path>) -> Result<(), String> {
    // Concurrent reads share one refresh, including its error, for this profile only.
    type Refresh = OnceCell<Result<(), String>>;
    static ACTIVE: Mutex<BTreeMap<Option<PathBuf>, Weak<Refresh>>> =
        Mutex::const_new(BTreeMap::new());
    let refresh = {
        let mut active = ACTIVE.lock().await;
        active.retain(|_, request| request.strong_count() > 0);
        let slot = active.entry(home.map(Path::to_owned)).or_default();
        let refresh = slot.upgrade().unwrap_or_default();
        *slot = Arc::downgrade(&refresh);
        refresh
    };
    refresh
        .get_or_init(|| request_renewal(path, home))
        .await
        .clone()
}

async fn request_renewal(path: &Path, home: Option<&Path>) -> Result<(), String> {
    let reply = tokio::time::timeout(
        CODEX_READ_TIMEOUT,
        codex_request(
            probe_command(path, &Agent::Codex, home),
            "account/read",
            json!({"refreshToken": true}),
        ),
    )
    .await
    .map_err(|_| "Codex 登录续期超时，请重试。")??;
    if reply["result"]["account"]["type"] != "chatgpt" {
        return Err(REFRESH_FAILED.into());
    }
    Ok(())
}

pub(super) async fn refresh_if_due(path: &Path, home: Option<&Path>) -> Result<bool, String> {
    refresh_within(path, home, CODEX_READ_TIMEOUT).await
}

async fn refresh_within(path: &Path, home: Option<&Path>, lead: Duration) -> Result<bool, String> {
    let deadline = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        + lead.as_secs();
    if native::access_expiry(home).is_none_or(|exp| exp > deadline) {
        return Ok(false);
    }
    renew_codex(path, home).await?;
    if native::access_expiry(home).is_none_or(|exp| exp <= deadline) {
        return Err(REFRESH_FAILED.into());
    }
    Ok(true)
}

pub(super) async fn codex_request(
    command: Command,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    CodexSession::start(command)
        .await?
        .request(method, params)
        .await
}

// One app-server connection, shared by metadata reads and interactive turns.
pub(super) struct CodexSession {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    id: u64,
}

impl CodexSession {
    pub(super) const CLOSED: &str = "Codex 未返回结果";

    pub(super) fn spawn(mut command: Command) -> Result<Self, String> {
        let mut child = command
            .arg("app-server")
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let stdin = child.stdin.take().ok_or("无法打开 Codex 输入")?;
        let lines = BufReader::new(child.stdout.take().ok_or("无法打开 Codex 输出")?).lines();
        Ok(Self {
            child,
            stdin,
            lines,
            id: 0,
        })
    }

    pub(super) async fn start(command: Command) -> Result<Self, String> {
        let mut session = Self::spawn(command)?;
        session.initialize(|_, _| {}).await?;
        Ok(session)
    }

    pub(super) async fn initialize(
        &mut self,
        notify: impl FnMut(&str, &Value),
    ) -> Result<(), String> {
        let params = json!({
            "clientInfo": {"name": "gmcanvas", "version": env!("CARGO_PKG_VERSION")}, "capabilities": {}
        });
        let response = self
            .request_with_events("initialize", params, notify)
            .await?;
        if response.get("result").is_none() {
            return Err(response["error"]["message"]
                .as_str()
                .unwrap_or("Codex 初始化失败")
                .into());
        }
        self.send(json!({"method":"initialized"})).await
    }

    pub(super) async fn shutdown(mut self) {
        drop(self.stdin);
        if tokio::time::timeout(Duration::from_millis(500), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
        }
    }

    pub(super) fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    pub(super) async fn send(&mut self, message: Value) -> Result<(), String> {
        self.stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .map_err(|e| e.to_string())
    }

    pub(super) async fn call(&mut self, method: &str, params: Value) -> Result<u64, String> {
        self.id += 1;
        self.send(json!({"id":self.id,"method":method,"params":params}))
            .await?;
        Ok(self.id)
    }

    pub(super) async fn next(&mut self) -> Result<Value, String> {
        // Helpers can inherit stdout and keep it open after the server exits.
        let line = tokio::select! { biased;
            line = self.lines.next_line() => line.map_err(|e| e.to_string())?.ok_or(Self::CLOSED)?,
            _ = self.child.wait() => return Err(Self::CLOSED.into()),
        };
        serde_json::from_str(&line).map_err(|e| e.to_string())
    }

    pub(super) async fn reject_request(&mut self, message: &Value) -> Result<(), String> {
        self.send(json!({
            "id": message["id"],
            "error": {"code": -32601, "message": "GMCanvas does not support this request"}
        }))
        .await
    }

    pub(super) async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.request_with_events(method, params, |_, _| {}).await
    }

    pub(super) async fn request_with_events(
        &mut self,
        method: &str,
        params: Value,
        mut notify: impl FnMut(&str, &Value),
    ) -> Result<Value, String> {
        let id = self.call(method, params).await?;
        loop {
            let response = self.next().await?;
            if let Some(method) = response["method"].as_str() {
                if response["id"].is_null() {
                    notify(method, &response["params"]);
                } else {
                    self.reject_request(&response).await?;
                }
            } else if response["id"].as_u64() == Some(id) {
                return Ok(response);
            }
        }
    }
}
