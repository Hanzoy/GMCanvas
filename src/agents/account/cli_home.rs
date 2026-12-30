//! Select an isolated login for new Windows terminals. The CLI still owns all
//! credentials. Only the location of its configuration directory changes.
use crate::agents::{Agent, LocalOptions};
use std::path::PathBuf;
use tokio::process::Command;
use uuid::Uuid;

fn variable(agent: &Agent) -> Option<&'static str> {
    match agent {
        Agent::Claude => Some("CLAUDE_CONFIG_DIR"),
        Agent::DeepSeek => Some("DSH_HOME"),
        _ => None,
    }
}

// The native row must keep pointing to the original login even if GMCanvas
// was restarted from a terminal that already inherits a managed account.
pub(crate) fn original_home(agent: &Agent) -> Option<PathBuf> {
    use std::sync::OnceLock;
    static CLAUDE: OnceLock<Option<PathBuf>> = OnceLock::new();
    static DSH: OnceLock<Option<PathBuf>> = OnceLock::new();
    let name = variable(agent)?;
    let cache = if *agent == Agent::Claude {
        &CLAUDE
    } else {
        &DSH
    };
    cache
        .get_or_init(|| {
            let path = PathBuf::from(std::env::var_os(name).filter(|v| !v.is_empty())?);
            #[cfg(windows)]
            if win::managed_id(agent, &path).is_some() {
                return win::backup(agent).ok()?.native;
            }
            Some(path)
        })
        .clone()
}

pub(super) fn native_env(cmd: &mut Command, agent: &Agent) {
    if let Some(name) = variable(agent) {
        if let Some(home) = original_home(agent) {
            cmd.env(name, home);
        } else {
            cmd.env_remove(name);
        }
    }
}

pub(crate) fn reconcile_cli_home(agent: &Agent, local: &mut LocalOptions) -> Result<bool, String> {
    let Some(_name) = variable(agent) else {
        return Ok(false);
    };
    #[cfg(windows)]
    let selected = win::read(_name)?.and_then(|v| win::managed_id(agent, v.path.as_ref()));
    #[cfg(not(windows))]
    let selected = None;
    let changed = local.cli_active_account != selected;
    local.cli_active_account = selected;
    Ok(changed)
}

