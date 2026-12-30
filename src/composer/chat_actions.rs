use super::{menus::Connection, Agent, Conversation, Message, Node, SendMessage, Settings};
use crate::{
    agents::{redact, CodexPermission, HarnessRoute},
    attachments,
    canvas_actions::Action,
};
use eframe::egui::{TextBuffer, Ui};
use serde_json::{json, Value};
use std::path::Path;

// Keep credentials, attachment paths, session IDs and tool activity out of model replies.
fn message(m: &Message) -> Value {
    json!({"text": redact(&m.text), "images": m.images.len(), "files": m.files.len()})
}

impl Connection<'_> {
    // Only the local approval dialog should display the actual destination.
    pub(super) fn destination(&self) -> String {
        match self {
            Self::ClaudeLocal => "Claude Code 本机登录账号".into(),
            Self::Harness(HarnessRoute::Account) => "DeepSeek 登录账号".into(),
            Self::Harness(HarnessRoute::ApiKey) => "本机 API Key".into(),
            Self::Account(p) => p.name.clone(),
            Self::Api(p) => match reqwest::Url::parse(&p.base_url) {
                Ok(url) => format!("{} · {}", p.name, url.origin().ascii_serialization()),
                Err(_) => p.name.clone(),
            },
        }
    }

    pub(super) fn summary(&self) -> Value {
        let (name, fallback) = match self {
            Self::Harness(_) | Self::ClaudeLocal => {
                return json!({"id":self.id(), "name":self.destination()})
            }
            Self::Account(p) => (&p.name, "登录账号"),
            Self::Api(p) => (&p.name, "API 账号"),
        };
        // Older profiles may use the email or API host as their default name.
        let label = if name.contains(['@', '.', '/', ':']) || name.trim().is_empty() {
            fallback.to_owned()
        } else {
            redact(name)
        };
        json!({"id":self.id(), "name":label})
    }
}

impl crate::agent_settings::State {
    pub(super) fn account_summaries(
        &mut self,
        ctx: &eframe::egui::Context,
        settings: &Settings,
        agent: &Agent,
        with_quota: bool,
    ) -> Vec<Value> {
        let mut entries = Vec::new();
        if *agent == Agent::Antigravity && with_quota {
            let mut row = json!({"id":null, "name":"本机 CLI"});
            if let Some(q) = self.account_panel("agy").cached_quota(None) {
                row["quota"] = json!(q);
            }
            entries.push(row);
        }
        for c in settings.connections(agent) {
            let id = match c {
                Connection::Account(p) => Some(p.id),
                Connection::ClaudeLocal | Connection::Harness(_) => None,
                Connection::Api(_) => {
                    entries.push(c.summary());
                    continue;
                }
            };
            if *agent == Agent::DeepSeek {
                if matches!(c, Connection::Harness(HarnessRoute::ApiKey)) {
                    continue;
                }
                let login = self.harness_account(ctx, settings, id);
                // The name of an isolated login can be its real profile nickname.
                entries
                    .push(json!({"id":c.id(), "name":"DeepSeek 登录账号", "status":login.status}));
                if id.is_none() && login.has_key {
                    entries.push(Connection::Harness(HarnessRoute::ApiKey).summary());
                }
            } else {
                let mut row = c.summary();
                if with_quota {
                    if let Some(q) = self.account_panel(&agent.id()).cached_quota(id) {
                        row["quota"] = json!(q);
                    }
                }
                entries.push(row);
            }
        }
        entries
    }
}

impl Conversation {
    pub(super) fn connection_id(&self, settings: &Settings) -> Option<String> {
        if let Some(id) = &self.provider {
            return Some(format!("provider:{id}"));
        }
        if let Some(id) = self.account_id {
            return Some(format!("account:{id}"));
        }
        match self.agent {
            Agent::DeepSeek => Some(Connection::Harness(self.harness_route()).id()),
            Agent::Claude => Some(Connection::ClaudeLocal.id()),
            Agent::Codex => self.profiles(settings).1.map(|id| format!("account:{id}")),
            _ => None,
        }
    }

    fn connections<'a: 'b, 'b>(
        &'b self,
        settings: &'a Settings,
    ) -> impl Iterator<Item = Connection<'a>> + 'b {
        settings.connections(&self.agent)
    }
}

impl Node {
    pub(super) fn chat_connections(
        &self,
        ui: &Ui,
        settings: &Settings,
        settings_ui: &mut crate::agent_settings::State,
    ) -> Value {
        let connections =
            settings_ui.account_summaries(ui.ctx(), settings, &self.chat.agent, false);
        json!({"connection":self.chat.connection_id(settings), "connections":connections})
    }

