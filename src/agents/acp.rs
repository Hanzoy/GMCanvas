use super::{
    activity::visible_text, Activity, ActivityKind, ActivityStatus, Agent, CodexPermission,
    HarnessRoute, Provider, Request,
};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
};

// Harness normally persists even an empty session created to query model choices.
// GMCanvas owns the transcript, so give the ACP session a turn-local store.
pub(super) fn harness(
    cmd: &mut Command,
    provider: Option<&Provider>,
    key: &str,
    permission: CodexPermission,
) -> Result<tempfile::TempDir, String> {
    let temp = tempfile::tempdir().map_err(|e| format!("无法创建 Harness 临时目录：{e}"))?;
    cmd.arg("acp").env("DSH_TELEMETRY_MODE", "DISABLED").env(
        "DSH_PERMISSION_MODE",
        match permission {
            CodexPermission::ReadOnly => "read-only",
            CodexPermission::WorkspaceWrite => "workspace-write",
            CodexPermission::FullAccess => "danger-full-access",
        },
    );
    if let Some(provider) = provider {
        if key.is_empty() {
            return Err("请先为 DeepSeek Harness 保存 API Key，或选择本机连接。".into());
        }
        let base = if provider.deepseek_official() {
            Provider::DEEPSEEK_BASE
        } else {
            super::api::anthropic_base(&provider.base_url)
        };
        // Stored native credentials take precedence over the environment.
        cmd.env("DSH_HOME", temp.path())
            .env("DEEPSEEK_API_KEY", key)
            .env("DEEPSEEK_BASE_URL", base);
    } else {
        let patch = temp.path().join("session.json");
        let overlay = json!([{"id":"session-persistence-jsonl","config":{"root":temp.path().join("sessions")}}]);
        std::fs::write(&patch, overlay.to_string())
            .map_err(|e| format!("无法配置 Harness 会话：{e}"))?;
        cmd.arg("--patch").arg(patch);
    }
    Ok(temp)
}

pub(super) fn option<'a>(session: &'a Value, id: &str) -> Option<&'a Value> {
    session["configOptions"]
        .as_array()?
        .iter()
        .find(|o| o["id"] == id)
}

fn models(session: &Value) -> impl Iterator<Item = &Value> {
    option(session, "model")
        .and_then(|o| o["options"].as_array())
        .into_iter()
        .flatten()
        .flat_map(|group| {
            group["options"]
                .as_array()
                .map_or_else(|| std::slice::from_ref(group), Vec::as_slice)
        })
}

impl HarnessRoute {
    pub(super) fn model_id(self, value: &str) -> Option<String> {
        let [route, id] = serde_json::from_str::<[String; 2]>(value).ok()?;
        let expected = match self {
            Self::Account => "deepseek-account",
            Self::ApiKey => "deepseek-official",
        };
        (route == expected).then_some(id)
    }

    pub(super) fn choices(self, session: &Value) -> impl Iterator<Item = (String, &Value)> {
        models(session)
            .filter_map(move |item| Some((self.model_id(item["value"].as_str()?)?, item)))
    }

    // A blank model means the default within this connection. ACP's own default
    // can be an API key even when the desktop user has signed in.
    fn select<'a>(self, session: &'a Value, model: &str) -> Result<&'a Value, String> {
        let current = option(session, "model").map(|o| &o["currentValue"]);
        let mut choices = self.choices(session).peekable();
        let Some(&(_, first)) = choices.peek() else {
            return Err(match self {
                Self::Account => "本机 DeepSeek 登录账号暂无可用模型。请在 DeepSeek Harness 检查登录，或手动切换到 API Key。",
                Self::ApiKey => "DeepSeek API Key 暂无可用模型，请检查 API 配置。",
            }.into());
        };
        if model.is_empty() {
            return Ok(choices
                .find(|(_, item)| Some(&item["value"]) == current)
                .map_or(first, |(_, item)| item));
        }
        choices
            .find(|(id, item)| id == model || item["value"] == model)
            .map(|(_, item)| item)
            .ok_or_else(|| "当前 DeepSeek 连接未提供此模型，请在模型菜单重新选择。".into())
    }
}

struct Session<F> {
    input: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    next: u64,
    answer: String,
    tools: HashMap<String, (Activity, bool)>,
    emit: F,
}

impl<F: Fn(Activity)> Session<F> {
    fn new(child: &mut Child, emit: F) -> Result<Self, String> {
        Ok(Self {
            input: child.stdin.take().ok_or("ACP 输入不可用。")?,
            lines: BufReader::new(child.stdout.take().ok_or("ACP 输出不可用。")?).lines(),
            next: 0,
            answer: String::new(),
            tools: HashMap::new(),
            emit,
        })
    }

