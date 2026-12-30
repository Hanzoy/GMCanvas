use super::{AccountIdentity, Agent, Profile};
use crate::agents::LocalOptions;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const AUTH: &str = "auth.json";
const PARKED: &str = ".auth.gmc-moving";
const JOURNAL: &str = ".gmc-cli-switch.json";

pub(super) fn plan_name(plan: Option<&str>) -> &'static str {
    match plan {
        Some("free") => "ChatGPT Free",
        Some("go") => "ChatGPT Go",
        Some("plus") => "ChatGPT Plus",
        Some("pro") => "ChatGPT Pro",
        Some("prolite" | "pro_lite") => "ChatGPT Pro Lite",
        Some("team") => "ChatGPT Team",
        Some("business") => "ChatGPT Business",
        Some("enterprise") => "ChatGPT Enterprise",
        Some("edu") => "ChatGPT Edu",
        _ => "ChatGPT",
    }
}

fn value(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|v| !v.is_empty())
}

fn claims(token: &Value) -> Option<Value> {
    let payload = value(token)?.split('.').nth(1)?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?).ok()
}

// The expiry is only a scheduling hint. Codex owns the refresh grant and its rotation.
pub(super) fn access_expiry(home: Option<&Path>) -> Option<u64> {
    let dir = home.map(Path::to_owned).or_else(|| file_home().ok())?;
    let doc: Value = serde_json::from_slice(&fs::read(dir.join(AUTH)).ok()?).ok()?;
    if !matches!(doc["auth_mode"].as_str(), None | Some("chatgpt")) {
        return None;
    }
    claims(&doc["tokens"]["access_token"])?["exp"].as_u64()
}

fn identity(doc: &Value) -> Option<AccountIdentity> {
    let tokens = &doc["tokens"];
    let claims: Vec<Value> = ["id_token", "access_token"]
        .iter()
        .filter_map(|field| claims(&tokens[*field]))
        .collect();
    let auth = "https://api.openai.com/auth";
    let account = claims
        .iter()
        .find_map(|c| value(&c[auth]["chatgpt_account_id"]))
        .or_else(|| value(&tokens["account_id"]));
    let subject = claims.iter().find_map(|c| value(&c["sub"]));
    if doc["auth_mode"] != "apikey" {
        if let (Some(account), Some(subject)) = (account, subject) {
            return Some(AccountIdentity {
                key: Some(format!("chatgpt:{account}:{subject}")),
                email: claims
                    .iter()
                    .find_map(|c| {
                        value(&c["email"])
                            .or_else(|| value(&c["https://api.openai.com/profile"]["email"]))
                    })
                    .map(str::to_owned),
                method: plan_name(
                    claims
                        .iter()
                        .find_map(|c| value(&c[auth]["chatgpt_plan_type"])),
                )
                .into(),
            });
        }
    }
    let key = value(&doc["OPENAI_API_KEY"])?;
    let hash = format!("{:x}", Sha256::digest(key.as_bytes()));
    Some(AccountIdentity {
        key: Some(format!("apikey:{}", &hash[..16])),
        email: None,
        method: "OpenAI API Key".into(),
    })
}

enum DiskIdentity {
    Absent,
    Unknown,
    Known(AccountIdentity),
}

fn inspect(path: &Path) -> Result<DiskIdentity, String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(DiskIdentity::Absent),
        Err(e) => return Err(e.to_string()),
        Ok(m) if !m.file_type().is_file() => return Err("凭据路径不是普通文件".into()),
        Ok(_) => {}
    }
    let doc = fs::read(path).map_err(|e| e.to_string())?;
    Ok(serde_json::from_slice(&doc)
        .ok()
        .as_ref()
        .and_then(identity)
        .map_or(DiskIdentity::Unknown, DiskIdentity::Known))
}

