use super::{
    models::Catalog, Activity, ActivityKind, ActivityStatus, Message, Progress, Protocol, Provider,
    Request,
};
use crate::canvas_actions;
use reqwest::{Client, RequestBuilder, Url};
use serde_json::{json, Value};
use std::{collections::HashSet, time::Duration};

pub(super) fn anthropic_base(base: &str) -> &str {
    base.trim_end_matches('/')
        .trim_end_matches("/v1/messages")
        .trim_end_matches("/v1")
}

fn base_and_suffix(p: &Provider) -> (&str, &'static str) {
    let base = p.base_url.trim_end_matches('/');
    let suffix = match p.protocol {
        Protocol::ChatCompletions => "/chat/completions",
        Protocol::Responses => "/responses",
        Protocol::Anthropic => "/v1/messages",
    };
    let base = if p.protocol == Protocol::Anthropic {
        anthropic_base(base)
    } else {
        base.trim_end_matches(suffix)
    };
    (base, suffix)
}

fn authenticated(mut request: RequestBuilder, p: &Provider, key: &str) -> RequestBuilder {
    if p.protocol == Protocol::Anthropic {
        request = request.header("anthropic-version", "2023-06-01");
        if !key.is_empty() {
            request = request.header("x-api-key", key);
        }
    } else if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    request
}

pub(super) async fn models(p: Provider, key: Option<String>) -> Result<Catalog, String> {
    let (base, _) = base_and_suffix(&p);
    let suffix = if p.protocol == Protocol::Anthropic {
        "/v1/models"
    } else {
        "/models"
    };
    let url = Url::parse(&format!("{base}{suffix}")).map_err(|_| "服务商地址无效。")?;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let key = match key {
        Some(key) => key,
        None => p.key()?,
    };
    let reply = authenticated(client.get(url), &p, &key)
        .send()
        .await
        .map_err(|_| "连接服务商失败，请检查地址或网络。")?;
    if !reply.status().is_success() {
        return Err(format!(
            "服务商未返回模型列表（{}）。",
            reply.status().as_u16()
        ));
    }
    let payload: Value = reply
        .json()
        .await
        .map_err(|_| "无法解析服务商的模型列表。")?;
    let choices = payload["data"]
        .as_array()
        .ok_or("服务商未提供模型列表。")?
        .iter()
        .filter_map(|row| {
            let id = row["id"].as_str()?;
            Some((
                id.to_owned(),
                row["display_name"].as_str().unwrap_or(id).to_owned(),
            ))
        })
        .collect();
    Ok(Catalog::from_choices(choices))
}

pub(super) fn content(message: &Message, protocol: Protocol) -> Result<Value, String> {
    if message.images.is_empty() {
        return Ok(Value::String(message.text.clone()));
    }
    let blocks = match protocol {
        Protocol::ChatCompletions => message.blocks("text", |data| {
            json!({"type":"image_url","image_url":{"url":format!("data:image/png;base64,{data}")}})
        }),
        Protocol::Responses => message.blocks("input_text", |data| {
            json!({"type":"input_image","image_url":format!("data:image/png;base64,{data}")})
        }),
        Protocol::Anthropic => message.blocks("text", |data| {
            json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":data}})
        }),
    }?;
    Ok(Value::Array(blocks))
}

fn tools(protocol: Protocol) -> Value {
    let context = json!({
        "name":"get_canvas_context",
        "description":"读取当前 GMCanvas 项目的名称、目录与画布缩放。",
        "inputSchema":{"type":"object","properties":{},"additionalProperties":false}
    });
    let tools = [context, canvas_actions::tool()].map(|spec| {
        let name = &spec["name"];
        let description = &spec["description"];
        let schema = &spec["inputSchema"];
        match protocol {
            Protocol::ChatCompletions => {
                json!({"type":"function","function":{"name":name,"description":description,"parameters":schema}})
            }
            Protocol::Responses => {
                json!({"type":"function","name":name,"description":description,"parameters":schema,"strict":false})
            }
            Protocol::Anthropic => {
                json!({"name":name,"description":description,"input_schema":schema})
            }
        }
    });
    Value::Array(tools.into())
}

