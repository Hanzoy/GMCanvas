use super::{Activity, ActivityKind as Kind, ActivityStatus as Status};
use serde_json::Value;

// Only project public activity fields. In particular, skip reasoning, raw tool
// envelopes, attached binary data and MCP metadata.
pub(super) fn codex(method: &str, params: &Value) -> Option<Activity> {
    let complete = method == "item/completed";
    let (item, ty, id) = match method {
        "item/started" | "item/completed" => {
            let item = &params["item"];
            (item, item["type"].as_str()?, item["id"].as_str()?)
        }
        "item/fileChange/patchUpdated" => (params, "fileChange", params["itemId"].as_str()?),
        "item/mcpToolCall/progress" => {
            return Some(Activity {
                id: params["itemId"].as_str()?.into(),
                kind: Kind::Tool,
                title: String::new(),
                detail: params["message"].as_str()?.into(),
                status: Status::Running,
            });
        }
        "turn/plan/updated" => return plan(params),
        "error" | "warning" | "configWarning" | "deprecationNotice" => {
            let title = match method {
                "error" => params["error"]["message"].as_str()?.to_owned(),
                "warning" => params["message"].as_str()?.to_owned(),
                _ => [params["summary"].as_str()?, text(&params["details"])]
                    .join("\n")
                    .trim_end()
                    .to_owned(),
            };
            return Some(Activity {
                id: format!("gmc_{method}"),
                kind: Kind::Warning,
                title,
                detail: String::new(),
                status: if method == "error" && params["willRetry"] == false {
                    Status::Failed
                } else {
                    Status::Done
                },
            });
        }
        _ => return None,
    };
    let status = match item["status"].as_str() {
        Some("declined" | "cancelled" | "interrupted") => Status::Stopped,
        Some("failed") => Status::Failed,
        _ if item["result"]["isError"] == true => Status::Failed,
        _ if item["exitCode"].as_i64().is_some_and(|n| n != 0) => Status::Failed,
        _ if complete => Status::Done,
        _ => Status::Running,
    };
    let (kind, title, detail) = match ty {
        "commandExecution" => {
            let command = item["command"].as_str()?;
            let output = text(&item["aggregatedOutput"]);
            let detail = match item["exitCode"].as_i64() {
                Some(code) => format!("退出码 {code}\n{output}"),
                None => output.into(),
            };
            (Kind::Command, command.into(), detail)
        }
        "fileChange" => {
            let files = item["changes"].as_array()?;
            let changes: Vec<_> = files
                .iter()
                .map(|file| {
                    let action = match file["kind"]["type"].as_str() {
                        Some("add") => "新增",
                        Some("delete") => "删除",
                        _ => "修改",
                    };
                    format!("{action} {}", text(&file["path"]))
                })
                .collect();
            if changes.len() == 1 {
                (Kind::File, changes[0].clone(), String::new())
            } else {
                (
                    Kind::File,
                    format!("{} 个文件", changes.len()),
                    changes.join("\n"),
                )
            }
        }
        "mcpToolCall" if item["server"] == "gmcanvas" => {
            let action = crate::canvas_actions::activity_name(&item["arguments"]);
            (Kind::Tool, format!("GMCanvas · {action}"), String::new())
        }
        "mcpToolCall" => {
            let name = format!("{} · {}", text(&item["server"]), text(&item["tool"]));
            let mut parts = Vec::new();
            if !item["arguments"].is_null() {
                parts.push(format!("参数\n{}", fields(&item["arguments"])));
            }
            if let Some(error) = item["error"]["message"].as_str() {
                parts.push(error.into());
            }
            let result = &item["result"];
            let content = list(&result["content"])
                .filter_map(crate::agents::activity::visible_text)
                .collect::<Vec<_>>()
                .join("\n");
            if !content.is_empty() {
                parts.push(format!("结果\n{content}"));
            } else if list(&result["content"]).next().is_none()
                && !result["structuredContent"].is_null()
            {
                parts.push(format!("结果\n{}", fields(&result["structuredContent"])));
            }
            (Kind::Tool, name, parts.join("\n\n"))
        }
        "webSearch" => {
            let action = &item["action"];
            let query = [
                &item["query"],
                &action["query"],
                &action["pattern"],
                &action["url"],
            ]
            .into_iter()
            .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
            .unwrap_or("网页搜索");
            let mut details = Vec::new();
            for v in list(&action["queries"]).chain(std::iter::once(&action["url"])) {
                if let Some(s) = v.as_str().filter(|s| *s != query) {
                    details.push(s.into());
                }
            }
            for hit in list(&item["results"]) {
                let entry = format!("{}\n{}", text(&hit["title"]), text(&hit["url"]));
                if !entry.trim().is_empty() {
                    details.push(entry.trim().to_owned());
                }
            }
            (Kind::Search, query.into(), details.join("\n"))
        }
        "plan" if complete => (Kind::Plan, "执行计划".into(), item["text"].as_str()?.into()),
        "collabAgentToolCall" => {
            let title = match item["tool"].as_str()? {
                "spawnAgent" => "启动子代理",
                "sendInput" | "sendMessage" => "向子代理发送消息",
                "resumeAgent" => "恢复子代理",
                "followupTask" => "追加子代理任务",
                "interruptAgent" => "中断子代理",
                "listAgents" => "列出子代理",
                "wait" => "等待子代理",
                "closeAgent" => "关闭子代理",
                other => other,
            };
            let mut lines = Vec::new();
            if let Some(states) = item["agentsStates"].as_object() {
                for (id, state) in states {
                    let label = match text(&state["status"]) {
                        "pendingInit" => "等待启动",
                        "running" => "运行中",
                        "interrupted" => "已中断",
                        "completed" => "已完成",
                        "errored" => "失败",
                        "shutdown" => "已关闭",
                        "notFound" => "未找到",
                        other => other,
                    };
                    lines.push(format!("{id} · {label}"));
                    if let Some(message) = state["message"].as_str() {
                        lines.push(message.to_owned());
                    }
                }
            }
            (Kind::Agent, title.into(), lines.join("\n"))
        }
        "agentMessage" if complete => {
            if matches!(
                item["moderation"]["display"]["mode"].as_str(),
                Some("hide" | "block")
            ) {
                return None;
            }
            let message = item["text"].as_str()?.trim();
            if message.is_empty()
                && !(item["delivery"] == "async"
                    && item["questions"].as_array().is_some_and(|q| !q.is_empty()))
            {
                return None;
            }
            (Kind::Message, message.into(), String::new())
        }
        _ => return None,
    };
    Some(Activity {
        id: id.into(),
        kind,
        title,
        detail,
        status,
    })
}

