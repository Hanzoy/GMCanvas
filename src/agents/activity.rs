use super::{account, local, Reply, Settings, Turn};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(super) fn visible_text(content: &Value) -> Option<&str> {
    if content["type"] != "text"
        || content["annotations"]["audience"]
            .as_array()
            .is_some_and(|roles| !roles.iter().any(|role| role == "user"))
    {
        return None;
    }
    content["text"].as_str()
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum ActivityKind {
    Session,
    Command,
    File,
    Tool,
    Search,
    Plan,
    Agent,
    Message,
    Notice,
    Warning,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum ActivityStatus {
    Running,
    Done,
    Failed,
    Stopped,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Activity {
    #[serde(skip)]
    pub id: String,
    pub kind: ActivityKind,
    pub title: String,
    pub detail: String,
    pub status: ActivityStatus,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Step {
    pub item: Activity,
    pub start_ms: u64,
    pub duration_ms: Option<u64>,
}

const UNSTABLE: &str = "Under-development features enabled:";

fn unstable_features(message: &str) -> Option<&str> {
    Some(message.strip_prefix(UNSTABLE)?.split('.').next()?.trim())
}

impl Settings {
    // A saved CLI warning may refer to a setting removed since the last run.
    pub fn refresh_codex_warnings(&mut self) {
        let Some(warnings) = self.codex_warnings.get_mut(&None) else {
            return;
        };
        let Some(path) = account::native_codex_home().map(|dir| dir.join("config.toml")) else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(config) = toml::from_str::<toml::Value>(&text) else {
            return;
        };
        let source = format!("user ({})", path.display());
        warnings.retain(|message| {
            if let Some(names) = unstable_features(message) {
                return names.split(',').any(|name| {
                    config
                        .get("features")
                        .and_then(|f| f.get(name.trim()))
                        .and_then(toml::Value::as_bool)
                        == Some(true)
                });
            }
            !message.contains(&source)
                || message.lines().skip(1).any(|line| {
                    if !line.contains(&source) {
                        return true;
                    }
                    let Some(key) = line.split('`').nth(1) else {
                        return true;
                    };
                    key.split('.')
                        .try_fold(&config, |v, part| v.get(part))
                        .is_some()
                })
        });
    }
}

impl Activity {
    pub fn is_config_warning(&self) -> bool {
        self.kind == ActivityKind::Warning
            && self.status == ActivityStatus::Done
            && (self.title.starts_with(UNSTABLE)
                || (self.title.starts_with("Codex is ignoring ")
                    && self.title.contains("unrecognized configuration setting")))
    }

    pub(super) fn prepare(&mut self, key: &str) {
        prepare_text(&mut self.title, key);
        prepare_text(&mut self.detail, key);
    }
}

pub(super) fn prepare_text(text: &mut String, key: &str) {
    if text.is_empty() {
        return;
    }
    if !key.is_empty() {
        *text = text.replace(key, "•••");
    }
    *text = local::redact(text);
    if let Some((end, _)) = text.char_indices().nth(8192) {
        text.truncate(end);
        text.push_str("\n…（已截断）");
    }
}

impl Turn {
    pub fn record(&mut self, mut item: Activity, at_ms: u64) {
        if let Some(step) = self.steps.iter_mut().rev().find(|s| s.item.id == item.id) {
            if item.title.is_empty() {
                item.title = std::mem::take(&mut step.item.title);
                item.kind = step.item.kind;
            }
            if item.detail.is_empty() {
                item.detail = std::mem::take(&mut step.item.detail);
            }
            if step.item.status == ActivityStatus::Running && item.status != ActivityStatus::Running
            {
                step.duration_ms = Some(at_ms.saturating_sub(step.start_ms));
            }
            step.item = item;
        } else {
            self.steps.push(Step {
                item,
                start_ms: at_ms,
                duration_ms: None,
            });
        }
    }

    pub(super) fn finish_steps(&mut self, result: &Result<Reply, String>, elapsed_ms: u64) {
        self.elapsed_ms = Some(elapsed_ms);
        // CLI output can include the final answer as the last public agent message.
        if let (Ok(reply), Some(index)) = (
            result,
            self.steps
                .iter()
                .rposition(|s| s.item.kind == ActivityKind::Message),
        ) {
            let message = self.steps[index].item.title.trim();
            let answer = local::redact(&reply.text);
            if message == answer.trim()
                || message
                    .strip_suffix("\n…（已截断）")
                    .is_some_and(|prefix| answer.trim().starts_with(prefix))
            {
                self.steps.remove(index);
            }
        }
        for step in &mut self.steps {
            if step.item.status == ActivityStatus::Running {
                step.item.status = ActivityStatus::Stopped;
                step.duration_ms = Some(elapsed_ms.saturating_sub(step.start_ms));
            }
        }
    }
}
