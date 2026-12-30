use super::{
    account::{self, probe_command, CodexSession},
    find_executable, Agent, Conversation, HarnessRoute, Job, LocalOptions, Provider, Settings,
};
use eframe::egui;
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{ChildStderr, Command},
};

#[derive(Default)]
pub(crate) struct Catalog {
    pub default: Option<String>,
    pub choices: Vec<ModelChoice>,
    reasoning: BTreeMap<String, Reasoning>,
    configured_effort: Option<String>,
    fast_modes: BTreeMap<String, FastMode>,
}

pub(crate) struct ModelChoice {
    pub id: String,
    pub name: String,
    pub variants: Vec<Variant>,
    pub audio_input: bool,
}

pub(crate) struct Variant {
    pub id: String,
    pub name: String,
    pub effort: String,
}

impl ModelChoice {
    fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            variants: Vec::new(),
            audio_input: false,
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.id == id || self.variants.iter().any(|v| v.id == id)
    }
}

struct Reasoning {
    supported: Vec<Effort>,
    default: Option<String>,
}

pub(crate) struct Effort {
    pub id: String,
    pub description: Option<String>,
}

pub(crate) fn effort_name(id: &str) -> &str {
    match id {
        "off" => "Off",
        "none" => "None",
        "minimal" => "Minimal",
        "low" => "Light",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra High",
        "max" => "Max",
        "ultra" => "Ultra",
        _ => id,
    }
}

pub(crate) struct FastMode {
    pub default: bool,
    pub description: Option<String>,
}

impl Catalog {
    pub(super) fn from_choices(choices: Vec<(String, String)>) -> Self {
        Self {
            choices: choices
                .into_iter()
                .map(|(id, name)| ModelChoice::new(id, name))
                .collect(),
            ..Default::default()
        }
    }

    pub fn choice(&self, id: &str) -> Option<&ModelChoice> {
        self.choices.iter().find(|choice| choice.contains(id))
    }

    pub fn efforts(&self, model: &str) -> &[Effort] {
        self.reasoning
            .get(model)
            .map_or(&[], |r| r.supported.as_slice())
    }

    pub fn default_effort(&self, model: &str) -> Option<&str> {
        let reasoning = self.reasoning.get(model)?;
        self.configured_effort
            .as_deref()
            .filter(|id| reasoning.supported.iter().any(|effort| effort.id == *id))
            .or(reasoning.default.as_deref())
    }

    pub fn fast_mode(&self, model: &str) -> Option<&FastMode> {
        self.fast_modes.get(model)
    }
}

pub(crate) fn load_provider(
    ctx: &egui::Context,
    provider: Provider,
    key: Option<String>,
) -> Result<Job<Catalog>, String> {
    Job::spawn(super::api::models(provider, key), ctx.clone())
}

pub(crate) fn load_harness(
    ctx: &egui::Context,
    settings: &Settings,
    provider: Option<Provider>,
    key: Option<String>,
    route: HarnessRoute,
    id: Option<uuid::Uuid>,
) -> Result<Job<Catalog>, String> {
    use super::{acp, CodexPermission};
    let executable = settings
        .executable(&Agent::DeepSeek)
        .ok_or("请先安装 DeepSeek Harness 或 dsh。")?;
    let home = settings
        .local
        .get("deepseek")
        .cloned()
        .unwrap_or_default()
        .account_home(&Agent::DeepSeek, id)?;
    Job::spawn(
        async move {
            let key = match (key, &provider) {
                (Some(value), _) => value,
                (None, Some(p)) => p.key()?,
                _ => String::new(),
            };
            let mut cmd = account::cli_command(&executable, &Agent::DeepSeek, home.as_deref());
            let temp = acp::harness(&mut cmd, provider.as_ref(), &key, CodexPermission::ReadOnly)?;
            let session = tokio::time::timeout(
                Duration::from_secs(25),
                acp::catalog(cmd, temp.path(), route),
            )
            .await
            .map_err(|_| "读取 DeepSeek Harness 模型超时。")?
            .map_err(|_| match route {
                HarnessRoute::Account => {
                    "暂时无法读取 DeepSeek 登录账号的模型，请检查网络和本机登录状态。"
                }
                HarnessRoute::ApiKey => "暂时无法读取 DeepSeek API 模型，请检查网络和 API 配置。",
            })?;
            let mut catalog = Catalog {
                default: acp::option(&session, "model")
                    .and_then(|o| o["currentValue"].as_str())
                    .and_then(|value| route.model_id(value)),
                ..Default::default()
            };
            for (id, item) in route.choices(&session) {
                let name = item["name"].as_str().unwrap_or(&id);
                catalog.choices.push(ModelChoice::new(&id, name));
                if let Some(option) = acp::option(&session, "reasoning_effort") {
                    let supported = option["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|level| {
                            Some(Effort {
                                id: level["value"].as_str()?.to_owned(),
                                description: level["description"].as_str().map(str::to_owned),
                            })
                        })
                        .collect();
                    let default = option["currentValue"].as_str().map(str::to_owned);
                    catalog
                        .reasoning
                        .insert(id, Reasoning { supported, default });
                }
            }
            Ok(catalog)
        },
        ctx.clone(),
    )
}

