use super::controls::{self, AccountAction, AccountAvatar, AccountItem, Tone};
use crate::agent_settings::HarnessAccount;
use crate::agents::{
    account::{self, AccountIdentity, LoginStatus, Profile},
    balance::Report,
    quota::{AccountQuota, QuotaReport, QuotaSnapshot},
    Agent, Job, LocalOptions,
};
use eframe::egui::{
    vec2, Align, ColorImage, Context, Id, Layout, Rect, TextEdit, TextureHandle, TextureOptions, Ui,
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct AccountPanel {
    renewals: account::Renewals,
    draft: Option<String>,
    pending: Option<PendingLogin>,
    login_error: Option<(Option<Uuid>, String)>,
    notice: Option<String>,
    cli_error: Option<String>,
    next_cli_read: Option<Instant>,
    confirm_remove: Option<Uuid>,
    confirm_switch: Option<Option<Uuid>>,
    editing: Option<(Uuid, String)>,
    rows: BTreeMap<Option<Uuid>, AccountRow>,
}

#[derive(Default)]
struct AccountRow {
    status: Option<LoginStatus>,
    display_key: Option<Id>,
    last_identity: Option<AccountIdentity>,
    read_error: Option<LoginStatus>,
    status_job: Option<Job<LoginStatus>>,
    photo: Option<TextureHandle>,
    photo_job: Option<Job<Option<image::RgbaImage>>>,
    next_read: Option<Instant>,
    force_photo: bool,
    quota: Option<AccountQuota>,
}

impl AccountRow {
    fn restore_identity(
        &mut self,
        ctx: &Context,
        agent: &Agent,
        local: &LocalOptions,
        id: Option<Uuid>,
        path: &Path,
    ) {
        if self.display_key.is_some() {
            return;
        }
        let native_home = match (agent, id) {
            (Agent::Codex, None) => std::env::var_os("CODEX_HOME"),
            (Agent::Claude, None) => account::original_home(agent).map(|p| p.into_os_string()),
            _ => None,
        };
        let key = Id::new(("agent_account_identity", agent.id(), id, path, native_home));
        let expected = local
            .accounts
            .iter()
            .find(|p| Some(p.id) == id)
            .and_then(|p| p.identity_key.as_deref());
        self.last_identity = ctx
            .data_mut(|d| d.get_persisted::<AccountIdentity>(key))
            .filter(|cached| expected.is_none() || cached.key.as_deref() == expected);
        self.display_key = Some(key);
    }

    // Only display uses the saved identity. Login and duplicate removal require a live status.
    fn display_identity(&self) -> Option<&AccountIdentity> {
        self.status
            .as_ref()
            .and_then(LoginStatus::identity)
            .or(self.last_identity.as_ref())
    }

    // Profiles imported from the CLI use their full email address until renamed.
    fn remark<'a>(&self, name: &'a str) -> Option<&'a str> {
        let imported = self
            .display_identity()
            .and_then(|i| i.email.as_deref())
            .map_or_else(
                || name.contains('@'),
                |email| email.eq_ignore_ascii_case(name),
            );
        (!imported).then_some(name)
    }

    fn received_status(
        &mut self,
        ctx: &Context,
        agent: &Agent,
        local: &LocalOptions,
        id: Option<Uuid>,
        path: &Path,
        status: LoginStatus,
    ) {
        if matches!(
            status,
            LoginStatus::TimedOut | LoginStatus::Unavailable | LoginStatus::RefreshFailed
        ) {
            self.read_error = Some(status);
            self.next_read = Some(Instant::now() + account::READ_RETRY);
            ctx.request_repaint_after(account::READ_RETRY);
            return;
        }
        self.read_error = None;
        if self.status.as_ref().is_some_and(|old| old != &status)
            || self
                .last_identity
                .as_ref()
                .is_some_and(|old| Some(old) != status.identity())
        {
            self.photo = None;
            self.photo_job = None;
            self.forget_quota(ctx);
        } else if !matches!(status, LoginStatus::SignedIn { .. }) {
            self.forget_quota(ctx);
        }
        if let Some(source) = status.avatar() {
            self.photo_job = account::effective_home(agent, local, id)
                .and_then(|home| {
                    Job::spawn(
                        source.load(
                            path.to_owned(),
                            home,
                            status.email().map(str::to_owned),
                            self.force_photo,
                        ),
                        ctx.clone(),
                    )
                })
                .ok();
        }
        if self.last_identity.as_ref() != status.identity() {
            self.last_identity = status.identity().cloned();
            if let Some(key) = self.display_key {
                ctx.data_mut(|d| match &self.last_identity {
                    Some(identity) => d.insert_persisted(key, identity.clone()),
                    None => d.remove::<AccountIdentity>(key),
                });
            }
        }
        self.force_photo = false;
        let retry = matches!(&status, LoginStatus::Harness(profile) if profile.signed_in.is_none());
        self.status = Some(status);
        self.next_read = Some(
            Instant::now()
                + if retry {
                    account::READ_RETRY
                } else {
                    Duration::from_secs(300)
                },
        );
    }

    fn read(
        &mut self,
        ctx: &Context,
        agent: &Agent,
        local: &LocalOptions,
        id: Option<Uuid>,
        path: &Path,
    ) {
        // Harness profile details are kept in memory only.
        if *agent != Agent::DeepSeek {
            self.restore_identity(ctx, agent, local, id, path);
        }
        let now = Instant::now();
        if let Some(result) = Job::take_result(&mut self.status_job) {
            self.received_status(
                ctx,
                agent,
                local,
                id,
                path,
                result.unwrap_or(LoginStatus::Unavailable),
            );
        }
        if let Some(result) = Job::take_result(&mut self.photo_job) {
            match result {
                Ok(image) => {
                    self.photo = image.map(|image| {
                        let size = [image.width() as usize, image.height() as usize];
                        ctx.load_texture(
                            "account-avatar",
                            ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                            TextureOptions::LINEAR,
                        )
                    })
                }
                Err(_) => {
                    if let Some(due) = &mut self.next_read {
                        *due = (*due).min(now + Duration::from_secs(60));
                    }
                }
            }
        }
        if let Some(due) = self.next_read.filter(|at| *at > now) {
            ctx.request_repaint_after(due - now);
        } else if self.status_job.is_none() {
            let job = account::effective_home(agent, local, id).and_then(|home| {
                Job::spawn(
                    account::read(agent.clone(), path.to_owned(), home),
                    ctx.clone(),
                )
            });
            match job {
                Ok(job) => self.status_job = Some(job),
                Err(_) => {
                    self.received_status(ctx, agent, local, id, path, LoginStatus::Unavailable)
                }
            }
        }
    }

    fn read_quota(
        &mut self,
        ctx: &Context,
        agent: &Agent,
        local: &LocalOptions,
        id: Option<Uuid>,
        path: &Path,
    ) -> Option<&QuotaReport> {
        if !matches!(self.status, None | Some(LoginStatus::SignedIn { .. })) {
            return None;
        }
        let home = account::effective_home(agent, local, id).ok()?;
        // Only a bound profile has a stable user/workspace identity across launches.
        let cache_key = id.and_then(|id| {
            let profile = local.accounts.iter().find(|p| p.id == id)?;
            Some(
                self.display_key?
                    .with(("quota", profile.identity_key.as_deref()?)),
            )
        });
        Some(AccountQuota::read(
            &mut self.quota,
            agent,
            path,
            home.as_deref(),
            ctx,
            cache_key,
        ))
    }

    fn forget_quota(&mut self, ctx: &Context) {
        if let Some(quota) = self.quota.take() {
            quota.forget(ctx);
        }
    }

    fn avatar<'a>(&'a self, name: &'a str) -> AccountAvatar<'a> {
        if let Some(texture) = &self.photo {
            return AccountAvatar::Picture(texture.id());
        }
        match self.display_identity() {
            Some(identity) => AccountAvatar::Initials(identity.email.as_deref().unwrap_or(name)),
            _ => AccountAvatar::Placeholder,
        }
    }
}