    // Confirm the same message that start_turn will submit, including earlier guidance.
    pub(super) fn outgoing_message(&self, source: &SendMessage) -> Result<Message, String> {
        if self.is_running() && !matches!(source, SendMessage::Draft) {
            return Err("请等待当前回复结束。".into());
        }
        let question = match source {
            SendMessage::Draft => self.chat.draft.trimmed(),
            SendMessage::Retry => self
                .chat
                .turns
                .last()
                .filter(|turn| turn.answer.is_none())
                .ok_or("没有可重试的回复。")?
                .full_question(),
            SendMessage::Queued => self.queue.first().ok_or("没有待发送消息。")?.trimmed(),
        };
        if question.is_empty() {
            return Err("消息为空。".into());
        }
        Ok(question)
    }

    pub(super) fn chat_confirmation(
        &self,
        action: &Action,
        source_permission: CodexPermission,
        settings: &Settings,
    ) -> Result<String, String> {
        use CodexPermission::{FullAccess, ReadOnly, WorkspaceWrite};
        let chat = &self.chat;
        let title = if self.name.is_empty() {
            self.runtime.auto_title.as_deref().unwrap_or("新会话")
        } else {
            &self.name
        };
        let mut detail = format!("目标会话  {} · {title}", settings.name(&chat.agent));
        let destination = |id: &str| {
            chat.connections(settings)
                .find(|c| c.id() == id)
                .map_or_else(|| "连接不可用".into(), |c| c.destination())
        };
        let (source, label) = match action {
            Action::ChatSend { .. } => (
                SendMessage::Draft,
                if self.is_running() {
                    "追加引导"
                } else {
                    "发送草稿"
                },
            ),
            Action::ChatRetry { .. } => (SendMessage::Retry, "重试消息"),
            Action::ChatQueue { index, mode, .. } if mode == "send" => {
                if *index != 0 {
                    return Err("仅可发送队首消息。".into());
                }
                (SendMessage::Queued, "发送队首消息")
            }
            Action::ChatQueue { index, .. } => {
                let queued = self.queue[..self.unsent_count()]
                    .get(*index)
                    .ok_or("该消息不在待发送队列中。")?;
                return Ok(format!(
                    "{detail}\n队列中的消息（{} 个附件）\n{}",
                    queued.images.len() + queued.files.len(),
                    queued.text
                ));
            }
            Action::ChatOptions {
                connection: Some(id),
                ..
            } => {
                return Ok(format!("{detail}\n切换到  {}", destination(id)));
            }
            Action::ChatDraft {
                text, index, paths, ..
            } => {
                if (text.is_some() && index.is_none() && !chat.draft.text.is_empty())
                    || (paths.is_some() && chat.draft.has_attachments())
                {
                    detail.push_str("\n将覆盖已有的未发送内容。");
                }
                return Ok(detail);
            }
            _ => return Ok(detail),
        };
        // A live turn keeps its launch permissions even if the CLI account changes.
        let permission = self
            .runtime
            .job
            .as_ref()
            .map_or_else(|| chat.permission(settings), |job| job.permission);
        let (required, access) = match chat.agent {
            Agent::Codex | Agent::DeepSeek => (permission, permission.label()),
            Agent::Api => (ReadOnly, "直连 API"),
            Agent::Claude | Agent::Antigravity => (ReadOnly, "只读工具"),
            Agent::Plugin(_) => (FullAccess, "由外部插件控制"),
        };
        if matches!(
            (source_permission, required),
            (ReadOnly, WorkspaceWrite | FullAccess) | (WorkspaceWrite, FullAccess)
        ) {
            return Err("不能向权限更高的会话代发消息，请用户在目标会话中发送。".into());
        }
        let question = self.outgoing_message(&source)?;
        let connection = chat
            .connection_id(settings)
            .as_deref()
            .map_or_else(|| "本机默认连接".into(), destination);
        Ok(format!(
            "{detail}\n目标连接  {connection} · {access}\n可能一并发送目标会话的历史记录。\n{label}（{} 张图片，{} 个文件）\n{}",
            question.images.len(),
            question.files.len(),
            question.text
        ))
    }