const UNKNOWN_AUTH: &str = "无法识别凭据身份，请使用文件模式登录 Codex 后刷新";
pub(super) fn read_identity(path: &Path) -> Result<Option<AccountIdentity>, String> {
    match inspect(path)? {
        DiskIdentity::Absent => Ok(None),
        DiskIdentity::Known(ident) => Ok(Some(ident)),
        DiskIdentity::Unknown => Err(UNKNOWN_AUTH.into()),
    }
}

pub(crate) fn native_codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".codex")))
}

// Only the file backend can participate in a file handoff. An existing
// auth.json can be a stale fallback when the CLI uses its system keychain.
fn configured_file_home() -> Result<Option<PathBuf>, String> {
    let home = native_codex_home().ok_or("无法定位本机 Codex 目录")?;
    #[derive(Deserialize)]
    struct Config {
        cli_auth_credentials_store: Option<String>,
    }
    match fs::read_to_string(home.join("config.toml")) {
        Ok(text) => {
            let cfg: Config =
                toml::from_str(&text).map_err(|_| "无法读取本机 Codex 的凭据存储设置")?;
            if cfg
                .cli_auth_credentials_store
                .as_deref()
                .is_some_and(|v| v != "file")
            {
                return Ok(None);
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    Ok(Some(home))
}

const UNSUPPORTED_STORE: &str = "当前使用系统或自动凭据存储，本机切换仅支持 Codex 文件凭据";
pub(super) fn file_home() -> Result<PathBuf, String> {
    configured_file_home()?.ok_or_else(|| UNSUPPORTED_STORE.into())
}

pub(super) fn managed_root(agent: &Agent) -> Result<PathBuf, String> {
    if !matches!(agent, Agent::Codex | Agent::Claude | Agent::DeepSeek) {
        return Err("此插件自行管理账号".into());
    }
    Ok(eframe::storage_dir("GMCanvas")
        .ok_or("无法定位 GMCanvas 的数据目录")?
        .join("accounts")
        .join(agent.id()))
}

// Resolve existing parents too, since a newly added profile need not have a directory yet.
fn resolved(p: &Path) -> io::Result<PathBuf> {
    match p.canonicalize() {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let leaf = p.file_name().ok_or(e)?;
            Ok(resolved(p.parent().unwrap_or(p))?.join(leaf))
        }
        r => r,
    }
}

pub(crate) fn isolated_home(agent: &Agent, id: Uuid) -> Result<PathBuf, String> {
    let root = managed_root(agent)?;
    let path = root.join(id.to_string());
    let resolve = |p: &Path| resolved(p).map_err(|e| e.to_string());
    let actual = resolve(&path)?;
    if actual != resolve(&root)?.join(id.to_string()) {
        return Err("账号目录已被重定向，无法操作".into());
    }
    if *agent == Agent::Codex {
        let native = resolve(&native_codex_home().ok_or("无法定位本机 Codex 目录")?)?;
        if actual.starts_with(&native) || native.starts_with(&actual) {
            return Err("本机与隔离账号目录重叠或路径已重定向，无法操作".into());
        }
    }
    Ok(path)
}

pub(crate) fn effective_home(
    agent: &Agent,
    local: &LocalOptions,
    id: Option<Uuid>,
) -> Result<Option<PathBuf>, String> {
    if *agent == Agent::Codex && id == local.cli_active_account {
        return Ok(None);
    }
    id.map(|id| managed_root(agent).map(|root| root.join(id.to_string())))
        .transpose()
}

pub(crate) fn request_home(
    agent: &Agent,
    local: &LocalOptions,
    id: Option<Uuid>,
) -> Result<Option<PathBuf>, String> {
    let home = effective_home(agent, local, id)?;
    if let (Agent::DeepSeek | Agent::Claude, Some(id)) = (agent, id) {
        return isolated_home(agent, id).map(Some);
    }
    if let (Agent::Codex, Some(id)) = (agent, id) {
        let profile = local
            .accounts
            .iter()
            .find(|p| p.id == id)
            .ok_or("所选账号已被移除")?;
        let dir = if home.is_some() {
            isolated_home(agent, id)?
        } else {
            file_home()?
        };
        let actual = read_identity(&dir.join(AUTH))?.ok_or("所选账号已退出，请先登录")?;
        if profile.identity_key.is_none() || profile.identity_key != actual.key {
            return Err("所选账号身份已变化，请刷新账号列表后重试".into());
        }
    }
    Ok(home)
}

fn directory(path: &Path) -> io::Result<()> {
    let mut dir = fs::DirBuilder::new();
    dir.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.create(path)
}

fn lock(dir: &Path) -> Result<File, String> {
    directory(dir).map_err(|e| e.to_string())?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(dir.join("auth.lock"))
        .map_err(|e| e.to_string())?;
    file.try_lock()
        .map_err(|_| "Codex 正在更新凭据，请稍后重试".to_owned())?;
    Ok(file)
}

fn key(path: &Path) -> Result<Option<String>, String> {
    Ok(read_identity(path)?.and_then(|v| v.key))
}

fn io_error(e: io::Error) -> String {
    format!("无法移交 Codex 凭据：{e}")
}

// Both home locks are held. The parked source is the recovery copy until the
// destination is published, even across volumes. It is never a CLI auth.json.
fn transfer(from: &Path, to: &Path, expected: &str) -> Result<(), String> {
    let src = from.join(AUTH);
    let parked = from.join(PARKED);
    let dst = to.join(AUTH);
    let src_key = key(&src)?;
    let parked_key = key(&parked)?;
    if let Some(dst_key) = key(&dst)? {
        if dst_key != expected || src_key.is_some() {
            return Err("目标位置已有其他凭据，已停止移交".into());
        }
        if parked_key.as_deref() == Some(expected) {
            fs::remove_file(&parked).map_err(io_error)?;
        } else if parked_key.is_some() {
            return Err("待恢复的凭据身份已变化".into());
        }
        return Ok(());
    }
    match (src_key.as_deref(), parked_key.as_deref()) {
        (Some(k), None) if k == expected => fs::rename(&src, &parked).map_err(io_error)?,
        (None, Some(k)) if k == expected => {}
        _ => return Err("账号文件缺失或身份已变化，已停止移交".into()),
    }
    match fs::rename(&parked, &dst) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::CrossesDevices => {
            let mut temp = tempfile::NamedTempFile::new_in(to).map_err(io_error)?;
            io::copy(
                &mut File::open(&parked).map_err(io_error)?,
                temp.as_file_mut(),
            )
            .map_err(io_error)?;
            temp.as_file().sync_all().map_err(io_error)?;
            temp.persist_noclobber(&dst)
                .map_err(|e| io_error(e.error))?;
            fs::remove_file(&parked).map_err(io_error)
        }
        Err(e) => Err(io_error(e)),
    }
}

#[derive(Serialize, Deserialize)]
struct Handoff {
    previous: Option<(Uuid, String)>,
    target: (Uuid, String),
}

// Replay a handoff after process exit. The journal stores profile IDs and
// identity keys, never tokens. A different external login is never overwritten.
fn finish(native: &Path, op: &Handoff, begin: bool) -> Result<(), String> {
    let target = isolated_home(&Agent::Codex, op.target.0)?;
    let _target = lock(&target)?;
    let prev = op
        .previous
        .as_ref()
        .map(|(id, k)| {
            let dir = isolated_home(&Agent::Codex, *id)?;
            let guard = lock(&dir)?;
            Ok::<_, String>((dir, k.as_str(), guard))
        })
        .transpose()?;
    if begin {
        if key(&target.join(AUTH))?.as_ref() != Some(&op.target.1) {
            return Err("目标账号凭据缺失或已变化".into());
        }
        if let Some((dir, _, _)) = &prev {
            if dir.join(AUTH).try_exists().map_err(io_error)? {
                return Err("旧账号的隔离目录已含有凭据，已取消切换".into());
            }
        }
        let mut file = tempfile::NamedTempFile::new_in(native).map_err(io_error)?;
        serde_json::to_writer(file.as_file_mut(), op).map_err(|e| e.to_string())?;
        file.as_file().sync_all().map_err(io_error)?;
        file.persist_noclobber(native.join(JOURNAL))
            .map_err(|e| io_error(e.error))?;
    }
    let publish = || -> Result<(), String> {
        let already_active = key(&native.join(AUTH))?.as_ref() == Some(&op.target.1);
        if !already_active {
            if let Some((dir, expected, _)) = &prev {
                transfer(native, dir, expected)?;
            }
        }
        transfer(&target, native, &op.target.1)?;
        fs::remove_file(native.join(JOURNAL)).map_err(io_error)
    };
    let Err(error) = publish() else { return Ok(()) };
    if begin {
        let restore = || -> Result<(), String> {
            if key(&native.join(AUTH))?.as_ref() == Some(&op.target.1) {
                return Err(error.clone());
            }
            restore_parked(&target, &op.target.1)?;
            if let Some((dir, expected, _)) = &prev {
                restore_parked(native, expected)?;
                if key(&native.join(AUTH))?.as_deref() != Some(expected) {
                    transfer(dir, native, expected)?;
                }
            }
            fs::remove_file(native.join(JOURNAL)).map_err(io_error)
        };
        if restore().is_ok() {
            return Err(error);
        }
    }
    Err(format!("{error}。凭据移交记录已保留，请刷新以恢复。"))
}

fn recover(native: &Path) -> Result<(), String> {
    let bytes = match fs::read(native.join(JOURNAL)) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_error(e)),
    };
    let op = serde_json::from_slice(&bytes).map_err(|_| "凭据移交记录无法读取")?;
    finish(native, &op, false)
}