struct PendingLogin {
    id: Option<Uuid>,
    job: Job<LoginStatus>,
    links: mpsc::Receiver<String>,
    url: Option<String>,
    new_profile: bool,
}

struct ListedAccount<'a> {
    id: Option<Uuid>,
    name: &'a str,
    method: Option<&'a str>,
    needs_login: bool,
}

impl AccountPanel {
    pub(crate) fn harness_account(
        &mut self,
        ctx: &Context,
        local: &LocalOptions,
        path: Option<&Path>,
        id: Option<Uuid>,
    ) -> HarnessAccount {
        let saved = local.accounts.iter().find(|p| Some(p.id) == id);
        let waiting = self.pending.as_ref().is_some_and(|p| p.id == id);
        let missing = id.is_some() && saved.is_none();
        let needs_login = saved.is_some_and(|p| p.needs_login);
        let row = self.rows.entry(id).or_default();
        if let Some(path) = path.filter(|_| !local.disabled && !waiting && !missing && !needs_login)
        {
            row.read(ctx, &Agent::DeepSeek, local, id, path);
        }
        let profile = match &row.status {
            Some(LoginStatus::Harness(profile)) => Some(profile),
            _ => None,
        };
        let changed_identity = saved
            .and_then(|p| p.identity_key.as_ref())
            .zip(profile.and_then(|p| p.user_id.as_ref()))
            .is_some_and(|(expected, actual)| expected != actual);
        let title = saved
            .map(|p| p.name.as_str())
            .or_else(|| profile.and_then(|p| p.name.as_deref().or(p.contact.as_deref())))
            .unwrap_or(if missing {
                "账号已移除"
            } else {
                "DeepSeek 账号"
            });
        let (status, detail) = if missing {
            ("signed_out", "请重新选择账号".into())
        } else if waiting {
            ("loading", "请在浏览器中完成登录…".into())
        } else if needs_login {
            ("signed_out", "待登录".into())
        } else if changed_identity {
            ("signed_out", "登录身份已变化，请重新登录原账号".into())
        } else if path.is_none() {
            ("unavailable", "请安装 DeepSeek Harness 桌面版或 dsh".into())
        } else if let Some(error) = &row.read_error {
            ("unavailable", error.detail_for_title(title))
        } else if let Some(status) = &row.status {
            let state = match profile.and_then(|p| p.signed_in) {
                Some(true) => "signed_in",
                Some(false) => "signed_out",
                None => "unavailable",
            };
            let detail = if let Some(name) = profile
                .and_then(|p| p.name.as_deref())
                .filter(|n| *n != title)
            {
                format!("{name} · {}", status.detail_for_title(name))
            } else {
                status.detail_for_title(title)
            };
            (state, detail)
        } else if local.disabled {
            ("unavailable", "已停用".into())
        } else {
            ("loading", "正在读取账号…".into())
        };
        HarnessAccount {
            title: title.to_owned(),
            detail,
            status,
            has_key: id.is_none() && profile.is_some_and(|p| p.has_key),
            photo: row
                .photo
                .as_ref()
                .filter(|_| status != "signed_out")
                .map(TextureHandle::id),
            balance: if local.disabled || path.is_none() || status == "signed_out" {
                None
            } else if waiting || row.status_job.is_some() {
                Some(Report::Loading)
            } else if row.read_error.is_some() {
                Some(Report::Failed)
            } else {
                Some(Report::from_rows(profile.and_then(|p| p.balance.clone())))
            },
            key_balance: profile
                .filter(|p| id.is_none() && p.has_key && !local.disabled)
                .map(|p| {
                    if row.status_job.is_some() {
                        Report::Loading
                    } else if row.read_error.is_some() {
                        Report::Failed
                    } else {
                        Report::from_rows(p.key_balance.clone())
                    }
                }),
        }
    }

