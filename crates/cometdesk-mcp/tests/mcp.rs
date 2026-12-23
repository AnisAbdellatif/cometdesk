//! End-to-end tests: the `cometdesk-mcp` binary over stdio against the in-process mock device.
//! Entry points: the `#[tokio::test]`s; the MCP client is in `common`.

mod common;

use cometdesk_mock::{Config, MockDevice, TOTP};
use serde_json::{Value, json};

use common::{Agent, keys};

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
async fn zooms_without_moving_the_pointer_grid() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "zoom");
    let zoom = json!({"region": [8, 0, 8, 4]});
    assert!(a.fail("screenshot", zoom.clone()).contains("first"));
    a.call("screenshot", json!({})); // 16x16
    let r = a.call("screenshot", zoom);
    assert_eq!(r[0]["text"], "region, 8x4");
    assert_eq!(r[1]["mimeType"], "image/png");
    assert!(
        a.fail("screenshot", json!({"region": [8, 0, 9, 4]}))
            .contains("not inside")
    );
    a.call("click", json!({"x": 15, "y": 15, "count": 0}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn holds_keys() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "hold");
    a.call("screenshot", json!({}));
    a.call(
        "click",
        json!({"x": 1, "y": 1, "with": ["ControlLeft", "ShiftLeft"]}),
    );
    let kinds: Vec<u8> = dev.hid_frames().iter().map(|f| f[0]).collect();
    assert_eq!(kinds, [3, 1, 1, 2, 2, 1, 1], "keys around the click");
    let start = std::time::Instant::now();
    a.call("key", json!({"keys": ["AltLeft"], "hold_ms": 700}));
    assert!(start.elapsed().as_millis() >= 700);
    let held = keys(&dev);
    assert_eq!(held[held.len() - 2..], ["+AltLeft", "-AltLeft"]);
    a.call("type", json!({"text": "a", "slow": true}));
    assert_eq!(keys(&dev).last().unwrap(), "-KeyA");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn virtual_media() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "media");
    let mut media = |args: Value| -> Value {
        let r = a.call("media", args);
        serde_json::from_str(r[0]["text"].as_str().unwrap()).unwrap()
    };
    assert_eq!(media(json!({}))["images"][0]["name"], "image-0.iso");
    let r = media(json!({"action": "insert", "image": "image-0.iso"}));
    assert_eq!(
        (&r["inserted"], &r["drive"]),
        (&json!("image-0.iso"), &json!("cdrom"))
    );
    assert_eq!(media(json!({"action": "eject"}))["inserted"], Value::Null);
    let r = media(json!({"action": "insert", "image": "image-0.iso", "drive": "usb"}));
    assert_eq!(r["drive"], "usb");

    let img = a.home.join("boot.img");
    std::fs::write(&img, [7u8; 5000]).unwrap();
    let r = a.call("media", json!({"action": "upload", "path": img}));
    let r = r[0]["text"].as_str().unwrap();
    assert!(
        r.contains(r#""name":"boot.img""#) && r.contains("5000"),
        "{r}"
    );
    for (args, why) in [
        (
            json!({"action": "insert", "image": "boot.img"}),
            "eject it first",
        ),
        (json!({"action": "upload", "path": img}), "already exists"),
        (
            json!({"action": "upload", "path": "/nope.iso"}),
            "/nope.iso",
        ),
    ] {
        let e = a.fail("media", args);
        assert!(e.contains(why), "{e}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn wakes_a_machine() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "wol");
    assert!(
        a.call("wake", json!({}))[0]["text"]
            .as_str()
            .unwrap()
            .contains("no saved")
    );
    a.call("wake", json!({"mac": "AA-BB-CC-DD-EE-FF"}));
    assert_eq!(
        dev.calls_to("/api/wol/wake")[0].query,
        "mac=aa%3Abb%3Acc%3Add%3Aee%3Aff"
    );
    assert!(a.fail("wake", json!({"mac": "x"})).contains("invalid MAC"));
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
async fn an_expired_2fa_session_asks_for_a_new_code() {
    let dev = MockDevice::start(Config {
        twofa: true,
        ..Config::default()
    })
    .await;
    let mut a = Agent::start(&dev, "2fa-expired");
    a.call("status", json!({"totp": TOTP}));
    dev.expire_token();
    dev.drop_sockets();
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert!(a.fail("screenshot", json!({})).contains("2FA code"));
    a.call("status", json!({"totp": TOTP}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_refused_relogin_is_not_repeated() {
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start(&dev, "refused");
    a.call("status", json!({}));
    dev.change_password();
    dev.expire_token();
    dev.drop_sockets();
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    for _ in 0..2 {
        assert!(
            a.fail("key", json!({"keys": ["KeyA"]}))
                .contains("refused a new login")
        );
    }
    assert_eq!(dev.logins(), 2);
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