    async fn open(&mut self, root: &Path, server: Option<Value>) -> Result<(Value, Value), String> {
        let init = self.call("initialize", json!({"protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"gmcanvas","version":env!("CARGO_PKG_VERSION")}})).await?;
        let session = self.call("session/new", json!({"cwd":crate::home::display_path(root),"mcpServers":server.into_iter().collect::<Vec<_>>()})).await?;
        Ok((init, session))
    }

    async fn close(&mut self, id: &str) {
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            self.call("session/close", json!({"sessionId":id})),
        )
        .await;
    }

    fn update(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                if let Some(text) = visible_text(&update["content"]) {
                    self.answer.push_str(text);
                }
            }
            Some("tool_call" | "tool_call_update") => self.tool(update),
            Some("plan") => {
                let Some(entries) = update["entries"].as_array() else {
                    return;
                };
                let mut done = 0;
                let mut lines = Vec::new();
                for entry in entries {
                    let Some(text) = entry["content"].as_str() else {
                        continue;
                    };
                    let state = match entry["status"].as_str() {
                        Some("completed") => {
                            done += 1;
                            "已完成"
                        }
                        Some("in_progress") => "进行中",
                        _ => "待处理",
                    };
                    lines.push(format!("[{state}] {text}"));
                }
                (self.emit)(Activity {
                    id: "acp_plan".into(),
                    kind: ActivityKind::Plan,
                    title: if lines.is_empty() {
                        "已清空执行计划".into()
                    } else {
                        format!("执行计划 · 已完成 {done}/{}", lines.len())
                    },
                    detail: lines.join("\n"),
                    status: if done == lines.len() {
                        ActivityStatus::Done
                    } else {
                        ActivityStatus::Running
                    },
                });
            }
            _ => {}
        }
    }