fn profile(id: Uuid, ident: &AccountIdentity) -> Profile {
    Profile {
        id,
        name: ident.email.clone().unwrap_or_else(|| ident.method.clone()),
        needs_login: false,
        identity_key: ident.key.clone(),
        method: Some(ident.method.clone()),
    }
}

// Legacy imports may contain the same refresh grant under several UUIDs.
// Different refresh tokens can belong to independent logins; preserve both.
fn same_grant(first: Uuid, next: Uuid, expected: &str) -> Result<bool, String> {
    let a = isolated_home(&Agent::Codex, first)?;
    let b = isolated_home(&Agent::Codex, next)?;
    let _a = lock(&a)?;
    let _b = lock(&b)?;
    let read = |dir: &Path| -> Result<Value, String> {
        let doc = fs::read(dir.join(AUTH)).map_err(io_error)?;
        let v = serde_json::from_slice(&doc).map_err(|_| "凭据正在更新")?;
        if identity(&v).and_then(|i| i.key).as_deref() != Some(expected) {
            return Err("账号正在变化，请刷新".into());
        }
        Ok(v)
    };
    let (first, second) = (read(&a)?, read(&b)?);
    let credential = |v: &Value| {
        value(&v["tokens"]["refresh_token"])
            .or_else(|| value(&v["OPENAI_API_KEY"]))
            .map(|k| Sha256::digest(k.as_bytes()))
    };
    let same =
        first == second || credential(&first).is_some_and(|k| Some(k) == credential(&second));
    if same {
        fs::remove_file(b.join(AUTH)).map_err(io_error)?;
    }
    Ok(same)
}

