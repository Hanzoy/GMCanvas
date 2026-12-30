use super::{
    account::{probe_command, refresh_if_due, CodexSession, READ_RETRY},
    Agent, Job,
};
use eframe::egui::{Context, Id};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use tokio::process::Command;

const FRESH_SECS: u64 = 300;
const MAX_AGE_SECS: u64 = 3600;
const QUERY_TIMEOUT: Duration = Duration::from_secs(30);
const UNAVAILABLE: &str = "暂时无法读取额度";
const NOT_REPORTED: &str = "CLI 未返回额度";

pub(crate) struct AccountQuota {
    next_read: u64,
    cache_key: Option<Id>,
    report: QuotaReport,
    job: Option<Job<QuotaReport>>,
}

pub(crate) enum QuotaReport {
    Windows(QuotaSnapshot),
    Loading,
    Failed(String),
    Status(String),
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct QuotaSnapshot {
    pub windows: Vec<QuotaWindow>,
    pub updated_at: u64,
    #[serde(skip)]
    pub refreshing: bool,
    #[serde(skip)]
    pub error: Option<String>,
}

impl QuotaSnapshot {
    fn expires_at(&self) -> u64 {
        self.windows
            .iter()
            .filter_map(|w| w.resets_at)
            .filter(|&t| t > self.updated_at)
            .fold(self.updated_at + MAX_AGE_SECS, u64::min)
    }