    pub(crate) fn account_display<'a>(
        &'a mut self,
        ctx: &Context,
        agent: &Agent,
        local: &LocalOptions,
        profile: Option<&'a Profile>,
        path: Option<&Path>,
        show_quota: bool,
    ) -> (AccountAvatar<'a>, Option<&'a QuotaReport>) {
        let id = profile.map(|p| p.id);
        let waiting = self.pending.as_ref().is_some_and(|p| p.id == id);
        let row = self.rows.entry(id).or_default();
        if let Some(path) =
            path.filter(|_| !local.disabled && !waiting && !profile.is_some_and(|p| p.needs_login))
        {
            row.read(ctx, agent, local, id, path);
            if show_quota {
                row.read_quota(ctx, agent, local, id, path);
            }
        }
        let name = profile
            .map(|p| p.name.as_str())
            .or_else(|| row.display_identity().map(|i| i.method.as_str()))
            .unwrap_or("本机 CLI");
        (
            row.avatar(name),
            row.quota
                .as_ref()
                .filter(|_| {
                    show_quota
                        && !waiting
                        && !local.disabled
                        && !profile.is_some_and(|p| p.needs_login)
                })
                .map(AccountQuota::report),
        )
    }

    pub(crate) fn has_pending_edits(&self) -> bool {
        self.draft.is_some()
            || self.editing.is_some()
            || self.pending.is_some()
            || self.renewals.busy()
    }

    pub(crate) fn set_enabled(&mut self, local: &mut LocalOptions, enabled: bool) -> bool {
        if !enabled {
            self.clear_quotas();
        }
        if local.disabled == !enabled {
            return false;
        }
        self.dismiss_row_actions();
        local.disabled = !enabled;
        true
    }

    pub fn sync_renewals(&mut self, ctx: &Context, local: &LocalOptions, changed: bool) {
        let pending = self.pending.as_ref().and_then(|p| p.id);
        self.renewals.sync(ctx, local, pending, changed);
    }

    pub(crate) fn sync_harness(&mut self, local: &mut LocalOptions) -> bool {
        let mut changed = false;
        for saved in local.accounts.iter_mut().filter(|p| !p.needs_login) {
            let id = Some(saved.id);
            let Some(LoginStatus::Harness(profile)) =
                self.rows.get(&id).and_then(|row| row.status.as_ref())
            else {
                continue;
            };
            if let (Some(expected), Some(actual)) = (&saved.identity_key, &profile.user_id) {
                if expected != actual {
                    saved.needs_login = true;
                    self.login_error = Some((id, "登录身份已变化，请重新登录原账号".into()));
                    self.confirm_switch = None;
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn reconcile_cli(
        &mut self,
        ctx: &Context,
        agent: &Agent,
        local: &mut LocalOptions,
        force: bool,
    ) -> bool {
        let now = Instant::now();
        if let Some(due) = self.next_cli_read.filter(|at| !force && now < *at) {
            ctx.request_repaint_after(due - now);
            return false;
        }
        let interval = Duration::from_secs(5);
        self.next_cli_read = Some(now + interval);
        ctx.request_repaint_after(interval);
        let previous = local.cli_active_account;
        let result = if *agent == Agent::Codex {
            account::reconcile_native_cli(local)
        } else {
            account::reconcile_cli_home(agent, local)
        };
        let changed = match result {
            Ok(changed) => {
                self.cli_error = None;
                changed
            }
            Err(message) => {
                self.cli_error = Some(message);
                previous != local.cli_active_account
            }
        };
        if changed {
            if *agent == Agent::Codex
                && self.pending.as_ref().and_then(|p| p.id).is_some_and(|id| {
                    previous != local.cli_active_account
                        && (Some(id) == previous || Some(id) == local.cli_active_account)
                        || !local.accounts.iter().any(|profile| profile.id == id)
                })
            {
                self.pending = None;
                self.notice = Some("本机 CLI 账号已变化，已结束原账号的登录操作".into());
            }
            self.clear_rows();
        }
        changed
    }

    pub fn clear_rows(&mut self) {
        self.rows.clear();
        self.confirm_remove = None;
        self.confirm_switch = None;
    }

    pub fn dismiss_row_actions(&mut self) {
        self.confirm_remove = None;
        self.confirm_switch = None;
        self.editing = None;
        if self
            .draft
            .as_ref()
            .is_some_and(|name| name.trim().is_empty())
        {
            self.draft = None;
        }
    }

    pub fn can_add(&self) -> bool {
        self.pending.is_none() && self.draft.is_none()
    }

    pub fn begin_login(&mut self) {
        self.dismiss_row_actions();
        self.draft = Some(String::new());
        self.notice = None;
    }

    pub(crate) fn show_notice(&mut self, message: String) {
        self.notice = Some(message);
    }

    pub fn switch_provider(
        &mut self,
        local: &mut LocalOptions,
        provider: &crate::agents::Provider,
        busy: &[(Agent, Option<Uuid>)],
    ) -> bool {
        if self.pending.is_some()
            || busy
                .iter()
                .any(|(a, id)| *a == Agent::Codex && id.is_none())
        {
            self.notice = Some("本机 CLI 正在使用中，完成后可切换".into());
            return false;
        }
        self.dismiss_row_actions();
        self.notice = account::set_cli_provider(local, Some(provider)).err();
        self.notice.is_none()
    }

    pub(crate) fn cached_quota(&self, id: Option<Uuid>) -> Option<&QuotaSnapshot> {
        match self.rows.get(&id)?.quota.as_ref()?.report() {
            QuotaReport::Windows(snapshot) => Some(snapshot),
            _ => None,
        }
    }

    pub(crate) fn save_remark(&self, profile: &mut Profile, text: &str) -> bool {
        let mut name = text.trim();
        if name.is_empty() {
            let Some(email) = self
                .rows
                .get(&Some(profile.id))
                .and_then(AccountRow::display_identity)
                .and_then(|identity| identity.email.as_deref())
            else {
                return false;
            };
            name = email;
        }
        if name == profile.name {
            return false;
        }
        profile.name = name.to_owned();
        true
    }

    pub fn refresh_all(&mut self) {
        self.confirm_remove = None;
        self.confirm_switch = None;
        for row in self.rows.values_mut() {
            row.next_read = None;
            row.force_photo = true;
            if let Some(quota) = &mut row.quota {
                quota.refresh();
            }
        }
    }

    pub fn refresh_quota(&mut self, id: Option<Uuid>) {
        if let Some(quota) = self.rows.get_mut(&id).and_then(|row| row.quota.as_mut()) {
            quota.refresh();
        }
    }

    pub(crate) fn refresh_harness(&mut self, id: Option<Uuid>) {
        if let Some(row) = self.rows.get_mut(&id) {
            row.next_read = None;
        }
    }

    pub fn clear_quotas(&mut self) {
        for row in self.rows.values_mut() {
            row.quota = None;
        }
    }

    pub fn default_quota(
        &mut self,
        ctx: &Context,
        agent: &Agent,
        local: &LocalOptions,
        path: &Path,
    ) -> Option<&QuotaReport> {
        let id = if *agent == Agent::Codex {
            Some(local.cli_active_account?)
        } else {
            local.cli_active_account
        };
        if self.pending.as_ref().is_some_and(|p| p.id == id)
            || local
                .accounts
                .iter()
                .any(|p| Some(p.id) == id && p.needs_login)
        {
            return None;
        }
        let row = self.rows.entry(id).or_default();
        row.read(ctx, agent, local, id, path);
        row.read_quota(ctx, agent, local, id, path)
    }

    fn remove_profile(
        &mut self,
        ctx: &Context,
        agent: &Agent,
        local: &mut LocalOptions,
        id: Uuid,
    ) -> Result<(), String> {
        let dir = account::isolated_home(agent, id)?;
        if self.pending.as_ref().is_some_and(|p| p.id == Some(id)) {
            self.pending = None;
        }
        self.forget_row(ctx, Some(id));
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("移除账号失败：{e}"))
            }
            _ => {}
        }
        local.accounts.retain(|p| p.id != id);
        if self
            .login_error
            .as_ref()
            .is_some_and(|(key, _)| *key == Some(id))
        {
            self.login_error = None;
        }
        Ok(())
    }

    fn manage_profile(
        &mut self,
        ctx: &Context,
        agent: &Agent,
        local: &mut LocalOptions,
        id: Uuid,
        action: AccountAction,
        busy: &[(Agent, Option<Uuid>)],
        path: Option<&Path>,
    ) -> bool {
        let codex = *agent == Agent::Codex;
        let was_cli = local.cli_active_account == Some(id);
        let mut changed = self.reconcile_cli(ctx, agent, local, true);
        if self.cli_error.is_some() {
            return changed;
        }
        if was_cli != (local.cli_active_account == Some(id))
            || !local.accounts.iter().any(|p| p.id == id)
        {
            self.notice = Some("本机 CLI 账号已变化，请重新选择操作".into());
            return changed;
        }
        let switch = matches!(action, AccountAction::Switch);
        if !codex && was_cli {
            self.notice = Some("请先将 CLI 切回原本机配置或其他账号，再移除此账号。".into());
            return changed;
        }
        if was_cli && local.cli_provider.is_some() && !switch {
            self.notice = Some("这是本机保留的登录账号，请先恢复原 CLI 再移除。".into());
            return changed;
        }
        if (switch || was_cli) && busy.iter().any(|(a, slot)| a == agent && slot.is_none()) {
            self.notice = Some(
                if switch {
                    "当前本机 CLI 账号有进行中的对话，完成后可切换"
                } else {
                    "当前本机 CLI 账号有进行中的对话，完成后可移除"
                }
                .into(),
            );
            return changed;
        }
        if busy.iter().any(|(a, slot)| a == agent && *slot == Some(id))
            || self
                .pending
                .as_ref()
                .is_some_and(|p| p.id == Some(id) || (switch && p.id == local.cli_active_account))
        {
            self.notice = Some("此账号正在使用中，完成后可操作".into());
            return changed;
        }
        if matches!(action, AccountAction::AskRemove) {
            self.confirm_remove = Some(id);
            return changed;
        }
        let previous = if switch {
            local.cli_active_account
        } else {
            None
        };
        if codex && !self.renewals.pause_for_change(id, previous) {
            self.notice = Some("账号正在自动续期，请稍后重试".into());
            return changed;
        }
        if switch {
            if codex {
                self.rows.remove(&local.cli_active_account);
                self.rows.remove(&Some(id));
                match account::switch_native_cli(local, id) {
                    Ok(()) => changed = true,
                    Err(message) => self.notice = Some(message),
                }
            }
            return changed;
        }

        if was_cli {
            self.forget_row(ctx, Some(id));
            if let Err(message) = account::logout_native_cli(local, id, path) {
                self.notice = Some(message);
                return changed;
            }
            changed = true;
            if let Some(profile) = local.accounts.iter_mut().find(|p| p.id == id) {
                profile.needs_login = true;
            }
        }
        match self.remove_profile(ctx, agent, local, id) {
            Ok(()) => true,
            Err(message) => {
                self.notice = Some(message);
                changed
            }
        }
    }

    fn forget_row(&mut self, ctx: &Context, id: Option<Uuid>) {
        if let Some(mut row) = self.rows.remove(&id) {
            row.forget_quota(ctx);
            if let Some(key) = row.display_key {
                ctx.data_mut(|d| d.remove::<AccountIdentity>(key));
            }
        }
    }

    pub fn poll(
        &mut self,
        ctx: &Context,
        agent: &Agent,
        local: &mut LocalOptions,
        path: Option<&Path>,
    ) -> bool {
        let Some(pending) = &mut self.pending else {
            return false;
        };
        if let Some(url) = pending.links.try_iter().last() {
            if *agent == Agent::DeepSeek && pending.url.is_none() {
                ctx.open_url(eframe::egui::OpenUrl::new_tab(&url));
            }
            pending.url = Some(url);
        }
        if pending.url.is_none() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        let id = pending.id;
        let new_profile = pending.new_profile;
        // A first login may finish before an off-screen account has been identified.
        // Keep the result in the channel until existing identities have been polled.
        if let Some(path) = path.filter(|_| new_profile) {
            let mut reading = false;
            for other in matches!(agent, Agent::Claude | Agent::DeepSeek)
                .then_some(None)
                .into_iter()
                .chain(
                    local
                        .accounts
                        .iter()
                        .filter(|p| {
                            !p.needs_login && (p.identity_key.is_none() || *agent != Agent::Codex)
                        })
                        .map(|p| Some(p.id)),
                )
            {
                let row = self.rows.entry(other).or_default();
                if row.status.is_none() || row.status_job.is_some() || row.next_read.is_none() {
                    row.read(ctx, agent, local, other, path);
                    reading |= row.status_job.is_some();
                }
            }
            if reading {
                return false;
            }
        }
        let result = match pending.job.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(_) => Err("登录进程已结束，请重试".into()),
        };
        self.pending = None;
        self.rows.remove(&id);
        let status = match result {
            Ok(status) => status,
            Err(message) => {
                if *agent == Agent::Antigravity {
                    self.notice = Some(message.clone());
                }
                self.login_error = Some((id, message));
                return false;
            }
        };
        let mut changed = false;
        let harness_identity = match &status {
            LoginStatus::Harness(profile) if profile.signed_in == Some(true) => {
                Some(AccountIdentity {
                    key: profile.user_id.clone(),
                    email: None,
                    method: "DeepSeek Harness".into(),
                })
            }
            _ => None,
        };
        if let (Some(uid), Some(identity)) = (id, status.identity().or(harness_identity.as_ref())) {
            // The native CLI can be changed while a browser login is completing.
            let Some(profile) = local.accounts.iter_mut().find(|p| p.id == uid) else {
                self.notice = Some("该账号已在列表中".into());
                return false;
            };
            if profile.identity_key.is_some() && profile.identity_key != identity.key {
                let changed = !profile.needs_login;
                profile.needs_login = true;
                self.login_error =
                    Some((id, "登录身份与原绑定不符，请选择原账号和工作区重试".into()));
                self.notice =
                    Some("如需使用另一个账号或工作区，请点击「添加账号」单独保存。".into());
                return changed;
            }
            let duplicate = if *agent == Agent::DeepSeek {
                identity.key.as_ref().is_some_and(|key| self.rows.iter().any(|(other, row)| {
                    *other != id && row.read_error.is_none() && matches!(&row.status,
                        Some(LoginStatus::Harness(p)) if p.signed_in == Some(true) && p.user_id.as_ref() == Some(key))
                }))
            } else if let Some(key) = &identity.key {
                // Never discard a new login on the strength of a stale profile record.
                local.accounts.iter().any(|p| {
                    p.id != uid
                        && !p.needs_login
                        && p.identity_key.as_ref() == Some(key)
                        && account::request_home(agent, local, Some(p.id)).is_ok()
                })
            } else {
                identity.email.as_ref().is_some_and(|email| {
                    self.rows.iter().any(|(other_id, row)| {
                        *other_id != id
                            && row.read_error.is_none()
                            && row
                                .status
                                .as_ref()
                                .and_then(LoginStatus::email)
                                .is_some_and(|other| other.eq_ignore_ascii_case(email))
                    })
                })
            };
            if new_profile && duplicate && local.cli_active_account != Some(uid) {
                self.notice = Some(match self.remove_profile(ctx, agent, local, uid) {
                    Ok(()) => "该账号已在列表中".into(),
                    Err(message) => message,
                });
                self.confirm_remove = None;
                return true;
            }
            if let Some(profile) = local.accounts.iter_mut().find(|p| p.id == uid) {
                changed = profile.needs_login
                    || profile.method.as_ref() != Some(&identity.method)
                    || identity
                        .key
                        .as_ref()
                        .is_some_and(|key| profile.identity_key.as_ref() != Some(key));
                profile.needs_login = false;
                profile.method = Some(identity.method.clone());
                if let Some(key) = &identity.key {
                    profile.identity_key = Some(key.clone());
                }
            }
        }
        let row = self.rows.entry(id).or_default();
        if let Some(path) = path {
            if *agent != Agent::DeepSeek {
                row.restore_identity(ctx, agent, local, id, path);
            }
            row.received_status(ctx, agent, local, id, path, status);
        } else {
            row.status = Some(status);
        }
        changed
    }

    fn login(
        &mut self,
        ui: &Ui,
        agent: &Agent,
        local: &LocalOptions,
        path: &Path,
        id: Option<Uuid>,
        relogin: bool,
    ) {
        if *agent == Agent::Codex && id.is_some_and(|id| !self.renewals.pause_for_change(id, None))
        {
            self.notice = Some("账号正在自动续期，请稍后重试".into());
            return;
        }
        self.login_error = None;
        self.notice = None;
        self.confirm_remove = None;
        self.forget_row(ui.ctx(), id);
        let (send, links) = mpsc::channel();
        let profile = local.accounts.iter().find(|p| Some(p.id) == id);
        let expected_key = profile.and_then(|p| p.identity_key.clone());
        let home = match id {
            Some(uid) if *agent != Agent::Codex || local.cli_active_account != id => {
                account::isolated_home(agent, uid).map(Some)
            }
            _ => Ok(None),
        };
        match home.and_then(|home| {
            let path = path.to_owned();
            let agent = agent.clone();
            Job::spawn(
                async move {
                    if relogin && agent == Agent::Antigravity {
                        account::logout_agy(path.clone()).await?;
                    }
                    account::login(agent, path, home, expected_key, send).await
                },
                ui.ctx().clone(),
            )
        }) {
            Ok(job) => {
                self.pending = Some(PendingLogin {
                    id,
                    job,
                    links,
                    url: None,
                    new_profile: profile.is_some_and(|p| p.needs_login && p.identity_key.is_none()),
                });
            }
            Err(message) => {
                self.login_error = Some((id, message));
            }
        }
    }

    fn listed_accounts<'a>(
        &mut self,
        ui: &Ui,
        agent: &Agent,
        local: &'a LocalOptions,
        path: Option<&Path>,
    ) -> Vec<ListedAccount<'a>> {
        let mut listed = Vec::new();
        let mut keys = std::collections::BTreeSet::new();
        let start = ui.next_widget_position();
        for (id, name, method, needs_login, key) in
            matches!(agent, Agent::Claude | Agent::DeepSeek | Agent::Antigravity)
                .then_some((None, "本机 CLI", None, false, None))
                .into_iter()
                .chain(local.accounts.iter().map(|p| {
                    (
                        Some(p.id),
                        p.name.as_str(),
                        p.method.as_deref(),
                        p.needs_login,
                        p.identity_key.as_ref(),
                    )
                }))
        {
            if *agent == Agent::Codex && !needs_login && key.is_some_and(|key| !keys.insert(key)) {
                continue;
            }
            let waiting = self.pending.as_ref().is_some_and(|p| p.id == id);
            let row = self.rows.entry(id).or_default();
            let bounds = Rect::from_min_size(
                start
                    + vec2(
                        0.0,
                        listed.len() as f32 * (controls::ACCOUNT_ROW_HEIGHT + 1.0),
                    ),
                vec2(ui.available_width(), controls::ACCOUNT_ROW_HEIGHT),
            );
            if let Some(path) = path.filter(|_| {
                *agent != Agent::DeepSeek && !waiting && !needs_login && ui.is_rect_visible(bounds)
            }) {
                row.read(ui.ctx(), agent, local, id, path);
            }
            listed.push(ListedAccount {
                id,
                name,
                method,
                needs_login,
            });
        }
        listed
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        agent: &Agent,
        local: &mut LocalOptions,
        path: Option<&Path>,
        enabled: bool,
        busy: &[(Agent, Option<Uuid>)],
    ) -> bool {
        if matches!(agent, Agent::Plugin(_)) {
            controls::account_item(
                ui,
                AccountItem {
                    title: "由插件管理",
                    detail: "此插件未提供账号切换接口",
                    portrait: AccountAvatar::Placeholder,
                    active: None,
                    action: None,
                    quota: None,
                    balance: None,
                    editable: false,
                    removable: false,
                    confirming: false,
                    editing: None,
                },
            );
            return false;
        }
        if let Some(message) = &self.notice {
            ui.label(message);
            ui.add_space(4.0);
        }
        if let Some(message) = &self.cli_error {
            ui.label(message);
        }
        let mut changed = false;
        if let Some(name) = &mut self.draft {
            controls::form_row(ui, "账号备注", |ui, label| {
                controls::input(
                    ui,
                    label,
                    ui.available_width(),
                    TextEdit::singleline(name),
                    "例如：工作账号",
                );
            });
            let mut submit = false;
            let mut close = false;
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 28.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    submit = ui
                        .add_enabled_ui(path.is_some() && !name.trim().is_empty(), |ui| {
                            controls::button(ui, "添加并登录", None, Tone::Primary).clicked()
                        })
                        .inner;
                    close = controls::button(ui, "取消", None, Tone::Normal).clicked();
                },
            );
            ui.add_space(8.0);
            if submit {
                let profile = Profile {
                    id: Uuid::new_v4(),
                    name: name.trim().into(),
                    needs_login: true,
                    identity_key: None,
                    method: None,
                };
                if let Some(path) = path {
                    let id = profile.id;
                    local.accounts.push(profile);
                    self.login(ui, agent, local, path, Some(id), false);
                    changed = true;
                }
                self.draft = None;
            } else if close {
                self.draft = None;
            }
        }
        let mut clicked = None;
        let mut harness_key = None;
        let listed = self.listed_accounts(ui, agent, local, path);
        if self
            .editing
            .as_ref()
            .is_some_and(|(id, _)| !listed.iter().any(|p| p.id == Some(*id)))
        {
            self.editing = None;
        }
        for (index, profile) in listed.into_iter().enumerate() {
            let ListedAccount {
                id,
                name,
                method,
                needs_login,
            } = profile;
            if index > 0 {
                controls::inset_divider(ui, controls::AGENT_TEXT_INSET);
            }
            let waiting = self.pending.as_ref().is_some_and(|p| p.id == id);
            let bounds = Rect::from_min_size(
                ui.next_widget_position(),
                vec2(ui.available_width(), controls::ACCOUNT_ROW_HEIGHT),
            );
            if self.confirm_remove.is_some()
                && self.confirm_remove == id
                && ui.input(|i| i.pointer.primary_clicked())
                && !ui.rect_contains_pointer(bounds)
            {
                self.confirm_remove = None;
            }
            if let Some(path) = path.filter(|_| {
                *agent != Agent::DeepSeek
                    && enabled
                    && !waiting
                    && !needs_login
                    && ui.is_rect_visible(bounds)
            }) {
                let row = self.rows.entry(id).or_default();
                row.read_quota(ui.ctx(), agent, local, id, path);
            }
            let harness = (*agent == Agent::DeepSeek
                && (id.is_none() || ui.is_rect_visible(bounds)))
            .then(|| self.harness_account(ui.ctx(), local, path, id));
            if let Some(account) = harness.as_ref().filter(|account| account.has_key) {
                harness_key = Some(account.key_balance.clone());
            }
            let row = &self.rows[&id];
            let status = row.status.as_ref();
            let identity = row.display_identity();
            let title = if let Some(account) = &harness {
                account.title.as_str()
            } else {
                match (id, identity) {
                    (None, Some(i)) => i.email.as_deref().unwrap_or(&i.method),
                    (Some(_), _) => row
                        .remark(name)
                        .unwrap_or_else(|| name.split('@').next().unwrap_or(name)),
                    _ => name,
                }
            };
            let error = self.login_error.as_ref().filter(|(key, _)| *key == id);
            let (detail, action) = if waiting {
                (
                    "请在浏览器中完成登录…".into(),
                    Some(AccountAction::CancelLogin),
                )
            } else if path.is_none() {
                ("未检测到可执行文件".into(), None)
            } else if let Some(login) = &harness {
                if let Some((_, error)) = error {
                    (error.clone(), Some(AccountAction::Retry))
                } else {
                    (
                        login.detail.clone(),
                        (login.status == "signed_out").then_some(AccountAction::Login),
                    )
                }
            } else if *agent == Agent::Antigravity
                && matches!(status, Some(LoginStatus::SignedIn { .. }))
            {
                (
                    identity.map_or_else(|| "已登录".into(), |i| i.detail_for_title(title)),
                    Some(AccountAction::Relogin),
                )
            } else if let Some(status @ LoginStatus::RefreshFailed) = &row.read_error {
                (status.detail_for_title(title), Some(AccountAction::Login))
            } else if let Some(identity) = identity.filter(|_| !needs_login) {
                (identity.detail_for_title(title), None)
            } else if let Some(method) = method.filter(|_| !needs_login && row.status.is_none()) {
                (
                    if name == title {
                        method.into()
                    } else {
                        format!("{name} · {method}")
                    },
                    None,
                )
            } else if let Some(error) = &row.read_error {
                (error.detail_for_title(title), None)
            } else if let Some((_, error)) = error {
                (error.clone(), Some(AccountAction::Retry))
            } else if needs_login {
                ("待登录".into(), Some(AccountAction::Login))
            } else {
                match status {
                    Some(LoginStatus::SignedOut) => ("未登录".into(), Some(AccountAction::Login)),
                    Some(s) => (s.detail_for_title(title), None),
                    None => ("正在读取账号…".into(), None),
                }
            };
            let is_cli = local.cli_provider.is_none() && local.cli_active_account == id;
            let home_switch = cfg!(windows) && matches!(agent, Agent::Claude | Agent::DeepSeek);
            let active = if is_cli {
                Some(true)
            } else if (*agent == Agent::Codex
                || (home_switch
                    && (matches!(status, Some(LoginStatus::SignedIn { .. }))
                        || harness.as_ref().is_some_and(|a| a.status == "signed_in"))))
                && !needs_login
                && action.is_none()
            {
                Some(false)
            } else {
                None
            };
            let action = if home_switch && !is_cli && id.is_none() && !waiting {
                Some(AccountAction::RestoreCli)
            } else {
                action.filter(|_| waiting || self.pending.is_none())
            };
            let confirming = id.is_some() && self.confirm_remove == id;
            let pressed = ui
                .push_id(id, |ui| {
                    controls::account_item(
                        ui,
                        AccountItem {
                            title,
                            detail: if confirming {
                                "将删除该账号隔离目录中的会话，保留画布记录"
                            } else {
                                &detail
                            },
                            portrait: harness.as_ref().map_or_else(
                                || row.avatar(title),
                                |account| {
                                    account.photo.map_or(
                                        AccountAvatar::Initials(title),
                                        AccountAvatar::Picture,
                                    )
                                },
                            ),
                            balance: harness.as_ref().and_then(|a| a.balance.as_ref()),
                            quota: row
                                .quota
                                .as_ref()
                                .filter(|_| enabled && !waiting && !needs_login)
                                .map(AccountQuota::report),
                            active,
                            action,
                            editable: id.is_some(),
                            removable: id.is_some() && (*agent == Agent::Codex || !is_cli),
                            confirming,
                            editing: self
                                .editing
                                .as_mut()
                                .filter(|(uid, _)| Some(*uid) == id)
                                .map(|(_, text)| text),
                        },
                    )
                })
                .inner;
            if let Some(action) = pressed {
                clicked = Some((id, action));
            }
            if waiting {
                if let Some(url) = self.pending.as_ref().and_then(|p| p.url.as_ref()) {
                    ui.hyperlink_to("打开登录页", url);
                    ui.add_space(6.0);
                }
            }
            if self.confirm_switch == Some(id) {
                ui.add_space(4.0);
                let agy = *agent == Agent::Antigravity;
                let prompt = if agy {
                    "退出当前账号会影响本机共享登录的 Antigravity 应用和 IDE。退出后将打开 Google 登录。"
                } else if id.is_some() {
                    "将更新当前用户的 CLI 配置目录，新开的终端会使用这个账号。可随时恢复原 CLI。"
                } else {
                    "将恢复原本机配置，新开的终端会使用原 CLI 账号。"
                };
                ui.weak(prompt);
                ui.add_space(5.0);
                ui.horizontal_wrapped(|ui| {
                    let label = if agy {
                        "退出并登录"
                    } else {
                        "确认切换"
                    };
                    if controls::button(
                        ui,
                        label,
                        None,
                        if agy {
                            Tone::Destructive
                        } else {
                            Tone::Primary
                        },
                    )
                    .clicked()
                    {
                        clicked = Some((id, AccountAction::ConfirmSwitch));
                    }
                    if controls::button(ui, "取消", None, Tone::Normal).clicked() {
                        clicked = Some((id, AccountAction::Keep));
                    }
                });
                ui.add_space(6.0);
            }
        }
        if let Some(balance) = harness_key {
            controls::inset_divider(ui, controls::AGENT_TEXT_INSET);
            let key_click = ui.push_id("harness_api_key", |ui| {
                controls::account_item(
                    ui,
                    AccountItem {
                        title: "本机 API Key",
                        detail: "由 DeepSeek Harness 管理",
                        portrait: AccountAvatar::Initials("API"),
                        active: None,
                        action: None,
                        quota: None,
                        balance: balance.as_ref(),
                        editable: false,
                        removable: false,
                        confirming: false,
                        editing: None,
                    },
                )
            });
            if matches!(key_click.inner, Some(AccountAction::RefreshQuota)) {
                clicked = Some((None, AccountAction::RefreshQuota));
            }
        }
        if let Some((id, action)) = clicked {
            self.confirm_remove = None;
            self.confirm_switch = None;
            self.notice = None;
            match action {
                AccountAction::Edit => {
                    if let Some(p) = local.accounts.iter().find(|p| Some(p.id) == id) {
                        let remark = self.rows[&id].remark(&p.name).unwrap_or_default();
                        self.editing = Some((p.id, remark.to_owned()));
                    }
                }
                AccountAction::Save => {
                    if let (Some((_, text)), Some(p)) = (
                        self.editing.take(),
                        local.accounts.iter_mut().find(|p| Some(p.id) == id),
                    ) {
                        changed |= self.save_remark(p, &text);
                    }
                }
                AccountAction::RefreshQuota if *agent == Agent::DeepSeek => {
                    self.refresh_harness(id)
                }
                AccountAction::RefreshQuota => self.refresh_quota(id),
                AccountAction::Switch if *agent == Agent::Codex => {
                    self.editing = None;
                    if let Some(uid) = id {
                        changed |=
                            self.manage_profile(ui.ctx(), agent, local, uid, action, busy, path);
                    }
                }
                AccountAction::Switch | AccountAction::Relogin | AccountAction::RestoreCli => {
                    self.editing = None;
                    self.confirm_switch = Some(id);
                }
                AccountAction::ConfirmSwitch => {
                    if self.pending.is_some() || busy.iter().any(|(a, _)| a == agent) {
                        self.notice = Some("此 Agent 正在使用中，完成后可切换账号。".into());
                    } else if *agent == Agent::Antigravity {
                        if let Some(path) = path {
                            self.login(ui, agent, local, path, None, true);
                        }
                    } else {
                        match account::switch_cli_home(agent, local, id) {
                            Ok(()) => {
                                self.notice = Some("CLI 配置已更新，请重新打开终端后使用。".into());
                                self.cli_error = None;
                                changed = true;
                            }
                            Err(error) => self.notice = Some(error),
                        }
                    }
                }
                AccountAction::AskRemove | AccountAction::Remove => {
                    self.editing = None;
                    if let Some(uid) = id {
                        changed |=
                            self.manage_profile(ui.ctx(), agent, local, uid, action, busy, path);
                    }
                }
                AccountAction::Keep => self.editing = None,
                AccountAction::CancelLogin => {
                    self.pending = None;
                    self.login_error = Some((id, "登录已取消".into()));
                }
                AccountAction::Login | AccountAction::Retry => {
                    if busy.iter().any(|(a, slot)| a == agent && *slot == id) {
                        self.notice = Some("此账号正在使用中，完成后可登录。".into());
                    } else if let Some(path) = path {
                        self.login(ui, agent, local, path, id, false);
                    }
                }
            }
            ui.ctx().request_repaint();
        }
        if changed {
            ui.ctx().request_repaint();
        }
        changed
    }
}