fn reconcile(local: &mut LocalOptions, active: Option<AccountIdentity>) -> Result<bool, String> {
    let mut changed = false;
    // A process exit between a successful transfer and the settings save can
    // leave an account directory which hasn't reached the saved index yet.
    let managed = managed_root(&Agent::Codex)?;
    if let Ok(dirs) = fs::read_dir(&managed) {
        for item in dirs.flatten() {
            let Some(id) = item
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<Uuid>().ok())
            else {
                continue;
            };
            if local.accounts.iter().any(|p| p.id == id) {
                continue;
            }
            let dir = isolated_home(&Agent::Codex, id)?;
            if let Ok(Some(info)) = read_identity(&dir.join(AUTH)) {
                local.accounts.push(profile(id, &info));
                changed = true;
            }
        }
    }
    let mut candidates = Vec::new();
    let mut isolated_keys = std::collections::BTreeMap::<String, Vec<Uuid>>::new();
    let mut duplicates = Vec::new();
    for p in &mut local.accounts {
        if p.needs_login && p.identity_key.is_none() {
            continue;
        }
        let dir = isolated_home(&Agent::Codex, p.id)?;
        let isolated = read_identity(&dir.join(AUTH));
        let missing = matches!(isolated, Ok(None));
        match isolated {
            Ok(Some(info)) if p.identity_key.is_none() || p.identity_key == info.key => {
                if p.identity_key != info.key
                    || p.method.as_ref() != Some(&info.method)
                    || p.needs_login
                {
                    p.identity_key = info.key;
                    p.method = Some(info.method);
                    p.needs_login = false;
                    changed = true;
                }
            }
            Ok(None) => {}
            // An unrelated or malformed file cannot rebind an existing chat.
            // Leave this file untouched; other profiles can still be managed.
            _ => {
                changed |= !p.needs_login;
                p.needs_login = true;
                continue;
            }
        }
        if active.as_ref().is_some_and(|a| a.key == p.identity_key) {
            candidates.push(p.id);
        } else if !missing {
            if let Some(k) = &p.identity_key {
                let ids = isolated_keys.entry(k.clone()).or_default();
                let mut same = false;
                for &other in ids.iter() {
                    if same_grant(other, p.id, k)? {
                        same = true;
                        break;
                    }
                }
                if same {
                    duplicates.push(p.id);
                } else {
                    ids.push(p.id);
                }
            }
        } else if missing && !p.needs_login {
            p.needs_login = true;
            changed = true;
        }
    }
    if !duplicates.is_empty() {
        local.accounts.retain(|p| !duplicates.contains(&p.id));
        changed = true;
    }
    let mut current = None;
    if let Some(active) = active {
        let id = local
            .cli_active_account
            .filter(|id| candidates.contains(id))
            .or_else(|| candidates.first().copied())
            .unwrap_or_else(Uuid::new_v4);
        for duplicate in &candidates {
            let dir = isolated_home(&Agent::Codex, *duplicate)?;
            if dir.join(AUTH).try_exists().map_err(io_error)? {
                let _guard = lock(&dir)?;
                if key(&dir.join(AUTH))? != active.key {
                    return Err("账号正在变化，请刷新".into());
                }
                fs::remove_file(dir.join(AUTH)).map_err(io_error)?;
                changed = true;
            }
        }
        if let Some(p) = local.accounts.iter_mut().find(|p| p.id == id) {
            if p.needs_login {
                p.needs_login = false;
                changed = true;
            }
            if p.method.as_ref() != Some(&active.method) {
                p.method = Some(active.method.clone());
                changed = true;
            }
        } else {
            local.accounts.push(profile(id, &active));
            changed = true;
        }
        local
            .accounts
            .retain(|p| p.id == id || !candidates.contains(&p.id));
        changed |= candidates.len() > 1;
        current = Some(id);
    }
    changed |= local.cli_active_account != current;
    local.cli_active_account = current;
    Ok(changed)
}

