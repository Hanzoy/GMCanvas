use crate::{agents::Progress, canvas_actions};
use serde_json::{json, Value};
use std::{
    env,
    io::{self, BufRead, BufReader, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    process::Command,
    time::timeout,
};
use uuid::Uuid;

const SESSION: &str = "GMC_CANVAS_MCP_TOKEN";
const MAX_REQUEST: u64 = 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(3);

// Each turn owns its listener. The project, caller and permissions come
// from that turn's progress channel, never from the model's arguments.
pub(super) struct Bridge {
    listener: TcpListener,
    nonce: Uuid,
}

impl Bridge {
    async fn open() -> Option<(Self, String)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.ok()?;
        let port = listener.local_addr().ok()?.port();
        let nonce = Uuid::new_v4();
        Some((Self { listener, nonce }, format!("{port}:{nonce}")))
    }

    pub(super) async fn acp() -> Option<(Self, Value)> {
        let exe = env::current_exe().ok()?;
        let (bridge, token) = Self::open().await?;
        Some((
            bridge,
            json!({
                "name":"gmcanvas","command":exe.to_str()?,"args":["--canvas-mcp"],
                "env":[{"name":SESSION,"value":token}]
            }),
        ))
    }

    pub(super) async fn attach(cmd: &mut Command) -> Option<Self> {
        let exe = env::current_exe().ok()?;
        let command = json!(exe.to_str()?);
        let (bridge, token) = Self::open().await?;
        // Keep the session credential out of the command line and config file.
        // Only this tool delegates approval to GMCanvas's per-action checks.
        cmd.env(SESSION, token).arg("-c").arg(format!(
            r#"mcp_servers.gmcanvas={{command={command},args=["--canvas-mcp"],env_vars=["{SESSION}"],tool_timeout_sec=600,tools={{gmcanvas={{approval_mode="approve"}}}}}}"#
        ));
        Some(bridge)
    }

    pub(super) async fn serve(self, emit: &impl Fn(Progress)) {
        while let Ok((mut stream, _)) = self.listener.accept().await {
            let read = async {
                let mut nonce = [0; 16];
                stream.read_exact(&mut nonce).await.ok()?;
                if &nonce != self.nonce.as_bytes() {
                    return None;
                }
                let mut data = Vec::new();
                (&mut stream)
                    .take(MAX_REQUEST + 1)
                    .read_to_end(&mut data)
                    .await
                    .ok()?;
                if data.len() as u64 > MAX_REQUEST {
                    return None;
                }
                serde_json::from_slice(&data).ok()
            };
            let Ok(Some(args)) = timeout(IO_TIMEOUT, read).await else {
                continue;
            };
            let result = canvas_actions::call(args, emit).await;
            if let Ok(bytes) = serde_json::to_vec(&result) {
                let _ = timeout(IO_TIMEOUT, stream.write_all(&bytes)).await;
            }
        }
    }
}

// This stdio helper runs as a child of the agent, without initializing the GUI or
// reading any saved state. A fresh connection per call also handles MCP restarts.
fn forward(addr: SocketAddr, nonce: Uuid, args: &Value) -> io::Result<Result<Value, String>> {
    let data = serde_json::to_vec(args)?;
    if data.len() as u64 > MAX_REQUEST {
        return Ok(Err("画布操作参数不能超过 1 MiB，请拆分请求。".into()));
    }
    let mut socket = TcpStream::connect_timeout(&addr, IO_TIMEOUT)?;
    socket.set_write_timeout(Some(IO_TIMEOUT))?;
    socket.set_read_timeout(Some(Duration::from_secs(595)))?;
    socket.write_all(nonce.as_bytes())?;
    socket.write_all(&data)?;
    socket.shutdown(Shutdown::Write)?;
    Ok(serde_json::from_reader(BufReader::new(socket))?)
}

pub(crate) fn serve_canvas_mcp() -> io::Result<()> {
    let session = env::var(SESSION).ok().and_then(|s| {
        let (port, nonce) = s.split_once(':')?;
        Some((port.parse::<u16>().ok()?, nonce.parse::<Uuid>().ok()?))
    });
    let Some((port, nonce)) = session else {
        return Err(io::Error::other("缺少当前 GMCanvas 会话。"));
    };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let tool = canvas_actions::tool();
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        let Some(id) = request.get("id") else {
            continue; // Notifications have no response.
        };
        let params = &request["params"];
        let mut reply = json!({"jsonrpc":"2.0", "id": id});
        match request["method"].as_str() {
            Some("initialize") => {
                reply["result"] = json!({
                    "protocolVersion": params["protocolVersion"],
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name":"gmcanvas","version":env!("CARGO_PKG_VERSION")}
                });
            }
            Some("ping") => reply["result"] = json!({}),
            Some("tools/list") => reply["result"] = json!({"tools":[tool]}),
            Some("tools/call") if params["name"] == tool["name"] => {
                let result = forward(addr, nonce, &params["arguments"]).unwrap_or_else(|_| {
                    Err("画布连接中断，请先查询画布状态再决定是否重试。".into())
                });
                let (is_error, text) = match result {
                    Ok(value) => (false, value.to_string()),
                    Err(message) => (true, message),
                };
                reply["result"] = json!({
                    "content": [{"type":"text","text":text}], "isError":is_error
                });
            }
            _ => reply["error"] = json!({"code":-32601,"message":"Unknown MCP method or tool"}),
        }
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}