    pub(super) fn chat_action(
        &mut self,
        op: Action,
        ui: &Ui,
        root: &Path,
        settings: &Settings,
        zoom: f64,
    ) -> Result<Value, String> {
        match op {
            Action::ChatRead { index, .. } => {
                let chat = &self.chat;
                let turns = chat.turns.len();
                let turn = if let Some(i) = index.or_else(|| turns.checked_sub(1)) {
                    let t = chat.turns.get(i).ok_or("指定轮次不存在。")?;
                    json!({
                        "index":i, "question":message(&t.question),
                        "guidance":t.guidance.iter().map(message).collect::<Vec<_>>(),
                        "answer":t.answer.as_deref().map(redact),
                        "failed":t.error.is_some()
                    })
                } else {
                    Value::Null
                };
                return Ok(json!({
                    "id":self.id, "agent":chat.agent.id(), "running":self.is_running(),
                    "turns":turns, "turn":turn, "draft":message(&chat.draft),
                    "queued":self.unsent_count(), "connection":chat.connection_id(settings),
                    "model":redact(&chat.model), "effort":redact(&chat.effort), "fast":chat.fast
                }));
            }
            Action::ChatDraft {
                text, index, paths, ..
            } => {
                if index.is_some() && text.is_none() {
                    return Err("指定插入位置时请提供 text。".into());
                }
                if text.is_none() && paths.is_none() {
                    return Err("请提供 text 或 paths。".into());
                }
                // Import first so a failed attachment leaves the entire draft untouched.
                if let Some(paths) = paths {
                    let paths = attachments::import_files(paths)?;
                    self.chat.draft.images.clear();
                    self.chat.draft.files.clear();
                    self.attach_paths(paths);
                }
                if let Some(text) = text {
                    if let Some(index) = index {
                        self.chat.draft.text.insert_text(&text, index);
                    } else {
                        self.chat.draft.text = text;
                        self.chat.draft.in_reply_to = None;
                    }
                }
                self.runtime.draft_height = 0.0;
                self.runtime.notice.clear();
            }
            Action::ChatOptions {
                model,
                effort,
                fast,
                connection,
                ..
            } => {
                if self.is_running() && connection.is_some() {
                    return Err("回复结束后才可切换连接。".into());
                }
                let chat = &mut self.chat;
                let picked = connection
                    .map(|id| {
                        chat.connections(settings)
                            .find(|c| c.id() == id)
                            .ok_or("当前会话没有此连接。")
                    })
                    .transpose()?;
                let api = picked
                    .as_ref()
                    .map_or(chat.provider.is_some(), |c| matches!(c, Connection::Api(_)));
                if chat.agent == Agent::DeepSeek {
                    if fast.is_some() {
                        return Err("DeepSeek Harness 不提供 Codex Fast 开关。".into());
                    }
                } else if (effort.is_some() || fast.is_some())
                    && (chat.agent != Agent::Codex || api)
                {
                    return Err("当前连接不支持思考档位或 Fast。".into());
                }
                if let Some(picked) = picked {
                    // An automated account change cannot grant write access or carry over Full Access.
                    let permission = match chat.permission(settings) {
                        CodexPermission::ReadOnly => CodexPermission::ReadOnly,
                        _ => CodexPermission::WorkspaceWrite,
                    };
                    chat.select_connection(settings, picked, permission);
                }
                if let Some(model) = model {
                    chat.select_model(model.trim().to_owned());
                }
                if let Some(effort) = effort {
                    chat.effort = effort.trim().to_owned();
                }
                if fast.is_some() {
                    chat.fast = fast;
                }
                self.runtime.notice.clear();
            }
            Action::ChatStop { .. } => self.stop_turn()?,
            Action::ChatSend { .. } => {
                self.start_turn(SendMessage::Draft, settings, root, zoom, ui.ctx())?
            }
            Action::ChatRetry { .. } => {
                self.start_turn(SendMessage::Retry, settings, root, zoom, ui.ctx())?
            }
            Action::ChatQueue { index, mode, .. } => match mode.as_str() {
                "edit" | "remove" => self.take_queued(index, mode == "edit")?,
                "send" if index == 0 => {
                    self.start_turn(SendMessage::Queued, settings, root, zoom, ui.ctx())?
                }
                "send" => return Err("仅可发送队首消息。".into()),
                _ => return Err("mode 应为 edit、remove 或 send。".into()),
            },
            _ => return Err("该操作不适用于会话。".into()),
        }
        ui.ctx().request_repaint();
        Ok(json!({"id":self.id, "running":self.is_running(), "queued":self.unsent_count()}))
    }
}
