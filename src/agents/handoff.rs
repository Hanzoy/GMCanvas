use super::{account, Agent, Message, Request};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

// Remove only a link we just created, and only while the original still
// names the same file. A successful resume keeps the link for later turns.
pub(super) struct PendingLink {
    source: PathBuf,
    destination: PathBuf,
    pub(super) resumed: bool,
}

impl Drop for PendingLink {
    fn drop(&mut self) {
        if !self.resumed
            && same_file::is_same_file(&self.source, &self.destination).unwrap_or(false)
        {
            let _ = fs::remove_file(&self.destination);
        }
    }
}

// Native compactions are opaque. Build the portable digest only from the
// visible transcript, keeping the original request and the most recent work.
pub(super) fn summary(turns: &[(Message, String)]) -> String {
    fn excerpt(text: &str, limit: usize) -> String {
        let text = text.trim();
        let tail = limit / 3;
        let mut chars = text.char_indices();
        match (chars.nth(limit - tail), chars.nth_back(tail - 1)) {
            (Some((head, _)), Some((last, _))) => format!("{}…{}", &text[..head], &text[last..]),
            _ => text.to_owned(),
        }
    }

    let mut lines = Vec::new();
    let mut remaining = 8_000usize;
    for (i, (question, answer)) in turns.iter().enumerate().rev() {
        // Shorten excerpts in long conversations before dropping older turns.
        let budget = (remaining / (i + 1)).clamp(96, 660);
        let mut user = excerpt(&question.text, budget * 3 / 8);
        if !question.images.is_empty() {
            user.push_str(&format!("（{} 张图）", question.images.len()));
        }
        if !question.files.is_empty() {
            user.push_str(&format!("（{} 个文件）", question.files.len()));
        }
        let line = format!(
            "用户：{user}\n回复：{}",
            excerpt(answer, budget * 5 / 8 - 20)
        );
        let length = line.chars().count();
        if length > remaining {
            if i > 0 {
                lines.push("…".into());
            }
            lines.push(format!("最初需求：{}", excerpt(&turns[0].0.text, 480)));
            break;
        }
        remaining -= length;
        lines.push(line);
    }
    lines.reverse();
    lines.join("\n")
}

impl Request {
    // Paginated sessions are resolved by ID inside the active CODEX_HOME.
    // Expose just this rollout there, without moving auth or sharing either database.
    pub(super) async fn link_rollout(&self, executable: &Path) -> Option<PendingLink> {
        let (id, Some(home)) = self.previous_thread.as_ref()? else {
            return None;
        };
        let target = self
            .account_home
            .clone()
            .or_else(account::native_codex_home)?;
        if *home == target || !home.is_dir() {
            return None;
        }
        let cmd = account::probe_command(executable, &Agent::Codex, Some(home));
        let read = account::codex_request(
            cmd,
            "thread/read",
            json!({
                "threadId": id, "includeTurns": false,
            }),
        );
        let response = tokio::time::timeout(Duration::from_secs(5), read)
            .await
            .ok()?
            .ok()?;
        let thread = &response["result"]["thread"];
        let source = Path::new(thread["path"].as_str()?).canonicalize().ok()?;
        let relative = source
            .strip_prefix(home.join("sessions").canonicalize().ok()?)
            .ok()?;
        if thread["id"] != id.to_string()
            || !relative
                .file_name()?
                .to_str()?
                .ends_with(&format!("-{id}.jsonl"))
        {
            return None;
        }
        let destination = target.join("sessions").join(relative);
        let parent = destination.parent()?;
        fs::create_dir_all(parent).ok()?;
        if !parent
            .canonicalize()
            .ok()?
            .starts_with(target.canonicalize().ok()?)
        {
            return None;
        }
        fs::hard_link(&source, &destination).ok()?;
        Some(PendingLink {
            source,
            destination,
            resumed: false,
        })
    }

    pub(super) async fn legacy_compaction(&self, executable: &Path) -> Option<usize> {
        let (id, Some(home)) = self.previous_thread.as_ref()? else {
            return None;
        };
        // Only pre-upgrade nodes need a lookup, and only on their first switch.
        // Read the original thread without resuming it or starting a model turn.
        let lookup = async {
            if !home.is_dir() {
                return None;
            }
            let cmd = account::probe_command(executable, &Agent::Codex, Some(home));
            let mut cli = account::CodexSession::start(cmd).await.ok()?;
            let mut cursor = None::<String>;
            let mut recent = 0;
            while recent < self.history.len() {
                let page = cli
                    .request(
                        "thread/turns/list",
                        json!({
                            "threadId": id, "sortDirection": "desc",
                            "itemsView": "full", "limit": 8, "cursor": cursor,
                        }),
                    )
                    .await
                    .ok()?;
                let result = &page["result"];
                for turn in result["data"].as_array()? {
                    if turn["status"] != "completed" {
                        continue;
                    }
                    recent += 1;
                    if turn["items"]
                        .as_array()?
                        .iter()
                        .any(|item| item["type"] == "contextCompaction")
                    {
                        return self.history.len().checked_sub(recent);
                    }
                }
                cursor = Some(result["nextCursor"].as_str()?.to_owned());
            }
            None
        };
        tokio::time::timeout(Duration::from_secs(5), lookup)
            .await
            .ok()
            .flatten()
    }
}
