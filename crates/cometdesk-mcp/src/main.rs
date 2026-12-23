//! `cometdesk-mcp`: lets an AI agent see and control the computer behind a GLKVM device, without
//! a window or GPU. An MCP server on stdin/stdout; see `docs/automation.md` for setup.
//!
//! Credentials are the CLI's: `COMETDESK_HOST`, `COMETDESK_USER` (default `admin`) and
//! `COMETDESK_PASSWORD`, from the environment or a `.env` file. `COMETDESK_PAIRING`, the pairing code
//! of `cometdesk-agent` on the target, adds the tools that need that agent.
//!
//! Entry point: `main`; `answer` handles one JSON-RPC message. The tools are in `schema.rs` and `tools.rs`.

mod comet;
mod keys;
mod schema;
mod screen;
#[cfg(test)]
mod tests;
mod tools;

use std::io::{BufRead, Write};

use anyhow::{Context, Result};
use clap::Parser;
use cometdesk::Credentials;
use cometdesk::layout::Platform;
use cometdesk_clip::Secret;
use serde_json::{Value, json};

use self::comet::Comet;

/// MCP server that controls the computer behind a GLKVM device.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Device address (host or host:port). Defaults to $COMETDESK_HOST.
    #[arg(long)]
    host: Option<String>,
    /// User name. Defaults to $COMETDESK_USER, then "admin".
    #[arg(long)]
    user: Option<String>,
    /// Keyboard layout set on the target, e.g. de. Defaults to the device's setting.
    #[arg(long)]
    keymap: Option<String>,
    /// The target runs macOS (its layouts place symbols differently).
    #[arg(long)]
    target_macos: bool,
}

fn main() -> Result<()> {
    cometdesk::env::load_dotenv();
    // stdout carries the protocol.
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let env = |name| std::env::var(name).ok();
    let host = cli
        .host
        .or_else(|| env("COMETDESK_HOST"))
        .context("no device: pass --host or set COMETDESK_HOST")?;
    let user = cli
        .user
        .or_else(|| env("COMETDESK_USER"))
        .unwrap_or_else(|| "admin".into());
    let password = env("COMETDESK_PASSWORD").context("set COMETDESK_PASSWORD (e.g. in .env)")?;
    let platform = if cli.target_macos {
        Platform::Mac
    } else {
        Platform::Windows
    };
    let pairing = env("COMETDESK_PAIRING")
        .filter(|c| !c.is_empty())
        .map(|c| Secret::from_code(&c).context("COMETDESK_PAIRING is not a pairing code"))
        .transpose()?;
    let creds = Credentials::new(user, password);
    let mut comet = Comet::new(host, creds, cli.keymap, platform, pairing);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    // One message at a time: input must reach the target in the order it was asked for.
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = rt.block_on(answer(&mut comet, &line)) {
            let mut out = std::io::stdout().lock();
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    rt.block_on(comet.close());
    Ok(())
}

/// MCP revisions this server speaks (2025-03-26 is missing: it requires batching).
const VERSIONS: [&str; 3] = ["2024-11-05", "2025-06-18", "2025-11-25"];

/// The reply to one JSON-RPC message, or `None` for a notification.
async fn answer(comet: &mut Comet, line: &str) -> Option<Value> {
    let error = |id: Value, code: i32, message: String| {
        Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}))
    };
    let mut msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return error(Value::Null, -32700, format!("bad JSON: {e}")),
    };
    let id = msg.get("id")?.clone();
    let params = msg.get_mut("params").map(Value::take).unwrap_or_default();
    let result = match msg["method"].as_str().unwrap_or_default() {
        "initialize" => {
            let version = params["protocolVersion"]
                .as_str()
                .filter(|v| VERSIONS.contains(v))
                .unwrap_or("2025-06-18");
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "cometdesk", "version": env!("CARGO_PKG_VERSION")},
                "instructions": schema::INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": schema::list(comet.paired())}),
        "tools/call" => {
            let args = match &params["arguments"] {
                Value::Null => json!({}),
                a => a.clone(),
            };
            let name = params["name"].as_str().unwrap_or_default();
            match tools::call(comet, name, args).await {
                Ok(content) => json!({"content": content}),
                Err(e) => json!({
                    "content": [{"type": "text", "text": format!("{e:#}")}],
                    "isError": true,
                }),
            }
        }
        other => return error(id, -32601, format!("unknown method `{other}`")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}
