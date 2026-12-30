use super::{Job, Provider};
use eframe::egui::Context;
use reqwest::{redirect::Policy, Client, Url};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

pub(super) mod deepseek;
mod relay;

#[derive(Clone, Default, Deserialize, Serialize, PartialEq)]
pub(crate) struct Balance {
    pub currency: String,
    pub remaining: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bonus: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_spent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub key_limit: bool,
}

#[derive(Clone, Default, Serialize)]
#[serde(tag = "status", content = "balances", rename_all = "snake_case")]
pub(crate) enum Report {
    #[default]
    Loading,
    Unsupported,
    Failed,
    Ready(Vec<Balance>),
}

impl Report {
    pub fn from_rows(rows: Option<Vec<Balance>>) -> Self {
        match rows {
            None => Self::Failed,
            Some(rows) if rows.is_empty() => Self::Unsupported,
            Some(rows) => Self::Ready(rows),
        }
    }
}

// The same saved API connection can appear under several agents and projects.
// Keep its balance in memory only, and never include the credential in the key.
#[derive(Default)]
pub(crate) struct Cache {
    entries: HashMap<String, Entry>,
}

#[derive(Default)]
struct Entry {
    report: Report,
    job: Option<Job<Vec<Balance>>>,
    due: Option<Instant>,
}

impl Cache {
    pub fn forget(&mut self, id: &str) {
        self.entries.remove(id);
    }

    pub fn refresh(&mut self, id: Option<&str>) {
        for (key, entry) in &mut self.entries {
            if id.is_none_or(|id| key == id) && entry.job.is_none() {
                entry.due = None;
                entry.report = Report::Loading;
            }
        }
    }

    pub fn read(&mut self, ctx: &Context, provider: &Provider) -> Report {
        if !provider.has_key || provider.base_url == provider.protocol.official_base() {
            return Report::Unsupported;
        }
        let entry = self.entries.entry(provider.id.clone()).or_default();
        let now = Instant::now();
        if let Some(result) = Job::take_result(&mut entry.job) {
            entry.report = Report::from_rows(result.ok());
            entry.due = Some(
                now + Duration::from_secs(match entry.report {
                    Report::Failed => 60,
                    _ => 300,
                }),
            );
        }
        if entry.job.is_none() {
            if let Some(at) = entry.due.filter(|&at| at > now) {
                ctx.request_repaint_after(at - now);
            } else {
                entry.job = Job::spawn(query(provider.clone()), ctx.clone()).ok();
                if entry.job.is_none() {
                    entry.report = Report::Failed;
                    entry.due = Some(now + Duration::from_secs(60));
                }
            }
        }
        entry.report.clone()
    }
}

async fn query(provider: Provider) -> Result<Vec<Balance>, String> {
    let base = Url::parse(&provider.base_url).map_err(|_| "余额查询地址无效")?;
    let loopback = matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !(base.scheme() == "https" || base.scheme() == "http" && loopback)
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
        || matches!(
            base.host_str(),
            Some("api.openai.com" | "api.anthropic.com")
        )
    {
        return Ok(Vec::new());
    }
    let client = Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| "余额查询不可用")?;
    let key = provider.key()?;
    if key.is_empty() {
        return Ok(Vec::new());
    }
    if provider.deepseek_official() {
        deepseek::fetch(&client, &key).await
    } else {
        relay::fetch(&client, base, &key).await
    }
}
