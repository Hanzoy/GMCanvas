use super::{progress, read_errors};
use crate::agents::{
    account::{CodexSession, CODEX_READ_TIMEOUT},
    Activity, ActivityKind, ActivityStatus, CodexPermission, CodexScope, CodexThread, CodexUsage,
    ContextUsage, GeneratedImage, InputReply, Message, Progress, Reply, Request, Steer,
    UserInputRequest, UserOption, UserQuestion,
};
use serde_json::{json, Value};
use std::{
    collections::{hash_map::Entry, HashMap, VecDeque},
    path::Path,
    time::Duration,
};
use tokio::{
    process::Command,
    sync::{mpsc, oneshot},
    time::timeout,
};
use uuid::Uuid;

pub(super) async fn reply(
    cmd: Command,
    req: &Request,
    mut stopped: oneshot::Receiver<()>,
    steer: mpsc::UnboundedReceiver<Steer>,
    canvas_tools: bool,
    emit: impl Fn(Progress),
) -> Result<Reply, String> {
    let executable = Path::new(cmd.as_std().get_program()).to_owned();
    let mut cli = CodexSession::spawn(cmd)?;
    let mut stderr = cli.take_stderr().ok_or("无法打开 Codex 错误输出。")?;
    let mut errors = Vec::new();
    let result = {
        let exchange = async {
            // Only bound setup. Tool calls and gaps between notifications can be long.
            let started = tokio::select! { biased;
                _ = &mut stopped => Err("已停止。".into()),
                result = timeout(CODEX_READ_TIMEOUT, start(&mut cli, req, &executable, canvas_tools, &emit)) =>
                    result.unwrap_or_else(|_| Err("启动 Codex 对话超时，请重试。".into())),
            };
            let result = match started {
                Ok((thread, turn, early)) => tokio::select! { biased;
                    _ = stopped => {
                        let params = json!({"threadId": thread, "turnId": turn});
                        let _ = timeout(Duration::from_secs(2), cli.request("turn/interrupt", params)).await;
                        Err("已停止。".into())
                    }
                    reply = run(&mut cli, req, thread, &turn, early, steer, &emit) => reply,
                },
                Err(error) => Err(error),
            };
            cli.shutdown().await;
            result
        };
        tokio::pin!(exchange);
        tokio::select! {
            _ = read_errors(&mut stderr, &mut errors) => exchange.await,
            result = &mut exchange => result,
        }
    };
    result.map_err(|e| {
        if req.previous_thread.is_some()
            && req.thread_id.is_some()
            && (e.contains("invalid_encrypted_content")
                || (e.contains("encrypted content") && e.contains("could not be verified")))
        {
            "当前账号无法使用原会话的加密上下文。点击重试，将用画布记录新建会话。（invalid_encrypted_content）".into()
        } else if e == CodexSession::CLOSED && !errors.is_empty() {
            format!("{e}。\n{}", String::from_utf8_lossy(&errors).trim())
        } else {
            e
        }
    })
}

fn input(message: &Message, audio_input: bool) -> Vec<Value> {
    let mut parts = Vec::new();
    let text = message.text_with_files();
    if !text.is_empty() {
        parts.push(json!({"type":"text", "text":text}));
    }
    for image in &message.images {
        parts.push(json!({"type":"localImage", "path":image}));
    }
    if audio_input {
        for path in &message.files {
            if crate::attachments::codex_audio(path) {
                parts.push(json!({"type":"localAudio", "path":path}));
            }
        }
    }
    parts
}

fn notify(method: &str, params: &Value, thread: Option<Uuid>, emit: &impl Fn(Progress)) {
    if method == "thread/tokenUsage/updated" {
        // "last" is the current footprint. "total" accumulates across model calls.
        let usage = &params["tokenUsage"];
        if let (Some(id), Some(used)) = (thread, usage["last"]["totalTokens"].as_u64()) {
            if params["threadId"].as_str().and_then(|s| s.parse().ok()) == Some(id) {
                let window = usage["modelContextWindow"].as_u64().filter(|&n| n > 0);
                emit(Progress::Context(id, ContextUsage { used, window }));
            }
        }
    } else if let Some(item) = progress::codex(method, params) {
        if item.kind == ActivityKind::Message && params["item"]["delivery"] == "async" {
            let questions = params["item"]["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|q| {
                    Some(UserQuestion {
                        id: String::new(),
                        header: String::new(),
                        question: q["title"].as_str()?.to_owned(),
                        options: q["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|s| s.as_str())
                            .map(|s| UserOption {
                                label: s.to_owned(),
                                description: String::new(),
                            })
                            .collect(),
                        is_other: true,
                        is_secret: false,
                    })
                })
                .collect::<Vec<_>>();
            if !questions.is_empty() {
                emit(Progress::Question(UserInputRequest {
                    id: Value::String(item.id),
                    questions,
                    is_blocking: false,
                    reply: InputReply::Async(item.title),
                }));
            } else if !item.title.is_empty() {
                emit(Progress::Notice(item.title));
            }
        } else {
            emit(Progress::Activity(item));
        }
    }
}