pub(crate) fn load(
    ctx: &egui::Context,
    root: &Path,
    settings: &Settings,
    chat: &Conversation,
) -> Result<Job<Catalog>, String> {
    if let Some(id) = &chat.provider {
        let provider = settings
            .provider(id)
            .filter(|p| settings.accepts(&chat.agent, p))
            .ok_or("请重新选择可用的 API 账号。")?
            .clone();
        return if chat.agent == Agent::DeepSeek {
            load_harness(
                ctx,
                settings,
                Some(provider),
                None,
                HarnessRoute::ApiKey,
                None,
            )
        } else {
            load_provider(ctx, provider, None)
        };
    }
    if chat.agent == Agent::DeepSeek {
        return load_harness(
            ctx,
            settings,
            None,
            None,
            chat.harness_route(),
            chat.account_id,
        );
    }
    let agent = chat.agent.clone();
    let account = chat.account_id;
    let local = settings.local.get(&agent.id()).cloned().unwrap_or_default();
    let command = settings.command(&agent).ok_or("未配置 CLI")?.to_owned();
    let root = root.to_owned();
    Job::spawn(
        async move {
            let path = find_executable(&command, None).ok_or("未找到 CLI，请检查 Agent 设置。")?;
            tokio::time::timeout(Duration::from_secs(30), async {
                if agent == Agent::Codex {
                    return codex(&path, &root, &local, account).await;
                }
                let home = local.account_home(&agent, account)?;
                let cmd = probe_command(&path, &agent, home.as_deref());
                match agent {
                    Agent::Claude => claude(cmd).await,
                    Agent::Antigravity => antigravity(cmd).await,
                    _ => Err("当前连接未提供模型列表。".into()),
                }
            })
            .await
            .map_err(|_| "读取模型超时，请重试。".to_owned())?
        },
        ctx.clone(),
    )
}

enum RefreshFailure {
    Expired,
    Unavailable,
}

async fn codex(
    path: &Path,
    root: &Path,
    local: &LocalOptions,
    id: Option<uuid::Uuid>,
) -> Result<Catalog, String> {
    let home = local.account_home(&Agent::Codex, id)?;
    let mut renewed = account::refresh_if_due(path, home.as_deref()).await?;
    loop {
        let mut cmd = probe_command(path, &Agent::Codex, home.as_deref());
        cmd.current_dir(root)
            .env("RUST_LOG", "error")
            .stderr(Stdio::piped());
        let mut cli = CodexSession::start(cmd).await?;
        let stderr = cli.take_stderr().ok_or("无法读取 Codex 诊断信息。")?;
        let (result, failure) = tokio::join!(codex_catalog(cli, root), refresh_failure(stderr));
        match failure {
            None => return result,
            Some(RefreshFailure::Expired) if !renewed => {
                let home = local.account_home(&Agent::Codex, id)?;
                account::renew_codex(path, home.as_deref()).await?;
                renewed = true;
            }
            Some(RefreshFailure::Expired) => return Err(account::REFRESH_FAILED.into()),
            Some(RefreshFailure::Unavailable) => {
                return Err("Codex 无法刷新模型列表，请检查连接后重试。".into())
            }
        }
    }
}

async fn refresh_failure(stderr: ChildStderr) -> Option<RefreshFailure> {
    // model/list can succeed with the bundled models after a failed online refresh.
    // Drain stderr through process exit so a late diagnostic cannot race the RPC.
    let mut lines = BufReader::new(stderr).lines();
    let mut failure = None;
    while let Ok(Some(line)) = lines.next_line().await {
        if line.contains("failed to refresh available models") {
            if line.contains("token_expired") {
                failure = Some(RefreshFailure::Expired);
            } else if failure.is_none() {
                failure = Some(RefreshFailure::Unavailable);
            }
        }
    }
    failure
}

