//! Shared by the end-to-end tests: `Agent`, a minimal MCP client that runs the binary, and `keys`.
#![allow(dead_code)] // each test binary uses a part

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use cometdesk_mock::{MockDevice, PASSWORD, USER};
use serde_json::{Value, json};

pub struct Agent {
    pub child: Child,
    pub to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
    pub home: PathBuf,
}

impl Agent {
    pub fn start(dev: &MockDevice, name: &str) -> Agent {
        Self::start_paired(dev, name, "")
    }

    /// `pairing`: the code of the agent on the target; empty for none.
    pub fn start_paired(dev: &MockDevice, name: &str, pairing: &str) -> Agent {
        let home =
            std::env::temp_dir().join(format!("cometdesk-mcp-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_cometdesk-mcp"))
            .env("COMETDESK_HOST", dev.host())
            .env("COMETDESK_USER", USER)
            .env("COMETDESK_PASSWORD", PASSWORD)
            .env("COMETDESK_PAIRING", pairing)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .current_dir(&home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Agent {
            to: child.stdin.take(),
            from: BufReader::new(child.stdout.take().unwrap()),
            child,
            home,
        }
    }

    pub fn send(&mut self, line: &str) {
        writeln!(self.to.as_mut().unwrap(), "{line}").unwrap();
    }

    /// Blocks this worker only; the mock runs on the others.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        self.send(
            &json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}).to_string(),
        );
        self.reply()
    }

    pub fn reply(&mut self) -> Value {
        let mut line = String::new();
        tokio::task::block_in_place(|| self.from.read_line(&mut line)).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"))
    }

    /// Content blocks of a tool call that must succeed.
    pub fn call(&mut self, name: &str, args: Value) -> Vec<Value> {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        assert!(r["result"]["isError"].is_null(), "{name}: {r}");
        r["result"]["content"].as_array().unwrap().clone()
    }

    /// Error text of a tool call that must fail.
    pub fn fail(&mut self, name: &str, args: Value) -> String {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        assert_eq!(r["result"]["isError"], true, "{name}: {r}");
        r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// Key frames as `+KeyA` / `-KeyA`.
pub fn keys(dev: &MockDevice) -> Vec<String> {
    dev.hid_frames()
        .iter()
        .filter(|f| f[0] == 1)
        .map(|f| {
            format!(
                "{}{}",
                if f[1] & 1 == 1 { '+' } else { '-' },
                String::from_utf8_lossy(&f[2..])
            )
        })
        .collect()
}