fn plan(params: &Value) -> Option<Activity> {
    let tasks = params["plan"].as_array()?;
    let mut done = 0;
    let mut steps = Vec::new();
    if let Some(explanation) = params["explanation"].as_str() {
        steps.push(explanation.to_owned());
    }
    for task in tasks {
        let state = match text(&task["status"]) {
            "completed" => {
                done += 1;
                "已完成"
            }
            "inProgress" => "进行中",
            _ => "待处理",
        };
        steps.push(format!("[{state}] {}", text(&task["step"])));
    }
    Some(Activity {
        id: "gmc_plan".into(),
        kind: Kind::Plan,
        title: format!("执行计划 · 已完成 {done}/{}", tasks.len()),
        detail: steps.join("\n"),
        status: if done == tasks.len() {
            Status::Done
        } else {
            Status::Running
        },
    })
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

// Separate fields so that hiding a credential does not hide the entire tool call.
fn fields(value: &Value) -> String {
    match value {
        Value::Object(map) => map
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "_meta" | "blob" | "base64"))
            .map(|(key, value)| format!("{key}: {value}"))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => value.to_string(),
    }
}

pub(crate) fn redact(text: &str) -> String {
    const HIDDEN: &str = "[已隐藏凭据]";
    if text.contains("PRIVATE KEY-----") {
        return HIDDEN.into();
    }
    let mut result = String::new();
    for line in text.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        let sensitive = [
            "authorization:",
            "\"authorization\"",
            "bearer ",
            "api_key",
            "apikey",
            "api-key",
            "access_token",
            "refresh_token",
            "id_token",
            "password",
            "client_secret",
            "cookie:",
            "\"cookie\"",
            "token=",
            "token:",
            "\"token\"",
            "--token ",
            "secret:",
            "secret=",
            "\"secret\"",
            "ghp_",
            "github_pat_",
        ]
        .iter()
        .any(|s| lower.contains(s))
            || lower
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .any(|word| word.starts_with("sk-") && word.len() >= 16);
        if sensitive {
            result.push_str(HIDDEN);
            if line.ends_with('\n') {
                result.push('\n');
            }
        } else {
            result.push_str(line);
        }
    }
    result
}
