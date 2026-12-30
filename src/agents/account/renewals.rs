use super::{refresh_within, request_home, Agent};
use crate::agents::{find_executable, Job, LocalOptions};
use eframe::egui::Context;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::task::JoinSet;
use uuid::Uuid;

const INTERVAL: Duration = Duration::from_secs(5 * 60);
const LEAD: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
struct Schedule {
    accounts: Option<Arc<LocalOptions>>,
    running: BTreeSet<Uuid>,
}

#[derive(Default)]
pub(crate) struct Renewals {
    schedule: Arc<Mutex<Schedule>>,
    worker: Option<Job<()>>,
    pending: Option<Uuid>,
    synced: bool,
}

impl Renewals {
    pub fn sync(
        &mut self,
        ctx: &Context,
        local: &LocalOptions,
        pending: Option<Uuid>,
        changed: bool,
    ) {
        if self.synced && !changed && pending == self.pending {
            return;
        }
        self.pending = pending;
        let mut snapshot = local.clone();
        snapshot
            .accounts
            .retain(|p| !p.needs_login && Some(p.id) != pending);
        let enabled = !local.disabled && !snapshot.accounts.is_empty();
        self.schedule.lock().unwrap().accounts = enabled.then(|| Arc::new(snapshot));
        if enabled && self.worker.is_none() {
            self.worker = Job::spawn(run(self.schedule.clone()), ctx.clone()).ok();
        }
        self.synced = !enabled || self.worker.is_some();
    }

    // Invalidate queued work before changing a credential's owner or location.
    // The panel publishes the updated account list at the end of the same frame.
    pub fn pause_for_change(&mut self, id: Uuid, other: Option<Uuid>) -> bool {
        let mut state = self.schedule.lock().unwrap();
        if state.running.contains(&id) || other.is_some_and(|id| state.running.contains(&id)) {
            return false;
        }
        state.accounts = None;
        self.synced = false;
        true
    }

    pub fn busy(&self) -> bool {
        !self.schedule.lock().unwrap().running.is_empty()
    }
}

// A minimized window may not paint. Keep the timer and all file/CLI work off the UI thread.
async fn run(schedule: Arc<Mutex<Schedule>>) -> Result<(), String> {
    let mut timer = tokio::time::interval(INTERVAL);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        let Some(local) = schedule.lock().unwrap().accounts.clone() else {
            continue;
        };
        let command = local.executable.trim();
        let Some(path) = find_executable(if command.is_empty() { "codex" } else { command }, None)
        else {
            continue;
        };
        let mut jobs = JoinSet::new();
        for profile in &local.accounts {
            if jobs.len() >= 4 {
                jobs.join_next().await;
            }
            let id = profile.id;
            let schedule = schedule.clone();
            let local = local.clone();
            let path = path.clone();
            jobs.spawn(async move {
                {
                    let mut state = schedule.lock().unwrap();
                    if !state
                        .accounts
                        .as_ref()
                        .is_some_and(|a| Arc::ptr_eq(a, &local))
                    {
                        return;
                    }
                    state.running.insert(id);
                }
                if let Ok(home) = request_home(&Agent::Codex, &local, Some(id)) {
                    // Retry failures on the next pass without changing the binding.
                    let _ = refresh_within(&path, home.as_deref(), LEAD).await;
                }
                schedule.lock().unwrap().running.remove(&id);
            });
        }
        while jobs.join_next().await.is_some() {}
    }
}