pub(super) async fn reply(
    req: &Request,
    key: &str,
    emit: &impl Fn(Progress),
) -> Result<String, String> {
    let p = req.provider.as_ref().ok_or("请选择服务商。")?;
    let (base, suffix) = base_and_suffix(p);
    let endpoint =
        Url::parse(&format!("{base}{suffix}")).map_err(|e| format!("API 地址无效：{e}"))?;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|e| e.to_string())?;
    let mut messages = Vec::new();
    for (question, answer) in &req.history {
        messages.push(json!({"role":"user","content":content(question, p.protocol)?}));
        messages.push(json!({"role":"assistant","content":answer}));
    }
    messages.push(json!({"role":"user","content":content(&req.question, p.protocol)?}));
    let instructions = req.instructions();
    if p.protocol == Protocol::ChatCompletions {
        messages.insert(0, json!({"role":"system","content":instructions}));
    }
    let mut tools = Some(tools(p.protocol));
    let mut calls = HashSet::new();
    // Reserve the last request for the answer, without accepting more side effects.
    for round in 0..=4 {
        let mut body = match p.protocol {
            Protocol::ChatCompletions => json!({"model":req.model,"messages":messages}),
            Protocol::Responses => {
                json!({"model":req.model,"instructions":instructions,"input":messages,"store":false,"include":["reasoning.encrypted_content"]})
            }
            Protocol::Anthropic => {
                json!({"model":req.model,"system":instructions,"messages":messages,"max_tokens":4096})
            }
        };
        let offered = tools.as_ref().filter(|_| round < 4);
        if let Some(specs) = offered {
            body["tools"] = specs.clone();
        }
        let post = authenticated(client.post(endpoint.clone()).json(&body), p, key);
        let response = post
            .send()
            .await
            .map_err(|e| format!("无法连接 {}：{}", p.name, e.without_url()))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|e| format!("读取回复失败：{}", e.without_url()))?;
        if !status.is_success() {
            let payload: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            let detail = payload["error"]["message"]
                .as_str()
                .or(payload["error"].as_str())
                .or(payload["message"].as_str())
                .unwrap_or("请检查协议、地址、模型及 API Key。");
            let lower = detail.to_lowercase();
            if offered.is_some()
                && calls.is_empty()
                && (status.as_u16() == 400 || status.as_u16() == 422)
                && lower.contains("tool")
                && [
                    "unsupported",
                    "not supported",
                    "does not support",
                    "not allowed",
                    "unknown parameter",
                ]
                .iter()
                .any(|s| lower.contains(s))
            {
                tools = None;
                continue;
            }
            return Err(format!("{} 返回 HTTP {status}\n{detail}", p.name));
        }
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("服务商未返回有效的 JSON：{e}"))?;
        if let Some(error) = value["error"]["message"].as_str() {
            return Err(error.into());
        }
        if p.protocol == Protocol::Responses {
            for item in value["output"].as_array().into_iter().flatten() {
                if item["type"] == "image_generation_call" {
                    if let Some(data) = item["result"].as_str().filter(|s| !s.is_empty()) {
                        emit(Progress::GeneratedImage(super::GeneratedImage::Inline(
                            data.to_owned(),
                        )));
                    }
                }
            }
        }
        let tool_result = async |id: &Value, function: &Value| -> Result<String, String> {
            if offered.is_none() {
                return Err("模型未返回正文，已停止调用画布工具。".into());
            }
            let id = id
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("工具调用缺少 ID。")?;
            if !calls.insert(id.to_owned()) {
                return Err("模型重复发送了同一个工具调用，已停止执行。".into());
            }
            let (title, result) = match function["name"].as_str() {
                Some("get_canvas_context") => {
                    ("get_canvas_context".to_owned(), Ok(req.context.clone()))
                }
                Some("gmcanvas") => {
                    let input = function.get("arguments").unwrap_or(&function["input"]);
                    let args = match input.as_str() {
                        Some(raw) => serde_json::from_str(raw).unwrap_or(Value::Null),
                        None => input.clone(),
                    };
                    let title = canvas_actions::activity_name(&args).to_owned();
                    let result = canvas_actions::call(args, emit).await;
                    (title, result)
                }
                _ => ("未知工具".to_owned(), Err("Unknown tool".into())),
            };
            emit(Progress::Activity(Activity {
                id: format!("api_{}", calls.len()),
                kind: ActivityKind::Tool,
                title,
                detail: String::new(),
                status: if result.is_ok() {
                    ActivityStatus::Done
                } else {
                    ActivityStatus::Failed
                },
            }));
            Ok(result
                .unwrap_or_else(|error| json!({"error":error}))
                .to_string())
        };
        if let Some(text) = read_reply(p.protocol, &value, tool_result, &mut messages).await? {
            return Ok(text);
        }
    }
    Err("模型多次调用画布工具，仍未返回回复。".into())
}

fn blocks_text(blocks: &Value) -> String {
    blocks
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["text"].as_str().or(v["refusal"].as_str()))
        .collect::<Vec<_>>()
        .join("\n")
}

async fn read_reply(
    protocol: Protocol,
    value: &Value,
    mut tool_result: impl AsyncFnMut(&Value, &Value) -> Result<String, String>,
    messages: &mut Vec<Value>,
) -> Result<Option<String>, String> {
    let text = match protocol {
        Protocol::ChatCompletions => {
            let msg = &value["choices"][0]["message"];
            if let Some(calls) = msg["tool_calls"].as_array().filter(|c| !c.is_empty()) {
                messages.push(msg.clone());
                for call in calls {
                    let output = tool_result(&call["id"], &call["function"]).await?;
                    messages
                        .push(json!({"role":"tool","tool_call_id":call["id"],"content":output}));
                }
                return Ok(None);
            }
            msg["content"]
                .as_str()
                .or(msg["refusal"].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| blocks_text(&msg["content"]))
        }
        Protocol::Responses => {
            let items = value["output"]
                .as_array()
                .ok_or("Responses 接口未返回 output。")?;
            let calls: Vec<_> = items
                .iter()
                .filter(|i| i["type"] == "function_call")
                .collect();
            if !calls.is_empty() {
                messages.extend(items.iter().cloned());
                for call in calls {
                    let output = tool_result(&call["call_id"], call).await?;
                    messages.push(json!({"type":"function_call_output","call_id":call["call_id"],"output":output}));
                }
                return Ok(None);
            }
            items
                .iter()
                .filter(|i| i["type"] == "message")
                .map(|i| blocks_text(&i["content"]))
                .collect::<Vec<_>>()
                .join("\n")
        }
        Protocol::Anthropic => {
            let blocks = value["content"]
                .as_array()
                .ok_or("Messages 接口未返回 content。")?;
            let mut results = Vec::new();
            for call in blocks.iter().filter(|b| b["type"] == "tool_use") {
                let output = tool_result(&call["id"], call).await?;
                results
                    .push(json!({"type":"tool_result","tool_use_id":call["id"],"content":output}));
            }
            if !results.is_empty() {
                messages.push(json!({"role":"assistant","content":blocks}));
                messages.push(json!({"role":"user","content":results}));
                return Ok(None);
            }
            blocks_text(&value["content"])
        }
    };
    Ok(Some(text))
}