async fn codex_catalog(mut cli: CodexSession, root: &Path) -> Result<Catalog, String> {
    let mut catalog = Catalog::default();
    let mut cursor = Value::Null;
    loop {
        let reply = cli
            .request(
                "model/list",
                json!({"limit":100,"cursor":cursor,"includeHidden":false}),
            )
            .await?;
        let page = &reply["result"];
        for model in page["data"]
            .as_array()
            .ok_or("无法读取 Codex 模型，请检查 CLI 版本和登录状态。")?
        {
            if model["hidden"] == true {
                continue;
            }
            let Some(id) = model["model"].as_str().or_else(|| model["id"].as_str()) else {
                continue;
            };
            if model["isDefault"] == true {
                catalog.default = Some(id.into());
            }
            let name = model["displayName"].as_str().unwrap_or(id);
            let mut choice = ModelChoice::new(id, name);
            choice.audio_input = model["inputModalities"]
                .as_array()
                .is_some_and(|inputs| inputs.iter().any(|v| v == "audio"));
            catalog.choices.push(choice);
            if let Some(tier) = model["serviceTiers"]
                .as_array()
                .and_then(|tiers| tiers.iter().find(|tier| tier["id"] == "priority"))
            {
                let description = tier["description"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                    .map(str::to_owned);
                let default = model["defaultServiceTier"] == "priority";
                catalog.fast_modes.insert(
                    id.into(),
                    FastMode {
                        default,
                        description,
                    },
                );
            }
            if let Some(options) = model["supportedReasoningEfforts"].as_array() {
                let supported = options
                    .iter()
                    .filter_map(|option| {
                        Some(Effort {
                            id: option["reasoningEffort"].as_str()?.to_owned(),
                            description: option["description"]
                                .as_str()
                                .filter(|text| !text.trim().is_empty())
                                .map(str::to_owned),
                        })
                    })
                    .collect();
                let default = model["defaultReasoningEffort"].as_str().map(str::to_owned);
                catalog
                    .reasoning
                    .insert(id.into(), Reasoning { supported, default });
            }
        }
        let Some(next) = page["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
            break;
        };
        cursor = Value::from(next);
    }
    // Only a successful config read can tell us the catalog default applies.
    let reply = cli.request("config/read", json!({"cwd":root})).await?;
    let config = reply
        .pointer("/result/config")
        .ok_or("无法读取 Codex 默认模型，请检查 CLI 配置后重试。")?;
    if let Some(id) = config["model"].as_str().filter(|s| !s.is_empty()) {
        catalog.default = Some(id.to_owned());
    }
    catalog.configured_effort = config["model_reasoning_effort"].as_str().map(str::to_owned);
    if config["features"]["fast_mode"] == false {
        catalog.fast_modes.clear();
    } else if let Some(tier) = config["service_tier"].as_str() {
        for mode in catalog.fast_modes.values_mut() {
            mode.default = matches!(tier, "priority" | "fast");
        }
    }
    Ok(catalog)
}

async fn claude(mut cmd: Command) -> Result<Catalog, String> {
    // The SDK initialization reply advertises model aliases. No user turn is sent.
    let mut child = cmd
        .args([
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
            "--max-turns",
            "0",
            "--safe-mode",
            "--strict-mcp-config",
            "--tools",
            "",
        ])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let init =
        json!({"type":"control_request","request_id":"models","request":{"subtype":"initialize"}});
    child
        .stdin
        .as_mut()
        .ok_or("无法打开 Claude Code 输入")?
        .write_all(format!("{init}\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(child.stdout.take().ok_or("无法读取 Claude Code 输出")?).lines();
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        let Ok(event) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if event["type"] != "control_response" || event["response"]["request_id"] != "models" {
            continue;
        }
        let Some(models) = event
            .pointer("/response/response/models")
            .and_then(Value::as_array)
        else {
            break;
        };
        let mut catalog = Catalog::default();
        for model in models {
            let Some(id) = model["value"].as_str() else {
                continue;
            };
            if id == "default" {
                catalog.default = model["resolvedModel"].as_str().map(str::to_owned);
            } else {
                let name = model["displayName"].as_str().unwrap_or(id);
                catalog.choices.push(ModelChoice::new(id, name));
            }
        }
        return Ok(catalog);
    }
    Err("无法读取 Claude Code 模型，请检查 CLI 版本和登录状态。".into())
}

async fn antigravity(mut cmd: Command) -> Result<Catalog, String> {
    let out = cmd
        .arg("models")
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("无法读取 Antigravity 模型，请检查 CLI 登录状态。".into());
    }
    let mut catalog = Catalog::default();
    let mut groups = BTreeMap::new();
    let output = String::from_utf8_lossy(&out.stdout);
    for (id, name) in output.lines().filter_map(|line| line.split_once('\t')) {
        let (id, name) = (id.trim(), name.trim());
        let Some((base, title, effort)) = agy_variant(id, name) else {
            catalog.choices.push(ModelChoice::new(id, name));
            continue;
        };
        // Keep a real --model ID for the initial choice and for each effort.
        let index = *groups.entry((base, title)).or_insert_with(|| {
            catalog.choices.push(ModelChoice::new(id, title));
            catalog.choices.len() - 1
        });
        let variants = &mut catalog.choices[index].variants;
        if !variants.iter().any(|v| v.id == id) {
            variants.push(Variant {
                id: id.into(),
                name: name.into(),
                effort: effort.into(),
            });
        }
    }
    Ok(catalog)
}

fn agy_variant<'a>(id: &'a str, name: &'a str) -> Option<(&'a str, &'a str, &'a str)> {
    let (base, suffix) = id.rsplit_once('-')?;
    let (title, effort) = name.strip_suffix(')')?.rsplit_once(" (")?;
    // Parentheses can also identify distinct models, e.g. Orchestrator (Neon).
    (matches!(suffix, "none" | "low" | "medium" | "high" | "xhigh" | "max")
        && suffix.eq_ignore_ascii_case(effort))
    .then_some((base, title, effort))
}
