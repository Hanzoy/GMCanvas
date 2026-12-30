use super::native::native_codex_home;
use crate::agents::{LocalOptions, Protocol, Provider};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, IsTerminal, Write},
    path::{Path, PathBuf},
};
use toml_edit::{value, Array, DocumentMut, Item, Table};

const NAME: &str = "gmcanvas_cli";
const MARKER: &str = "# GMCanvas CLI ";

// Keep the previous defaults with the managed table, so restoring them doesn't
// require a copy of the user's config or depend on the current canvas project.
#[derive(Serialize, Deserialize)]
struct Selection {
    id: String,
    previous_provider: Option<String>,
    previous_model: Option<String>,
    model: Option<String>,
}

fn config_path() -> Result<PathBuf, String> {
    Ok(native_codex_home()
        .ok_or("无法定位本机 Codex 目录")?
        .join("config.toml"))
}

fn read(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("无法读取 Codex 配置：{e}")),
    }
}

fn parse(text: &str) -> Result<DocumentMut, String> {
    text.parse()
        .map_err(|_| "无法解析 Codex 的 config.toml".into())
}

fn selection(doc: &DocumentMut) -> Result<Option<Selection>, String> {
    if doc.get("model_provider").and_then(Item::as_str) != Some(NAME) {
        return Ok(None);
    }
    let record = doc
        .get("model_providers")
        .and_then(|p| p.get(NAME))
        .and_then(Item::as_table)
        .and_then(|t| t.decor().prefix())
        .and_then(|s| s.as_str())
        .and_then(|s| s.lines().find_map(|line| line.strip_prefix(MARKER)))
        .and_then(|s| serde_json::from_str(s).ok())
        .ok_or("Codex 的 gmcanvas_cli 配置已被修改，无法读取原设置。")?;
    Ok(Some(record))
}

fn current() -> Result<Option<Selection>, String> {
    let text = read(&config_path()?)?;
    if !text.contains(NAME) {
        return Ok(None);
    }
    selection(&parse(&text)?)
}

pub(super) fn active_id() -> Result<Option<String>, String> {
    Ok(current()?.map(|s| s.id))
}

// Existing native conversations, quota probes and login jobs must never
// inherit the relay selected for newly launched command-line sessions.
pub(super) fn native_overrides(cmd: &mut tokio::process::Command) {
    if let Ok(Some(saved)) = current() {
        let provider = saved.previous_provider.as_deref().unwrap_or("openai");
        cmd.arg("-c")
            .arg(format!("model_provider={}", serde_json::json!(provider)));
        if let Some(model) = saved.previous_model {
            cmd.arg("-c")
                .arg(format!("model={}", serde_json::json!(model)));
        }
    }
}

// Codex invokes this command with a private stdout pipe. Only the active
// provider can request a credential, which is scoped to its stored origin.
pub(crate) fn serve_key() -> Result<(), String> {
    let doc = parse(&read(&config_path()?)?)?;
    let saved = selection(&doc)?.ok_or("未指定 CLI 账号")?;
    if std::io::stdout().is_terminal() || std::env::args().nth(2).as_ref() != Some(&saved.id) {
        return Err("CLI 账号已变更，请重启 Codex。".into());
    }
    let provider = Provider {
        id: saved.id,
        base_url: doc["model_providers"][NAME]
            .get("base_url")
            .and_then(Item::as_str)
            .ok_or("CLI 账号缺少地址")?
            .into(),
        has_key: true,
        ..Default::default()
    };
    let key = provider.key()?;
    writeln!(std::io::stdout().lock(), "{key}").map_err(|e| e.to_string())
}

fn set_default(doc: &mut DocumentMut, key: &str, new: Option<&str>) {
    if let Some(s) = new {
        let mut v = toml_edit::Value::from(s);
        if let Some(old) = doc.get(key).and_then(Item::as_value) {
            *v.decor_mut() = old.decor().clone();
        }
        doc[key] = Item::Value(v);
    } else {
        doc.remove(key);
    }
}

pub(crate) fn set_cli_provider(
    local: &mut LocalOptions,
    provider: Option<&Provider>,
) -> Result<(), String> {
    let path = config_path()?;
    let original = read(&path)?;
    let mut doc = parse(&original)?;
    let previous = selection(&doc)?;
    if previous.as_ref().map(|s| &s.id) != local.cli_provider.as_ref() {
        return Err("本机 CLI 配置已变化，请刷新后重试。".into());
    }
    if let Some(prev) = previous {
        set_default(
            &mut doc,
            "model_provider",
            prev.previous_provider.as_deref(),
        );
        if prev.model.is_some() && doc.get("model").and_then(Item::as_str) == prev.model.as_deref()
        {
            set_default(&mut doc, "model", prev.previous_model.as_deref());
        }
        doc["model_providers"]
            .as_table_mut()
            .ok_or("无法更新 Codex 的服务商列表")?
            .remove(NAME);
    } else if provider.is_none() {
        return Ok(());
    }
    if let Some(p) = provider {
        if p.protocol != Protocol::Responses || p.key()?.is_empty() {
            return Err("设为 Codex CLI 前，请先保存 Responses 账号的 API Key。".into());
        }
        if doc
            .get("model_providers")
            .is_some_and(|t| !t.is_table() || t.get(NAME).is_some())
        {
            return Err("已有自定义 gmcanvas_cli 配置，未覆盖原设置。".into());
        }
        let saved = Selection {
            id: p.id.clone(),
            previous_provider: doc
                .get("model_provider")
                .and_then(Item::as_str)
                .map(str::to_owned),
            previous_model: doc.get("model").and_then(Item::as_str).map(str::to_owned),
            model: (!p.model.is_empty()).then(|| p.model.clone()),
        };
        let mut table = Table::new();
        table.decor_mut().set_prefix(format!(
            "\n{MARKER}{}\n",
            serde_json::to_string(&saved).map_err(|e| e.to_string())?
        ));
        table["name"] = value("GMCanvas");
        table["base_url"] = value(p.responses_base());
        table["wire_api"] = value("responses");
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut auth = Table::new();
        auth["command"] = value(exe.to_str().ok_or("无法读取 GMCanvas 所在路径")?);
        auth["args"] = value(
            ["--codex-provider-auth", &p.id]
                .into_iter()
                .collect::<Array>(),
        );
        table["auth"] = Item::Table(auth);
        if !doc.contains_key("model_providers") {
            let mut providers = Table::new();
            providers.set_implicit(true);
            doc["model_providers"] = Item::Table(providers);
        }
        doc["model_providers"][NAME] = Item::Table(table);
        set_default(&mut doc, "model_provider", Some(NAME));
        if saved.model.is_some() {
            set_default(&mut doc, "model", saved.model.as_deref());
        }
    }
    let dir = path.parent().unwrap();
    if path.is_symlink() {
        return Err("Codex 配置是符号链接，未修改原文件。".into());
    }
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    file.write_all(doc.to_string().as_bytes())
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    if read(&path)? != original {
        return Err("Codex 配置正在被其他程序修改，请稍后重试。".into());
    }
    file.persist(path)
        .map_err(|e| format!("无法更新 Codex 配置：{}", e.error))?;
    local.cli_provider = provider.map(|p| p.id.clone());
    Ok(())
}