    fn refresh_at(&self) -> u64 {
        (self.updated_at + FRESH_SECS).min(self.expires_at())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct QuotaWindow {
    pub group: Option<String>,
    pub period: String,
    pub remaining: u8,
    pub resets_at: Option<u64>,
}

pub(crate) fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl QuotaWindow {
    fn new(period: String, used: f64, resets_at: Option<u64>) -> Self {
        Self {
            group: None,
            period,
            remaining: (100.0 - used.clamp(0.0, 100.0)).round() as u8,
            resets_at,
        }
    }

    pub fn label(&self) -> String {
        match &self.group {
            Some(group) => format!("{group} · {}", self.period),
            None => self.period.clone(),
        }
    }

    pub fn countdown(&self, now: u64) -> Option<String> {
        let minutes = self.resets_at?.saturating_sub(now).div_ceil(60);
        Some(match minutes {
            1440.. => format!("{}天{}小时", minutes / 1440, minutes % 1440 / 60),
            60.. => format!("{}小时{}分钟", minutes / 60, minutes % 60),
            _ => format!("{minutes}分钟"),
        })
    }
}

impl QuotaReport {
    fn from_windows(rows: Vec<QuotaWindow>) -> Self {
        if rows.is_empty() {
            Self::Status(NOT_REPORTED.into())
        } else {
            Self::Windows(QuotaSnapshot {
                windows: rows,
                updated_at: now_seconds(),
                refreshing: false,
                error: None,
            })
        }
    }
}

impl AccountQuota {
    pub(crate) fn report(&self) -> &QuotaReport {
        &self.report
    }

    pub(crate) fn refresh(&mut self) {
        self.next_read = 0;
    }

    pub(crate) fn forget(&self, ctx: &Context) {
        if let Some(key) = self.cache_key {
            ctx.data_mut(|d| d.remove::<QuotaSnapshot>(key));
        }
    }

    fn failed(&mut self, message: String) {
        self.next_read = now_seconds() + READ_RETRY.as_secs();
        if let QuotaReport::Windows(snapshot) = &mut self.report {
            snapshot.refreshing = false;
            snapshot.error = Some(message);
        } else {
            self.report = QuotaReport::Failed(message);
        }
    }

    pub(crate) fn read<'a>(
        slot: &'a mut Option<Self>,
        agent: &Agent,
        path: &Path,
        home: Option<&Path>,
        ctx: &Context,
        cache_key: Option<Id>,
    ) -> &'a QuotaReport {
        let quota = slot.get_or_insert_with(|| {
            let saved =
                cache_key.and_then(|key| ctx.data_mut(|d| d.get_persisted::<QuotaSnapshot>(key)));
            Self {
                next_read: saved.as_ref().map_or(0, QuotaSnapshot::refresh_at),
                cache_key,
                report: saved.map_or(QuotaReport::Loading, QuotaReport::Windows),
                job: None,
            }
        });
        let result = Job::take_result(&mut quota.job);
        let now = now_seconds();
        if let Some(result) = result {
            match result {
                Ok(QuotaReport::Windows(snapshot)) => {
                    quota.next_read = snapshot.refresh_at();
                    if let Some(key) = quota.cache_key {
                        ctx.data_mut(|d| d.insert_persisted(key, snapshot.clone()));
                    }
                    quota.report = QuotaReport::Windows(snapshot);
                }
                Ok(status) => {
                    quota.forget(ctx);
                    quota.next_read = now + FRESH_SECS;
                    quota.report = status;
                }
                Err(message) => quota.failed(message),
            }
        }
        if matches!(&quota.report, QuotaReport::Windows(s) if now >= s.expires_at() || now < s.updated_at)
        {
            quota.forget(ctx);
            quota.report = QuotaReport::Loading;
            quota.refresh();
        }
        if quota.job.is_none() && now >= quota.next_read {
            if let QuotaReport::Windows(snapshot) = &mut quota.report {
                snapshot.refreshing = true;
                snapshot.error = None;
            } else {
                quota.report = QuotaReport::Loading;
            }
            quota.job = Job::spawn(
                query(agent.clone(), path.to_owned(), home.map(Path::to_owned)),
                ctx.clone(),
            )
            .ok();
            if quota.job.is_none() {
                quota.failed(UNAVAILABLE.into());
            }
        }
        if quota.job.is_none() {
            ctx.request_repaint_after(Duration::from_secs(quota.next_read.saturating_sub(now)));
        }
        &quota.report
    }
}

async fn query(agent: Agent, path: PathBuf, home: Option<PathBuf>) -> Result<QuotaReport, String> {
    let command = probe_command(&path, &agent, home.as_deref());
    tokio::time::timeout(QUERY_TIMEOUT, async {
        match agent {
            Agent::Codex => {
                refresh_if_due(&path, home.as_deref()).await?;
                codex(command).await
            }
            Agent::Claude => claude(command).await,
            Agent::Antigravity => antigravity(command).await,
            _ => Ok(QuotaReport::Status(NOT_REPORTED.into())),
        }
    })
    .await
    .map_err(|_| format!("额度查询超过 {} 秒，请检查网络", QUERY_TIMEOUT.as_secs()))?
}

async fn codex(command: Command) -> Result<QuotaReport, String> {
    // The rings only need usage windows. Reset-credit details require a second request.
    let mut cli = CodexSession::start(command).await?;
    let mut retried = false;
    let reply = loop {
        let reply = cli
            .request(
                "account/rateLimits/read",
                json!({"excludeResetCreditDetails": true}),
            )
            .await?;
        let Some(error) = reply.get("error") else {
            break reply;
        };
        let message = error["message"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if message.contains("authentication required") || message.contains("requires chatgpt auth")
        {
            return Ok(QuotaReport::Status("需登录账号".into()));
        }
        if message.contains("error sending request") {
            if retried {
                return Err("额度请求发送失败，请检查网络".into());
            }
            retried = true;
            tokio::time::sleep(Duration::from_millis(500)).await;
            continue;
        }
        return Err(UNAVAILABLE.into());
    };
    let data = &reply["result"];
    let limits = data["rateLimitsByLimitId"]
        .get("codex")
        .filter(|v| v.is_object())
        .unwrap_or(&data["rateLimits"]);
    let mut rows = Vec::new();
    for (key, fallback) in [("primary", "主额度"), ("secondary", "次额度")] {
        let window = &limits[key];
        if let Some(used) = window["usedPercent"].as_f64() {
            let period = match window["windowDurationMins"].as_u64() {
                Some(10080) => "每周".into(),
                Some(1440) => "每日".into(),
                Some(m) if m > 0 && m % 1440 == 0 => format!("{}天", m / 1440),
                Some(m) if m > 0 && m % 60 == 0 => format!("{}小时", m / 60),
                Some(m) if m > 0 => format!("{m}分钟"),
                _ => fallback.to_owned(),
            };
            rows.push(QuotaWindow::new(period, used, window["resetsAt"].as_u64()));
        }
    }
    if rows.is_empty() {
        let credits = &limits["credits"];
        if credits["unlimited"].as_bool() == Some(true) {
            return Ok(QuotaReport::Status("点数不限".into()));
        }
        if credits["hasCredits"].as_bool() == Some(true) {
            if let Some(balance) = credits["balance"].as_str() {
                return Ok(QuotaReport::Status(format!("剩余 {balance} 点")));
            }
        }
    }
    Ok(QuotaReport::from_windows(rows))
}

async fn claude(mut command: Command) -> Result<QuotaReport, String> {
    // /usage is a local CLI command. A zero turn limit also prevents model calls on older versions.
    let out = command
        .args([
            "-p",
            "/usage",
            "--output-format",
            "stream-json",
            "--verbose",
            "--max-turns",
            "0",
            "--no-session-persistence",
            "--safe-mode",
            "--strict-mcp-config",
            "--tools",
            "",
        ])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(UNAVAILABLE.into());
    }
    for line in out.stdout.split(|b| *b == b'\n') {
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let Some(limits) = event
            .pointer("/usage_report/rate_limits/limits")
            .and_then(Value::as_array)
        else {
            continue;
        };
        let mut rows = Vec::new();
        for meter in limits {
            let Some(used) = meter["percent"].as_f64() else {
                continue;
            };
            let name = match meter["kind"].as_str() {
                Some("session") => "本时段",
                Some("weekly_all") => "每周",
                _ => meter
                    .pointer("/scope/model/display_name")
                    .or_else(|| meter.pointer("/scope/surface/display_name"))
                    .and_then(Value::as_str)
                    .unwrap_or("其他时段"),
            };
            let resets_at = reset_time(&meter["resets_at"]);
            rows.push(QuotaWindow::new(name.into(), used, resets_at));
        }
        return Ok(QuotaReport::from_windows(rows));
    }
    Ok(QuotaReport::Status(NOT_REPORTED.into()))
}

fn reset_time(value: &Value) -> Option<u64> {
    let t = OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()?;
    u64::try_from(t.unix_timestamp()).ok()
}

async fn antigravity(mut command: Command) -> Result<QuotaReport, String> {
    let out = command
        .args(["usage", "--json"])
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(UNAVAILABLE.into());
    }
    let data: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    for group in data["command"]["data"]["groups"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let name = match group["name"].as_str() {
            Some("Gemini Models") => "Gemini",
            Some("Claude and GPT models") => "Claude / GPT",
            Some(name) => name,
            None => continue,
        };
        for bucket in group["buckets"].as_array().into_iter().flatten() {
            let Some(left) = bucket["remaining_fraction"].as_f64() else {
                continue;
            };
            let period = match bucket["window"].as_str() {
                Some("weekly") => "每周",
                Some("5h") => "5小时",
                Some(window) => window,
                None => continue,
            };
            rows.push(QuotaWindow {
                group: Some(name.into()),
                period: period.into(),
                remaining: (left.clamp(0.0, 1.0) * 100.0).round() as u8,
                resets_at: reset_time(&bucket["reset_time"]),
            });
        }
    }
    Ok(QuotaReport::from_windows(rows))
}
