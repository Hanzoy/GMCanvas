use super::{
    account::{cli_command, refresh_if_due},
    acp, Activity, ActivityKind, ActivityStatus, Agent, Plugin, Progress, Reply, Request, Steer,
};
use serde_json::Value;
use std::{
    env,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::{mpsc, oneshot},
};

mod canvas_mcp;
mod codex;
mod other;
mod progress;
pub(crate) use canvas_mcp::serve_canvas_mcp;
pub(crate) use progress::redact;

pub fn find_executable(name: &str, plugin: Option<&Plugin>) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.is_absolute() {
        #[cfg(windows)]
        if plugin.is_none() && path.file_name()?.eq_ignore_ascii_case("dsh.cmd") {
            return dsh_in(path.parent()?);
        }
        return executable(path).then(|| path.to_owned());
    }
    if path.components().count() != 1 {
        return None;
    }
    for dir in
        env::split_paths(&env::var_os("PATH").unwrap_or_default()).filter(|p| p.is_absolute())
    {
        let file = dir.join(name);
        #[cfg(windows)]
        {
            let file = if file.extension().is_none() {
                file.with_extension("exe")
            } else {
                file
            };
            if executable(&file) {
                return Some(file);
            }
            if name == "dsh" && plugin.is_none() {
                if let Some(path) = dsh_in(&dir) {
                    return Some(path);
                }
            }
            // npm places a script shim on PATH and keeps the native program inside the package.
            let fallback = match (plugin, name) {
                (Some(p), cmd) if p.command == cmd => p.windows_path.as_deref(),
                (None, "claude") => Some("node_modules/@anthropic-ai/claude-code/bin/claude.exe"),
                (None, "codex") if cfg!(target_arch = "aarch64") => Some("node_modules/@openai/codex/node_modules/@openai/codex-win32-arm64/vendor/aarch64-pc-windows-msvc/bin/codex.exe"),
                (None, "codex") => Some("node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe"),
                _ => None,
            };
            if let Some(path) = fallback {
                let native = dir.join(path);
                if executable(&native) {
                    return Some(native);
                }
            }
        }
        #[cfg(not(windows))]
        if executable(&file) {
            return Some(file);
        }
    }
    if name == "dsh" && plugin.is_none() {
        #[cfg(windows)]
        return installed_dsh();
        #[cfg(unix)]
        {
            let file = PathBuf::from(env::var_os("HOME")?).join(".local/bin/dsh");
            return [file, PathBuf::from("/usr/local/bin/dsh")]
                .into_iter()
                .find(|p| executable(p));
        }
    }
    // A desktop process can still have the PATH from before agy was installed.
    if name == "agy" && plugin.is_none() {
        #[cfg(windows)]
        let file = PathBuf::from(env::var_os("LOCALAPPDATA")?).join("agy/bin/agy.exe");
        #[cfg(unix)]
        let file = PathBuf::from(env::var_os("HOME")?).join(".local/bin/agy");
        return executable(&file).then_some(file);
    }
    None
}

#[cfg(windows)]
fn dsh_in(dir: &Path) -> Option<PathBuf> {
    // Resolve the official launchers without executing a shell or parsing a batch file.
    if dir.ends_with("resources/runtime/cli/bin") && dir.join("dsh.cmd").is_file() {
        let root = dir.ancestors().nth(4)?;
        let exe = root.join("DeepSeek Harness.exe");
        return (executable(&exe) && root.join("resources/app.asar").is_file()).then_some(exe);
    }
    let script = dir.join("node_modules/@deepseek-ai/dsh/lib/bin.js");
    (script.is_file() && find_executable("node", None).is_some()).then_some(script)
}