pub(crate) fn reconcile_native_cli(local: &mut LocalOptions) -> Result<bool, String> {
    let provider = super::cli_provider::active_id()?;
    let provider_changed = local.cli_provider != provider;
    local.cli_provider = provider;
    let Some(native) = configured_file_home()? else {
        local.cli_active_account = None;
        return Err(UNSUPPORTED_STORE.into());
    };
    let _guard = lock(&native)?;
    recover(&native)?;
    let active = match inspect(&native.join(AUTH))? {
        DiskIdentity::Absent => None,
        DiskIdentity::Known(info) => Some(info),
        DiskIdentity::Unknown => {
            local.cli_active_account = None;
            return Err(UNKNOWN_AUTH.into());
        }
    };
    let mut next = local.clone();
    let changed = reconcile(&mut next, active)?;
    if changed {
        *local = next;
    }
    Ok(changed || provider_changed)
}

pub(crate) fn switch_native_cli(local: &mut LocalOptions, id: Uuid) -> Result<(), String> {
    switch_login(local, id)?;
    if local.cli_provider.is_some() {
        super::set_cli_provider(local, None)?;
    }
    Ok(())
}

fn switch_login(local: &mut LocalOptions, id: Uuid) -> Result<(), String> {
    let native = file_home()?;
    let _guard = lock(&native)?;
    recover(&native)?;
    let mut next = local.clone();
    reconcile(&mut next, read_identity(&native.join(AUTH))?)?;
    if next.cli_active_account == Some(id) {
        *local = next;
        return Ok(());
    }
    let p = next
        .accounts
        .iter()
        .find(|p| p.id == id && !p.needs_login)
        .ok_or("目标账号需要重新登录")?;
    let target = isolated_home(&Agent::Codex, id)?;
    let target_key = key(&target.join(AUTH))?
        .filter(|k| Some(k) == p.identity_key.as_ref())
        .ok_or("目标账号凭据缺失或已变化")?;
    let previous = next
        .cli_active_account
        .map(|prev| {
            key(&native.join(AUTH))?
                .map(|k| (prev, k))
                .ok_or_else(|| "本机账号已退出".to_string())
        })
        .transpose()?;
    let op = Handoff {
        previous,
        target: (id, target_key),
    };
    finish(&native, &op, true)?;
    next.cli_active_account = Some(id);
    *local = next;
    Ok(())
}

