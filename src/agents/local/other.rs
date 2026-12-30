use crate::agents::{Activity, ActivityKind as Kind, ActivityStatus as Status};
use serde_json::Value;
use std::collections::HashMap;

fn session(name: &str, model: &Value) -> Activity {
    Activity {
        id: "gmc_session".into(),
        kind: Kind::Session,
        title: format!("{name} 已启动"),
        detail: model.as_str().unwrap_or_default().to_owned(),
        status: Status::Done,
    }
}

fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(crate::agents::activity::visible_text)
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub(super) fn claude(event: &Value, emit: &dyn Fn(Activity)) {
    if event["type"] == "system" && event["subtype"] == "init" {
        emit(session("Claude Code", &event["model"]));
        return;
    }
    let Some(blocks) = event["message"]["content"].as_array() else {
        return;
    };
    for (index, block) in blocks.iter().enumerate() {
        if let Some(item) = claude_block(event, block, index) {
            emit(item);
        }
    }
}

fn claude_block(event: &Value, block: &Value, index: usize) -> Option<Activity> {
    match (event["type"].as_str()?, block["type"].as_str()?) {
        ("assistant", "text") => {
            let id = event["uuid"]
                .as_str()
                .or_else(|| event["message"]["id"].as_str())?;
            Some(Activity {
                id: format!("message:{id}:{index}"),
                kind: Kind::Message,
                title: block["text"].as_str()?.into(),
                detail: String::new(),
                status: Status::Done,
            })
        }
        ("assistant", "tool_use") => {
            let name = block["name"].as_str()?;
            let input = &block["input"];
            let target = match name {
                "Read" => input["file_path"].as_str(),
                "Grep" | "Glob" => input["pattern"].as_str(),
                _ => None,
            };
            Some(Activity {
                id: block["id"].as_str()?.into(),
                kind: Kind::Tool,
                title: target.map_or_else(|| name.to_owned(), |s| format!("{name} · {s}")),
                detail: String::new(),
                status: Status::Running,
            })
        }
        ("user", "tool_result") => Some(Activity {
            id: block["tool_use_id"].as_str()?.into(),
            kind: Kind::Tool,
            title: String::new(),
            detail: result_text(&block["content"]),
            status: if block["is_error"] == true {
                Status::Failed
            } else {
                Status::Done
            },
        }),
        _ => None,
    }
}

pub(super) fn agy(event: &Value, emit: &dyn Fn(Activity), messages: &mut HashMap<String, String>) {
    match event["event"].as_str() {
        Some("init") => {
            emit(session("Antigravity", &event["init"]["model"]));
            return;
        }
        Some("step_update") => {}
        _ => return,
    }
    let step = &event["step_update"];
    let Some(index) = step["step_index"].as_u64() else {
        return;
    };
    let conversation = step["conversation_id"].as_str().unwrap_or_default();
    let id = format!("agy:{conversation}:{index}");
    let mut status = match step["state"].as_str() {
        Some("ACTIVE") => Status::Running,
        Some("DONE") => Status::Done,
        _ => return,
    };
    let (kind, title, detail) = match step["step_type"].as_str() {
        Some("agent_response") => {
            // Antigravity sends deltas, whereas each activity replaces its previous snapshot.
            let text = messages.entry(id.clone()).or_default();
            text.push_str(step["text_delta"].as_str().unwrap_or_default());
            let title = if status == Status::Done {
                messages.remove(&id).unwrap_or_default()
            } else {
                text.clone()
            };
            if title.is_empty() {
                return;
            }
            (Kind::Message, title, String::new())
        }
        _ if step["subagent_info"]["subagents"].is_array() => {
            let agents = step["subagent_info"]["subagents"]
                .as_array()
                .into_iter()
                .flatten();
            let names = agents
                .filter_map(|agent| {
                    agent["role"]
                        .as_str()
                        .or_else(|| agent["type_name"].as_str())
                })
                .collect::<Vec<_>>()
                .join("\n");
            (Kind::Agent, "调用子代理".into(), names)
        }
        Some("tool") => {
            let tool = &step["tool_info"];
            let name = step["tool_name"]
                .as_str()
                .or_else(|| tool["name"].as_str())
                .unwrap_or_default();
            let (kind, title) = match tool["parameters"]["CommandLine"].as_str() {
                Some(cmd) if name == "run_command" => (Kind::Command, cmd),
                _ => (Kind::Tool, name),
            };
            let detail = if tool["error"].is_object() {
                status = Status::Failed;
                tool["error"]["message"]
                    .as_str()
                    .unwrap_or("工具调用失败")
                    .to_owned()
            } else {
                result_text(&tool["output"])
            };
            (kind, title.to_owned(), detail)
        }
        _ => return,
    };
    emit(Activity {
        id,
        kind,
        title,
        detail,
        status,
    });
}