#[cfg(windows)]
fn installed_dsh() -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr};
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
    };
    // Desktop bundles dsh even when the optional PATH registration is disabled.
    let key = windows_sys::w!(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\1bf39983-50d0-5fe0-9ef4-cece76f67c5e"
    );
    let mut path = vec![0u16; 32768];
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .find_map(|hive| {
            let mut bytes = (path.len() * 2) as u32;
            let status = unsafe {
                RegGetValueW(
                    hive,
                    key,
                    windows_sys::w!("InstallLocation"),
                    RRF_RT_REG_SZ,
                    ptr::null_mut(),
                    path.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            if status != 0 || bytes < 4 {
                return None;
            }
            let root = PathBuf::from(OsString::from_wide(&path[..bytes as usize / 2 - 1]));
            root.is_absolute()
                .then(|| root.join("resources/runtime/cli/bin"))
                .and_then(|dir| dsh_in(&dir))
        })
}

#[cfg(windows)]
pub(super) fn dsh_command(path: &Path) -> Command {
    if path
        .file_name()
        .is_some_and(|f| f.eq_ignore_ascii_case("DeepSeek Harness.exe"))
    {
        // Match Desktop's bundled dsh.cmd. The CLI entry is inside Electron's ASAR.
        let mut cmd = Command::new(path);
        cmd.env("ELECTRON_RUN_AS_NODE", "1")
            .arg("--expose-internals")
            .arg(path.with_file_name(
                "resources/app.asar/dsh/node_modules/@deepseek-ai/dsh-desktop-host/lib/cli.js",
            ));
        return cmd;
    }
    if path.ends_with("@deepseek-ai/dsh/lib/bin.js") {
        if let Some(node) = find_executable("node", None) {
            let mut cmd = Command::new(node);
            cmd.arg(path);
            return cmd;
        }
    }
    Command::new(path)
}

fn executable(path: &Path) -> bool {
    #[cfg(windows)]
    {
        path.is_file()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("exe") || s.eq_ignore_ascii_case("com"))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
}

pub(crate) async fn cli_version(path: PathBuf, agent: Agent) -> Result<String, String> {
    let mut cmd = cli_command(&path, &agent, None);
    cmd.arg("--version")
        .current_dir(env::temp_dir())
        .stdin(Stdio::null());
    let out = tokio::time::timeout(std::time::Duration::from_secs(4), cmd.output())
        .await
        .map_err(|_| "读取版本超时".to_owned())?
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        for bytes in [&out.stdout, &out.stderr] {
            for token in String::from_utf8_lossy(bytes).split_whitespace() {
                let version = token.trim_start_matches('v');
                if version
                    .split('.')
                    .take(2)
                    .filter(|s| s.parse::<u32>().is_ok())
                    .count()
                    == 2
                    && version
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
                {
                    return Ok(format!("v{version}"));
                }
            }
        }
    }
    Err("未报告版本".into())
}