pub(crate) fn switch_cli_home(
    agent: &Agent,
    local: &mut LocalOptions,
    id: Option<Uuid>,
) -> Result<(), String> {
    let name = variable(agent).ok_or("此 Agent 不支持切换配置目录")?;
    #[cfg(windows)]
    {
        win::switch(agent, name, local, id)?;
        local.cli_active_account = id;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (name, local, id);
        Err("仅 Windows 支持修改本机 CLI 配置目录".into())
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::agents::account::{isolated_home, native::managed_root};
    use serde::{Deserialize, Serialize};
    use std::{fs, io::Write, path::Path, ptr};
    use windows_sys::Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{
            RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_EXPAND_SZ,
            REG_SZ, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
        },
        UI::WindowsAndMessaging::{
            SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
        },
    };

    const BACKUP: &str = ".gmc-original-cli.json";
    const CHANGED: &str = "本机 CLI 配置已变化，请刷新后重试";
    const ENV: *const u16 = windows_sys::w!("Environment");

    #[derive(Serialize, Deserialize, PartialEq)]
    pub(super) struct Value {
        pub path: String,
        expandable: bool,
    }

    #[derive(Serialize, Deserialize)]
    pub(super) struct Backup {
        // Keep registry text and type verbatim, including unexpanded %variables%.
        previous: Option<Value>,
        pub native: Option<PathBuf>,
    }

    pub(super) fn managed_id(agent: &Agent, path: &Path) -> Option<Uuid> {
        let id = Uuid::parse_str(path.file_name()?.to_str()?).ok()?;
        let root = managed_root(agent).ok()?;
        let parent = path.parent()?;
        (parent == root || same_file::is_same_file(parent, &root).unwrap_or(false)).then_some(id)
    }

    pub(super) fn backup(agent: &Agent) -> Result<Backup, String> {
        let path = managed_root(agent)?.join(BACKUP);
        fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or_else(|| "找不到原 CLI 配置目录记录，未改动用户环境变量".into())
    }

    pub(super) fn read(name: &str) -> Result<Option<Value>, String> {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let mut units = vec![0u16; 32768];
        let mut bytes = (units.len() * 2) as u32;
        let mut kind = 0;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                ENV,
                name.as_ptr(),
                RRF_NOEXPAND | RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                &mut kind,
                units.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != 0 {
            return Err(format!("无法读取 CLI 用户环境变量：错误 {status}"));
        }
        units.truncate((bytes / 2) as usize);
        if units.pop() != Some(0) || units.contains(&0) {
            return Err("CLI 环境变量格式异常，未修改".into());
        }
        Ok(Some(Value {
            path: String::from_utf16(&units).map_err(|_| "无法读取 CLI 配置目录")?,
            expandable: kind == REG_EXPAND_SZ,
        }))
    }

    fn write(name: &str, value: Option<&Value>) -> Result<(), String> {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let status = if let Some(v) = value {
            let kind = if v.expandable { REG_EXPAND_SZ } else { REG_SZ };
            let data: Vec<u16> = v.path.encode_utf16().chain([0]).collect();
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    ENV,
                    name.as_ptr(),
                    kind,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            }
        } else {
            unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, ENV, name.as_ptr()) }
        };
        if status != 0 {
            return Err(format!("无法更新 CLI 用户环境变量：错误 {status}"));
        }
        // Broadcasting can block on another application's window.
        std::thread::spawn(|| unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                ENV as isize,
                SMTO_ABORTIFHUNG,
                250,
                ptr::null_mut(),
            );
        });
        Ok(())
    }

    pub(super) fn switch(
        agent: &Agent,
        name: &str,
        local: &LocalOptions,
        id: Option<Uuid>,
    ) -> Result<(), String> {
        let root = managed_root(agent)?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(".gmc-cli.lock"))
            .map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|_| "其他窗口正在切换 CLI 账号")?;
        let current = read(name)?;
        let active = current
            .as_ref()
            .and_then(|v| managed_id(agent, v.path.as_ref()));
        if active != local.cli_active_account {
            return Err(CHANGED.into());
        }
        if id == active {
            return Ok(());
        }
        // Do not switch away from an active profile if the original settings
        // are no longer recoverable.
        let saved = active.map(|_| backup(agent)).transpose()?;
        let next = if let Some(id) = id {
            if !local.accounts.iter().any(|p| p.id == id && !p.needs_login) {
                return Err("请选择已登录的账号".into());
            }
            let home = isolated_home(agent, id)?;
            if !home.is_dir() || home.is_symlink() {
                return Err("账号配置目录已变化，请重新登录".into());
            }
            Some(Value {
                path: home.to_str().ok_or("无法读取账号配置目录")?.into(),
                expandable: false,
            })
        } else {
            saved.and_then(|s| s.previous)
        };
        // Commit the original value before the first switch. Switching between
        // managed accounts never replaces it. The registry identifies the active
        // directory even if the app exits before its own settings are saved.
        let expected = if active.is_none() {
            let original = Backup {
                previous: current,
                native: original_home(agent),
            };
            let mut file = tempfile::NamedTempFile::new_in(&root).map_err(|e| e.to_string())?;
            let bytes = serde_json::to_vec(&original).map_err(|e| e.to_string())?;
            file.write_all(&bytes)
                .and_then(|_| file.as_file().sync_all())
                .map_err(|e| e.to_string())?;
            file.persist(root.join(BACKUP))
                .map_err(|e| e.error.to_string())?;
            original.previous
        } else {
            current
        };
        if read(name)? != expected {
            return Err(CHANGED.into());
        }
        write(name, next.as_ref())
    }
}