fn restore_parked(dir: &Path, expected: &str) -> Result<(), String> {
    let parked = dir.join(PARKED);
    if let Some(found) = key(&parked)? {
        if found != expected || dir.join(AUTH).try_exists().map_err(io_error)? {
            return Err("待恢复凭据身份已变化".into());
        }
        fs::rename(parked, dir.join(AUTH)).map_err(io_error)?;
    }
    Ok(())
}

pub(crate) fn logout_native_cli(
    local: &mut LocalOptions,
    id: Uuid,
    cli: Option<&Path>,
) -> Result<(), String> {
    let native = file_home()?;
    let _guard = lock(&native)?;
    recover(&native)?;
    let p = local
        .accounts
        .iter()
        .find(|p| p.id == id)
        .ok_or("账号已移除")?;
    if local.cli_active_account != Some(id)
        || p.identity_key.is_none()
        || key(&native.join(AUTH))? != p.identity_key
    {
        return Err("本机 CLI 账号已变化，请刷新后重试".into());
    }
    if let Some(cli) = cli {
        // Detach the confirmed login under the native lock. The logout process
        // can then revoke only that session, even if a terminal logs in again.
        let home = tempfile::Builder::new()
            .prefix(".gmc-logout-")
            .tempdir_in(&native)
            .map_err(io_error)?;
        fs::rename(native.join(AUTH), home.path().join(AUTH)).map_err(io_error)?;
        let cli = cli.to_owned();
        let _ = std::thread::Builder::new()
            .name("codex-logout".into())
            .spawn(move || {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    rt.block_on(async {
                        let mut command =
                            super::probe_command(&cli, &Agent::Codex, Some(home.path()));
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_secs(3),
                            command.arg("logout").status(),
                        )
                        .await;
                    });
                }
            });
    } else {
        fs::remove_file(native.join(AUTH)).map_err(io_error)?;
    }
    local.cli_active_account = None;
    Ok(())
}
