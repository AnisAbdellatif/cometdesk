//! End-to-end tests: the `cometdesk-mcp` binary over stdio against the in-process mock device.
//! Entry points: the `#[tokio::test]`s; `Agent` is the shared harness (a minimal MCP client).

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use cometdesk_mock::{Config, MockDevice, PASSWORD, TOTP, USER};
use serde_json::{Value, json};

struct Agent {
    child: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
    home: PathBuf,
}

impl Agent {
    fn start(dev: &MockDevice, name: &str) -> Agent {
        let home =
            std::env::temp_dir().join(format!("cometdesk-mcp-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_cometdesk-mcp"))
            .env("COMETDESK_HOST", dev.host())
            .env("COMETDESK_USER", USER)
            .env("COMETDESK_PASSWORD", PASSWORD)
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

    fn send(&mut self, line: &str) {
        writeln!(self.to.as_mut().unwrap(), "{line}").unwrap();
    }

    /// Blocks this worker only; the mock runs on the others.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.send(
            &json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}).to_string(),
        );
        self.reply()
    }

    fn reply(&mut self) -> Value {
        let mut line = String::new();
        tokio::task::block_in_place(|| self.from.read_line(&mut line)).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"))
    }

    /// Content blocks of a tool call that must succeed.
    fn call(&mut self, name: &str, args: Value) -> Vec<Value> {
        let r = self.request("tools/call", json!({"name": name, "arguments": args}));
        assert!(r["result"]["isError"].is_null(), "{name}: {r}");
        r["result"]["content"].as_array().unwrap().clone()
    }

    /// Error text of a tool call that must fail.
    fn fail(&mut self, name: &str, args: Value) -> String {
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
fn keys(dev: &MockDevice) -> Vec<String> {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn handshake_needs_no_device_session() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "handshake");
    let r = a.request("initialize", json!({"protocolVersion": "2024-11-05"}));
    assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(r["id"], 7);
    // Notifications get no reply: the next line answers the next request.
    a.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    assert_eq!(
        a.request("tools/list", json!({}))["result"]["tools"][1]["name"],
        "screenshot"
    );
    assert_eq!(a.request("nope", json!({}))["error"]["code"], -32601);
    a.send("{oops");
    assert_eq!(a.reply()["error"]["code"], -32700);
    assert_eq!(dev.logins(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn sees_the_screen() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "screen");
    let status = a.call("status", json!({}))[0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let status: Value = serde_json::from_str(&status).unwrap();
    assert_eq!(
        status["video"],
        json!({"signal": true, "width": 2560, "height": 1440})
    );
    assert_eq!(status["keyboard"]["keymap"], "en-us");

    let shot = a.call("screenshot", json!({"frames": 2, "interval_ms": 100}));
    assert_eq!(shot.len(), 4);
    assert_eq!(shot[1]["mimeType"], "image/jpeg");
    assert!(shot[1]["data"].as_str().unwrap().starts_with("/9j/"));
    assert!(
        dev.calls_to("/api/streamer/snapshot")[0]
            .query
            .contains("preview_max_width=1400")
    );

    let stable = a.call("wait", json!({"quiet_ms": 250}));
    assert!(
        stable[0]["text"]
            .as_str()
            .unwrap()
            .starts_with("stable after"),
        "{stable:?}"
    );
    let still = a.call("wait", json!({"until": "change", "timeout_s": 1}));
    assert!(
        still[0]["text"].as_str().unwrap().starts_with("TIMED OUT"),
        "{still:?}"
    );
    assert_eq!(dev.logins(), 1, "one session for all calls");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn types_and_presses_keys() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "keys");
    a.call("type", json!({"text": "aB", "enter": true}));
    a.call("key", json!({"keys": ["ControlLeft", "KeyC"], "repeat": 2}));
    let combo = ["+ControlLeft", "+KeyC", "-KeyC", "-ControlLeft"];
    let mut want = vec![
        "+KeyA",
        "-KeyA",
        "+ShiftLeft",
        "+KeyB",
        "-KeyB",
        "-ShiftLeft",
        "+Enter",
        "-Enter",
    ];
    want.extend(combo.iter().chain(&combo));
    assert_eq!(keys(&dev), want);

    // Refused as a whole: a half-typed command is worse than none.
    assert!(
        a.fail("type", json!({"text": "ok😀"}))
            .contains("nothing typed")
    );
    assert!(
        a.fail("key", json!({"keys": ["ControlLeft", "c"]}))
            .contains("unknown key `c`")
    );
    assert!(
        a.fail("type", json!({"txt": "x"}))
            .contains("bad arguments")
    );
    assert_eq!(keys(&dev).len(), want.len());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn pointer_uses_screenshot_pixels() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "mouse");
    assert!(
        a.fail("click", json!({"x": 1, "y": 1}))
            .contains("screenshot first")
    );
    a.call("screenshot", json!({})); // 16x16
    assert!(
        a.fail("click", json!({"x": 16, "y": 1}))
            .contains("outside")
    );
    a.call(
        "click",
        json!({"x": 0, "y": 15, "button": "right", "count": 2}),
    );
    let frames = dev.hid_frames();
    let at = |f: &[u8]| {
        (
            i16::from_be_bytes([f[1], f[2]]),
            i16::from_be_bytes([f[3], f[4]]),
        )
    };
    assert_eq!(at(&frames[0]), (-30720, 30719));
    assert_eq!(
        &frames[1..],
        [
            &b"\x02\x01right"[..],
            b"\x02\x00right",
            b"\x02\x01right",
            b"\x02\x00right"
        ]
    );

    a.call(
        "scroll",
        json!({"x": 8, "y": 8, "direction": "down", "amount": 3}),
    );
    assert_eq!(dev.hid_frames().last().unwrap(), &[5, 0, 0, (-3i8) as u8]);

    let before = dev.hid_frames().len();
    a.call("drag", json!({"x": 0, "y": 0, "to_x": 15, "to_y": 15}));
    let drag = dev.hid_frames().split_off(before);
    assert_eq!(drag[1], b"\x02\x01left");
    assert_eq!(drag.last().unwrap(), b"\x02\x00left");
    assert_eq!(at(&drag[drag.len() - 2]), (30719, 30719));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn power_needs_atx() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "noatx");
    assert!(
        a.fail("power", json!({"action": "off"}))
            .contains("ATX is not enabled")
    );
    assert!(dev.calls_to("/api/atx/power").is_empty());

    let dev = MockDevice::start(Config {
        atx: true,
        ..Config::default()
    })
    .await;
    let mut a = Agent::start(&dev, "atx");
    a.call("power", json!({"action": "reset_hard"}));
    assert!(
        dev.calls_to("/api/atx/power")[0]
            .query
            .contains("action=reset_hard")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn asks_for_a_2fa_code() {
    let dev = MockDevice::start(Config {
        twofa: true,
        ..Config::default()
    })
    .await;
    let mut a = Agent::start(&dev, "2fa");
    assert!(a.fail("screenshot", json!({})).contains("2FA code"));
    a.call("status", json!({"totp": TOTP}));
    a.call("screenshot", json!({}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_kicked_session_stays_ended() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "kick");
    a.call("status", json!({}));
    dev.kickout();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    for _ in 0..2 {
        assert!(
            a.fail("key", json!({"keys": ["KeyA"]}))
                .contains("ended on the device")
        );
    }
    assert!(keys(&dev).is_empty());
    assert_eq!(dev.logins(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn closing_stdin_logs_out() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "eof");
    a.call("status", json!({}));
    a.to = None;
    let status = tokio::task::block_in_place(|| a.child.wait()).unwrap();
    assert!(status.success());
    assert_eq!(dev.calls_to("/api/auth/logout").len(), 1);
}