    fn tool(&mut self, update: &Value) {
        let Some(id) = update["toolCallId"].as_str() else {
            return;
        };
        if update["kind"] == "think" {
            self.tools.remove(id);
            return;
        }
        // ACP sends partial updates, including status-only completions.
        if update["sessionUpdate"] == "tool_call" {
            let name = update["name"].as_str().unwrap_or("插件工具");
            let canvas =
                name == "mcp__gmcanvas__gmcanvas" || update["title"] == "mcp__gmcanvas__gmcanvas";
            let activity = Activity {
                id: format!("acp_tool_{id}"),
                kind: ActivityKind::Tool,
                title: if canvas {
                    let action = crate::canvas_actions::activity_name(&update["rawInput"]);
                    format!("GMCanvas · {action}")
                } else {
                    name.into()
                },
                detail: String::new(),
                status: ActivityStatus::Running,
            };
            self.tools.insert(id.to_owned(), (activity, canvas));
        }
        let Some((tool, canvas)) = self.tools.get_mut(id) else {
            return;
        };
        if let Some(title) = update["title"]
            .as_str()
            .filter(|t| !*canvas && !t.trim().is_empty())
        {
            title.clone_into(&mut tool.title);
        }
        tool.kind = match update["kind"].as_str() {
            Some("execute") => ActivityKind::Command,
            Some("search") => ActivityKind::Search,
            Some("read" | "edit" | "move" | "delete") => ActivityKind::File,
            Some(_) => ActivityKind::Tool,
            None => tool.kind,
        };
        tool.status = match update["status"].as_str() {
            Some("completed") => ActivityStatus::Done,
            Some("failed") => ActivityStatus::Failed,
            Some("pending" | "in_progress") => ActivityStatus::Running,
            _ => tool.status,
        };
        // As in Codex, keep the action and status, never the returned canvas data.
        if *canvas {
            (self.emit)(tool.clone());
            return;
        }
        // Turn::record retains the prior output on status-only updates. Keep only
        // the small tool metadata here, not another copy of every file or command result.
        let mut item = tool.clone();
        if let Some(parts) = update["content"].as_array() {
            item.detail = parts
                .iter()
                .filter_map(|part| match part["type"].as_str()? {
                    "diff" => part["path"].as_str(),
                    "content" => visible_text(&part["content"]),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        if item.detail.is_empty() && update["sessionUpdate"] == "tool_call" {
            if let Some(locations) = update["locations"].as_array() {
                item.detail = locations
                    .iter()
                    .filter_map(|v| v["path"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
            }
        }
        (self.emit)(item);
    }

    async fn write(&mut self, value: Value) -> Result<(), String> {
        let mut bytes = value.to_string().into_bytes();
        bytes.push(b'\n');
        self.input
            .write_all(&bytes)
            .await
            .map_err(|e| format!("写入 ACP 消息失败：{e}"))
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        self.write(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        loop {
            let line = self
                .lines
                .next_line()
                .await
                .map_err(|e| e.to_string())?
                .ok_or("Agent 已关闭 ACP 连接。")?;
            if line.trim().is_empty() {
                continue;
            }
            let msg: Value =
                serde_json::from_str(&line).map_err(|e| format!("无效的 ACP 消息：{e}"))?;
            match msg["method"].as_str() {
                Some("session/update") => self.update(&msg["params"]["update"]),
                Some(other) if !msg["id"].is_null() => {
                    let response = if other == "session/request_permission" {
                        json!({"jsonrpc":"2.0","id":msg["id"],"result":{"outcome":{"outcome":"cancelled"}}})
                    } else {
                        json!({"jsonrpc":"2.0","id":msg["id"],"error":{"code":-32601,"message":"Method not supported"}})
                    };
                    self.write(response).await?;
                }
                None if msg["id"] == id => {
                    if let Some(e) = msg["error"].as_object() {
                        let message = e
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("未知错误");
                        let detail = e
                            .get("data")
                            .and_then(|v| v.as_str().or_else(|| v["message"].as_str()))
                            .unwrap_or("");
                        return Err(format!("ACP {method}：{message} {detail}"));
                    }
                    return Ok(msg["result"].clone());
                }
                _ => {}
            }
        }
    }

    async fn select_harness_model(
        &mut self,
        session: &Value,
        route: HarnessRoute,
        model: &str,
    ) -> Result<Option<Value>, String> {
        let target = &route.select(session, model)?["value"];
        if option(session, "model").is_some_and(|o| o["currentValue"] == *target) {
            return Ok(None);
        }
        let selected = self
            .call(
                "session/set_config_option",
                json!({"sessionId":session["sessionId"],"configId":"model","value":target}),
            )
            .await?;
        if !option(&selected, "model").is_some_and(|o| o["currentValue"] == *target) {
            return Err("DeepSeek Harness 未切换至所选连接，已取消发送。".into());
        }
        Ok(Some(selected))
    }

    async fn prompt(&mut self, req: &Request, server: Option<Value>) -> Result<String, String> {
        let (init, session) = self.open(&req.root, server).await?;
        let prompt = req.prompt();
        let id = session["sessionId"]
            .as_str()
            .ok_or("Agent 未返回 ACP 会话 ID。")?;
        if req.agent == Agent::DeepSeek {
            self.select_harness_model(&session, req.harness, &req.model)
                .await?;
            if !req.effort.is_empty() {
                self.call(
                    "session/set_config_option",
                    json!({"sessionId":id,"configId":"reasoning_effort","value":req.effort}),
                )
                .await?;
            }
        } else if !req.model.is_empty() {
            if let Some(option) = session["configOptions"].as_array().and_then(|options| {
                options
                    .iter()
                    .find(|o| o["category"] == "model" || o["id"] == "model")
            }) {
                self.call(
                    "session/set_config_option",
                    json!({"sessionId":id,"configId":option["id"],"value":req.model}),
                )
                .await?;
            } else {
                self.call(
                    "session/set_model",
                    json!({"sessionId":id,"modelId":req.model}),
                )
                .await?;
            }
        }
        if !prompt.images.is_empty()
            && init["agentCapabilities"]["promptCapabilities"]["image"] != true
        {
            return Err("当前 Agent 连接不支持发送图片。".into());
        }
        let blocks = prompt.blocks(
            "text",
            |data| json!({"type":"image","mimeType":"image/png","data":data}),
        )?;
        let end = self
            .call("session/prompt", json!({"sessionId":id,"prompt":blocks}))
            .await?;
        if req.agent == Agent::DeepSeek {
            self.close(id).await;
        }
        if self.answer.is_empty() {
            return Err(format!(
                "Agent 未返回文字（{}）。",
                end["stopReason"].as_str().unwrap_or("未知原因")
            ));
        }
        Ok(std::mem::take(&mut self.answer))
    }
}

pub(super) async fn catalog(
    mut cmd: Command,
    root: &Path,
    route: HarnessRoute,
) -> Result<Value, String> {
    let mut child = cmd
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("无法启动 DeepSeek Harness：{e}"))?;
    let mut client = Session::new(&mut child, |_| {})?;
    let (_, session) = client.open(root, None).await?;
    let selected = client.select_harness_model(&session, route, "").await;
    if let Some(id) = session["sessionId"].as_str() {
        client.close(id).await;
    }
    drop(client);
    let _ = child.kill().await;
    Ok(selected?.unwrap_or(session))
}

pub(super) async fn reply(
    mut cmd: Command,
    req: &Request,
    server: Option<Value>,
    emit: &dyn Fn(Activity),
) -> Result<String, String> {
    let mut child = cmd.spawn().map_err(|e| format!("无法启动 ACP 插件：{e}"))?;
    let mut stderr = child.stderr.take().ok_or("ACP 错误输出不可用。")?;
    let diagnostics = tokio::spawn(async move {
        let mut tail = Vec::new();
        let mut buf = [0; 1024];
        while let Ok(n) = stderr.read(&mut buf).await {
            if n == 0 {
                break;
            }
            tail.extend_from_slice(&buf[..n]);
            if tail.len() > 1200 {
                tail.drain(..tail.len() - 1200);
            }
        }
        String::from_utf8_lossy(&tail).trim().to_string()
    });
    let mut session = Session::new(&mut child, emit)?;
    let result = session.prompt(req, server).await;
    drop(session);
    let _ = child.kill().await;
    match result {
        Err(e) => {
            let detail = tokio::time::timeout(std::time::Duration::from_millis(250), diagnostics)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            Err(if detail.is_empty() {
                e
            } else {
                format!("{e}\n{detail}")
            })
        }
        ok => ok,
    }
}