// A fresh CODEX_HOME has no Windows sandbox. Without one, the CLI can silently
// reduce workspace-write to read-only. Keep an existing sandbox choice intact.
#[cfg(windows)]
fn windows_workspace(cmd: &mut Command, req: &Request) {
    let Some(home) = req
        .account_home
        .clone()
        .or_else(super::account::native_codex_home)
    else {
        return;
    };
    match std::fs::read_to_string(home.join("config.toml")) {
        Ok(text) => {
            let Ok(config) = toml::from_str::<toml::Value>(&text) else {
                return; // Let the CLI report the configuration error.
            };
            if config
                .get("windows")
                .and_then(|w| w.get("sandbox"))
                .is_some()
                || config
                    .get("features")
                    .and_then(|f| f.get("prefer_mxc"))
                    .is_some()
            {
                return;
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return,
    }
    cmd.args(["-c", "windows.sandbox=\"mxc\""]);
}

pub(super) async fn reply(
    req: &Request,
    key: &str,
    mut stopped: oneshot::Receiver<()>,
    steer: mpsc::UnboundedReceiver<Steer>,
    progress: impl Fn(Progress),
) -> Result<Reply, String> {
    let emit = |item| progress(Progress::Activity(item));
    let name = req.command.as_deref().ok_or("所选 Agent 不可用。")?;
    let exe = find_executable(name, req.plugin.as_ref())
        .ok_or_else(|| format!("找不到可执行文件「{name}」。请确认程序已安装且路径正确。"))?;
    let mut cmd = cli_command(&exe, &req.agent, req.account_home.as_deref());
    cmd.current_dir(&req.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let text = match &req.agent {
        Agent::Codex => {
            cmd.args([
                "-c",
                "features.default_mode_request_user_input=true",
                "-c",
                "features.send_message_to_user_async=true",
            ]);
            if req.provider.is_none() {
                tokio::select! {
                    _ = &mut stopped => return Err("已停止。".into()),
                    result = refresh_if_due(&exe, req.account_home.as_deref()) => result?,
                };
            }
            #[cfg(windows)]
            if req.permission == super::CodexPermission::WorkspaceWrite {
                windows_workspace(&mut cmd, req);
            }
            if let Some(p) = &req.provider {
                let base = p.responses_base();
                cmd.args([
                    "-c",
                    "model_provider=\"gmcanvas\"",
                    "-c",
                    "model_providers.gmcanvas.name=\"GMCanvas\"",
                    "-c",
                    "model_providers.gmcanvas.wire_api=\"responses\"",
                    "-c",
                ])
                .arg(format!(
                    "model_providers.gmcanvas.base_url={}",
                    serde_json::json!(base)
                ));
                if !key.is_empty() {
                    cmd.args([
                        "-c",
                        "model_providers.gmcanvas.env_key=\"GMC_PROVIDER_API_KEY\"",
                    ])
                    .env("GMC_PROVIDER_API_KEY", key);
                }
            }
            let bridge = canvas_mcp::Bridge::attach(&mut cmd).await;
            let turn = codex::reply(cmd, req, stopped, steer, bridge.is_some(), &progress);
            tokio::pin!(turn);
            if let Some(bridge) = bridge {
                tokio::select! {
                    result = &mut turn => return result,
                    _ = bridge.serve(&progress) => {}
                }
            }
            return turn.await;
        }
        Agent::Claude => {
            cmd.args([
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--no-session-persistence",
                "--permission-mode",
                "dontAsk",
                "--tools",
                "Read,Glob,Grep",
            ]);
            if let Some(p) = &req.provider {
                cmd.arg("--bare")
                    .env_remove("CLAUDE_CODE_USE_BEDROCK")
                    .env_remove("CLAUDE_CODE_USE_VERTEX")
                    .env_remove("CLAUDE_CODE_USE_FOUNDRY")
                    .env_remove("CLAUDE_CODE_OAUTH_TOKEN")
                    .env_remove("ANTHROPIC_AUTH_TOKEN")
                    .env(
                        "ANTHROPIC_API_KEY",
                        if key.is_empty() {
                            "gmcanvas-local"
                        } else {
                            key
                        },
                    )
                    .env(
                        "ANTHROPIC_BASE_URL",
                        super::api::anthropic_base(&p.base_url),
                    );
            }
            if !req.model.is_empty() {
                cmd.arg("--model").arg(&req.model);
            }
            let prompt = req.prompt();
            let input = if prompt.images.is_empty() {
                prompt.text
            } else {
                cmd.args(["--input-format", "stream-json"]);
                let content = super::api::content(&prompt, super::Protocol::Anthropic)?;
                let line =
                    serde_json::json!({"type":"user","message":{"role":"user","content":content}});
                format!("{line}\n")
            };
            let mut reply = Value::Null;
            let exit = output_lines(cmd, &input, stopped, |event| {
                if event["type"] == "result" {
                    reply = event.clone();
                } else {
                    other::claude(event, &emit);
                }
            })
            .await;
            let result = reply["result"].as_str().filter(|s| !s.trim().is_empty());
            if reply["is_error"] == true {
                let details = reply["errors"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n");
                return Err(if details.is_empty() {
                    result.unwrap_or("Claude Code 对话失败。").to_owned()
                } else {
                    details
                });
            }
            exit?;
            Ok(result.ok_or("Claude Code 未返回回复正文。")?.to_owned())
        }
        Agent::Antigravity => {
            // Keep the full conversation on stdin and limit tool access for this turn only.
            cmd.args([
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--disable-slash-commands",
                "--settings",
            ])
            .arg(
                serde_json::json!({
                    "agentMode": "",
                    "allowNonWorkspaceAccess": false,
                    "permissions": { "deny": [
                        "write_file(*)", "command(*)", "unsandboxed(*)", "mcp(*)",
                        "read_url(*)", "execute_url(*)"
                    ] }
                })
                .to_string(),
            );
            if !req.model.is_empty() {
                cmd.arg("--model").arg(&req.model);
            }
            let message =
                serde_json::json!({"event":"user","message":{"content":req.prompt().text}});
            let mut messages = std::collections::HashMap::new();
            let mut result = Value::Null;
            let exit = output_lines(cmd, &format!("{message}\n"), stopped, |event| {
                if event["event"] == "result" {
                    result = event["result"].clone();
                } else {
                    other::agy(event, &emit, &mut messages);
                }
            })
            .await;
            if !result.is_null() && result["status"] != "SUCCESS" {
                return Err(result["error"]
                    .as_str()
                    .unwrap_or("Antigravity 对话失败。")
                    .into());
            }
            exit?;
            if result.is_null() {
                return Err("Antigravity 未返回对话结果。".into());
            }
            Ok(result["response"]
                .as_str()
                .ok_or("Antigravity 未返回回复正文。")?
                .into())
        }
        Agent::DeepSeek => {
            let _home = acp::harness(&mut cmd, req.provider.as_ref(), key, req.permission)?;
            let (bridge, server) = canvas_mcp::Bridge::acp().await.unzip();
            let exchange = super::until_stopped(stopped, acp::reply(cmd, req, server, &emit));
            tokio::pin!(exchange);
            if let Some(bridge) = bridge {
                tokio::select! {
                    result = &mut exchange => result,
                    _ = bridge.serve(&progress) => exchange.await,
                }
            } else {
                exchange.await
            }
        }
        Agent::Plugin(_) => {
            let plugin = req.plugin.as_ref().ok_or("插件已卸载。")?;
            cmd.args(&plugin.args);
            if let Some((connection, provider)) =
                plugin.connection.as_ref().zip(req.provider.as_ref())
            {
                cmd.env(&connection.base_url_env, &provider.base_url);
                cmd.env_remove(&connection.api_key_env);
                if !key.is_empty() {
                    cmd.env(&connection.api_key_env, key);
                }
            }
            super::until_stopped(stopped, acp::reply(cmd, req, None, &emit)).await
        }
        Agent::Api => unreachable!(),
    }?;
    Ok(Reply::plain(text))
}

async fn output_lines(
    mut cmd: Command,
    prompt: &str,
    stopped: oneshot::Receiver<()>,
    mut on_event: impl FnMut(&Value),
) -> Result<(), String> {
    let mut child = cmd.spawn().map_err(|e| format!("启动 Agent 失败：{e}"))?;
    let mut stdin = child.stdin.take().ok_or("无法打开 Agent 输入。")?;
    let stdout = child.stdout.take().ok_or("无法打开 Agent 输出。")?;
    let mut stderr = child.stderr.take().ok_or("无法打开 Agent 错误输出。")?;
    let mut errors = Vec::new();
    let mut diagnostic = None;
    let read_stdout = async {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).await? != 0 {
            if let Ok(event) = serde_json::from_slice::<Value>(&line) {
                let message = match event["type"].as_str() {
                    Some("turn.failed") => &event["error"]["message"],
                    Some("error") => &event["message"],
                    _ => &Value::Null,
                };
                if let Some(message) = message.as_str() {
                    diagnostic = Some(message.to_owned());
                }
                on_event(&event);
            }
            line.clear();
        }
        Ok::<_, std::io::Error>(())
    };
    let read_stderr = read_errors(&mut stderr, &mut errors);
    let write_stdin = async {
        let result = stdin.write_all(prompt.as_bytes()).await;
        drop(stdin);
        result
    };
    let wait = async {
        let drain = async {
            let (out, err) = tokio::join!(read_stdout, read_stderr);
            out.and(err)
        };
        tokio::pin!(drain);
        tokio::select! {
            output = &mut drain => (child.wait().await, output),
            status = child.wait() => {
                // A helper may inherit the pipes. Only bound the final drain after the
                // CLI has exited, never the running turn or the gaps between events.
                let output = tokio::time::timeout(Duration::from_millis(250), drain).await;
                (status, output.unwrap_or(Ok(())))
            }
        }
    };
    let (sent, (status, output)) = tokio::select! { biased;
        _ = stopped => {
            // Keep the account busy until the CLI has actually exited.
            let _ = child.start_kill();
            child.wait().await.map_err(|e| format!("等待 Agent 退出失败：{e}"))?;
            return Err("已停止。".into());
        }
        result = async { tokio::join!(write_stdin, wait) } => result,
    };
    let status = status.map_err(|e| format!("等待 Agent 退出失败：{e}"))?;
    output.map_err(|e| format!("读取 Agent 输出失败：{e}"))?;
    if !status.success() {
        let stderr = String::from_utf8_lossy(&errors);
        let detail = diagnostic.as_deref().unwrap_or(stderr.trim());
        let tail: String = detail
            .chars()
            .rev()
            .take(1000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Err(format!("Agent 退出（{status}）\n{tail}"));
    }
    sent.map_err(|e| format!("写入 Agent 消息失败：{e}"))?;
    Ok(())
}

async fn read_errors(
    stderr: &mut tokio::process::ChildStderr,
    errors: &mut Vec<u8>,
) -> std::io::Result<()> {
    // Drain stderr concurrently even after the diagnostic tail is full.
    let mut chunk = [0u8; 4096];
    loop {
        let n = stderr.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        errors.extend_from_slice(&chunk[..n]);
        errors.drain(..errors.len().saturating_sub(chunk.len()));
    }
}