fn compaction(method: &str, params: &Value) -> bool {
    match method {
        "thread/compacted" => true,
        "item/completed" => params["item"]["type"] == "contextCompaction",
        "turn/completed" => params["turn"]["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["type"] == "contextCompaction")),
        _ => false,
    }
}

async fn resume(
    cli: &mut CodexSession,
    req: &Request,
    executable: &Path,
    mut params: Value,
    events: impl Fn(&str, &Value) + Copy,
) -> Result<Option<Uuid>, String> {
    let Some(id) = req.thread_id else {
        return Ok(None);
    };
    params["threadId"] = json!(id);
    params["excludeTurns"] = json!(true);
    let mut response = cli
        .request_with_events("thread/resume", params.clone(), events)
        .await?;
    let mut link = None;
    if response["error"]["message"]
        .as_str()
        .is_some_and(|message| message.contains(&format!("no rollout found for thread id {id}")))
    {
        link = req.link_rollout(executable).await;
        if link.is_some() {
            response = cli
                .request_with_events("thread/resume", params, events)
                .await?;
        }
    }
    if response["result"]["thread"]["id"] == id.to_string() {
        if let Some(link) = &mut link {
            link.resumed = true;
        }
        return Ok(Some(id));
    }
    // Only an explicit resume rejection during handoff can start a new thread.
    // A transport failure or a turn that has already started must never be replayed.
    if req.previous_thread.is_some() && response["error"].is_object() {
        return Ok(None);
    }
    Err(response["error"]["message"]
        .as_str()
        .unwrap_or("Codex 未恢复指定的原生会话。")
        .into())
}

async fn start(
    cli: &mut CodexSession,
    req: &Request,
    executable: &Path,
    canvas_tools: bool,
    emit: &impl Fn(Progress),
) -> Result<(Uuid, String, VecDeque<Value>), String> {
    let canvas_ready = std::cell::Cell::new(None);
    let setup = |method: &str, params: &Value| {
        if method == "mcpServer/startupStatus/updated" && params["name"] == "gmcanvas" {
            canvas_ready.set(match params["status"].as_str() {
                Some("ready") => Some(true),
                Some("failed" | "cancelled") => Some(false),
                _ => None,
            });
        }
        notify(method, params, req.thread_id, emit);
    };
    cli.initialize(setup).await?;
    let mut params = json!({
        "cwd": req.root,
        "approvalPolicy": "never",
        "sandbox": match req.permission {
            CodexPermission::ReadOnly => "read-only",
            CodexPermission::WorkspaceWrite => "workspace-write",
            CodexPermission::FullAccess => "danger-full-access",
        },
    });
    if !req.model.is_empty() {
        params["model"] = json!(req.model);
    }
    if req.provider.is_some() {
        params["modelProvider"] = json!("gmcanvas");
    }
    let resumed = resume(cli, req, executable, params.clone(), setup).await?;
    let (thread, prompt, title) = if let Some(id) = resumed {
        let title = if req.previous_thread.is_some() {
            "已恢复原生会话"
        } else {
            "已继续原生会话"
        };
        (id, req.question.clone(), title)
    } else {
        let summarized = match req.summarized_turns {
            Some(count) => count,
            None => req.legacy_compaction(executable).await.unwrap_or(0),
        };
        let response = cli
            .request_with_events("thread/start", params, setup)
            .await?;
        let id = response["result"]["thread"]["id"]
            .as_str()
            .and_then(|id| id.parse().ok())
            .ok_or_else(|| {
                response["error"]["message"]
                    .as_str()
                    .unwrap_or("Codex 未返回会话 ID，请检查 CLI 版本。")
                    .to_owned()
            })?;
        let title = if summarized > 0 {
            if req.summarized_turns.is_none() {
                emit(Progress::Compacted(summarized));
            }
            "已带入摘要和后续对话"
        } else if req.previous_thread.is_some() {
            "已带入历史问答"
        } else {
            "已创建原生会话"
        };
        (id, req.prompt_with_summary(summarized), title)
    };
    // Codex snapshots tools on the first request. A thread can be ready before
    // its MCP child starts, including when resuming a pre-existing thread.
    if canvas_tools && canvas_ready.get().is_none() {
        let wait = async {
            while canvas_ready.get().is_none() {
                let event = cli.next().await?;
                if let Some(method) = event["method"].as_str() {
                    if !event["id"].is_null() {
                        cli.reject_request(&event).await?;
                    } else {
                        setup(method, &event["params"]);
                    }
                }
            }
            Ok::<_, String>(())
        };
        if let Ok(result) = timeout(Duration::from_secs(4), wait).await {
            result?;
        }
    }
    if canvas_tools && canvas_ready.get() != Some(true) {
        emit(Progress::Notice("画布工具未就绪，本轮对话将继续。".into()));
    }
    emit(Progress::Activity(Activity {
        id: "gmc_session".into(),
        kind: ActivityKind::Session,
        title: title.into(),
        detail: String::new(),
        status: ActivityStatus::Done,
    }));
    let mut params = json!({"threadId": thread, "input": input(&prompt, req.audio_input)});
    if !req.effort.is_empty() {
        params["effort"] = json!(req.effort);
    }
    if let Some(fast) = req.fast {
        // Keep the native thread's speed intact when the node returns to its default.
        params["serviceTierForTurn"] = json!(if fast { "priority" } else { "default" });
    }
    // A server request can race the turn/start response, even with the same
    // numeric id. Replay it with the other events once the turn id is known.
    let id = cli.call("turn/start", params).await?;
    let mut early = VecDeque::new();
    let response = loop {
        let event = cli.next().await?;
        if event["method"].is_null() && event["id"] == id {
            break event;
        }
        early.push_back(event);
    };
    let turn = response["result"]["turn"]["id"].as_str().ok_or_else(|| {
        response["error"]["message"]
            .as_str()
            .unwrap_or("Codex 未返回轮次 ID，请检查 CLI 版本。")
            .to_owned()
    })?;
    Ok((thread, turn.to_owned(), early))
}

fn user_input(
    event: &mut Value,
    thread: &str,
    turn: &str,
    reply: &mpsc::UnboundedSender<Value>,
) -> Option<UserInputRequest> {
    if event["method"] != "item/tool/requestUserInput"
        || event["params"]["threadId"] != thread
        || event["params"]["turnId"] != turn
    {
        return None;
    }
    let questions =
        serde_json::from_value::<Vec<UserQuestion>>(event["params"]["questions"].take()).ok()?;
    if questions.is_empty() {
        return None;
    }
    Some(UserInputRequest {
        id: event["id"].clone(),
        questions,
        is_blocking: event["params"]["isBlocking"].as_bool().unwrap_or(true),
        reply: InputReply::Request(reply.clone()),
    })
}

async fn run(
    cli: &mut CodexSession,
    req: &Request,
    thread: Uuid,
    turn: &str,
    mut early: VecDeque<Value>,
    mut steer: mpsc::UnboundedReceiver<Steer>,
    emit: &impl Fn(Progress),
) -> Result<Reply, String> {
    let thread_id = thread.to_string();
    let mut pending: Option<(u64, Steer)> = None;
    let (reply, mut answers) = mpsc::unbounded_channel::<Value>();
    let mut submitted = HashMap::<Value, bool>::new();
    let mut text = None;
    let mut usage = None;
    let mut failure = None;
    loop {
        // Keep consuming turn events while awaiting a steering acknowledgement.
        let mut event = if let Some(event) = early.pop_front() {
            event
        } else {
            tokio::select! {
                event = cli.next() => event.map_err(|e| failure.take().unwrap_or(e))?,
                Some(answer) = answers.recv() => {
                    if let Some(sent @ false) = submitted.get_mut(&answer["id"]) {
                        *sent = true;
                        cli.send(answer).await?;
                    }
                    continue;
                }
                Some(message) = steer.recv(), if pending.is_none() => {
                    let id = cli.call("turn/steer", json!({
                        "threadId":thread, "expectedTurnId":turn,
                        "input":input(&message.message, req.audio_input)
                    })).await?;
                    pending = Some((id, message));
                    continue;
                }
            }
        };
        if !event["id"].is_null() {
            if event["method"].is_string() {
                if let Some(request) = user_input(&mut event, &thread_id, turn, &reply) {
                    if let Entry::Vacant(entry) = submitted.entry(request.id.clone()) {
                        entry.insert(false);
                        emit(Progress::Question(request));
                    }
                } else {
                    cli.reject_request(&event).await?;
                }
            } else if let Some((_, message)) = pending.take_if(|(id, _)| event["id"] == *id) {
                message.finish(if event["result"]["turnId"] == turn {
                    Ok(())
                } else {
                    Err(event["error"]["message"]
                        .as_str()
                        .unwrap_or("Codex 未接受这条补充消息。")
                        .to_owned())
                });
            }
            continue;
        }
        let Some(method) = event["method"].as_str() else {
            continue;
        };
        let params = &event["params"];
        if params["threadId"]
            .as_str()
            .is_some_and(|id| id != thread_id)
            || params["turnId"].as_str().is_some_and(|id| id != turn)
            || params["turn"]["id"].as_str().is_some_and(|id| id != turn)
        {
            continue;
        }
        notify(method, params, Some(thread), emit);
        if compaction(method, params) {
            // A compaction can split this turn. Preserve its entire question,
            // follow-ups, images and eventual answer when changing accounts.
            emit(Progress::Compacted(req.completed_turns));
        }
        match method {
            "serverRequest/resolved" => {
                let id = &params["requestId"];
                if submitted.remove(id).is_some() {
                    emit(Progress::Resolved(id.clone()));
                }
            }
            "item/completed" => {
                if params["turnId"] == turn
                    && params["threadId"] == thread_id
                    && req.permission != CodexPermission::ReadOnly
                {
                    let item = &params["item"];
                    if item["type"] == "imageGeneration" {
                        if let Some(path) = item["savedPath"].as_str() {
                            emit(Progress::GeneratedImage(GeneratedImage::File(path.into())));
                        } else if let Some(data) = item["result"].as_str().filter(|s| !s.is_empty())
                        {
                            emit(Progress::GeneratedImage(GeneratedImage::Inline(
                                data.to_owned(),
                            )));
                        }
                    } else if item["type"] == "mcpToolCall" && item["result"]["isError"] != true {
                        // MCP image tools can return pixels without creating a local file.
                        for block in item["result"]["content"].as_array().into_iter().flatten() {
                            if block["type"] == "image" {
                                if let Some(data) = block["data"].as_str() {
                                    emit(Progress::GeneratedImage(GeneratedImage::Inline(
                                        data.to_owned(),
                                    )));
                                }
                            }
                        }
                    }
                }
                if let Some(answer) = answer(&params["item"]) {
                    text = Some(answer.to_owned());
                }
            }
            "thread/tokenUsage/updated" => {
                let total = &params["tokenUsage"]["total"];
                if let Some(input_tokens) = total["inputTokens"].as_u64() {
                    usage = Some(CodexUsage {
                        input_tokens,
                        cached_input_tokens: total["cachedInputTokens"].as_u64().unwrap_or(0),
                    });
                }
            }
            "error" if params["willRetry"] == false => {
                failure = params["error"]["message"].as_str().map(str::to_owned);
            }
            "turn/completed" => {
                let completed = &params["turn"];
                if completed["status"] == "interrupted" {
                    return Err("已停止。".into());
                }
                if completed["status"] != "completed" {
                    return Err(completed["error"]["message"]
                        .as_str()
                        .or(failure.as_deref())
                        .unwrap_or("Codex 对话失败。")
                        .into());
                }
                if text.is_none() {
                    text = completed["items"]
                        .as_array()
                        .and_then(|items| items.iter().rev().find_map(answer))
                        .map(str::to_owned);
                }
                break;
            }
            _ => {}
        }
    }
    Ok(Reply {
        text: text.ok_or("Codex 未返回回复正文。")?,
        codex: Some(CodexThread {
            id: thread,
            scope: CodexScope::new(
                req.account_id,
                req.account_home.clone(),
                req.provider.as_ref(),
            ),
            usage,
            context: None,
        }),
    })
}

fn answer(item: &Value) -> Option<&str> {
    if item["type"] != "agentMessage"
        || item["delivery"] == "async"
        || matches!(
            item["phase"].as_str(),
            Some("commentary" | "partial_answer")
        )
        || matches!(
            item["moderation"]["display"]["mode"].as_str(),
            Some("hide" | "block")
        )
    {
        return None;
    }
    item["text"].as_str()
}
