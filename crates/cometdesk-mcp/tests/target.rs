//! End-to-end tests of the tools that need `cometdesk-agent`: the `cometdesk-mcp` binary against the
//! mock device's relay and a scripted agent (`fake_agent`) that speaks the real protocol.

mod common;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cometdesk_clip::{
    Content, DirEntry, DirTarget, Endpoint, Event, FileSender, Focus, Hello, Info, InsertReply,
    Listing, PasteKey, Pump, Role, Secret,
};
use cometdesk_mock::{Config, MockDevice};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use common::{Agent, keys};

/// What the scripted agent was asked, one line per request.
type Log = Arc<Mutex<Vec<String>>>;

async fn fake_agent(addr: std::net::SocketAddr, secret: Secret, serves: PathBuf, log: Log) {
    loop {
        let mut tcp = TcpStream::connect(addr).await.unwrap();
        let hello = Hello::local("9.9.9", "target".into());
        let mut ep = Endpoint::new(Role::Agent, &secret, hello).unwrap();
        let mut buf = vec![0u8; 64 * 1024];
        let mut received = 0;
        while let Ok(n @ 1..) = tcp.read(&mut buf).await {
            let Ok(events) = ep.receive(&buf[..n]) else {
                break; // wrong pairing code
            };
            for e in events {
                match e {
                    Event::FileData { data, .. } => {
                        received += data.len();
                        continue;
                    }
                    Event::Ready(_) => ep
                        .send_info(&Info {
                            focus: Some(Focus {
                                app: "xterm".into(),
                                terminal: true,
                            }),
                            ..Info::default()
                        })
                        .unwrap(),
                    Event::Policy(p) if p.agent_may_send => {
                        // Stands for the copy keys taking effect.
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        ep.send_clip(&Content::Text("größe\n".into())).unwrap();
                    }
                    Event::Insert { id, ref text, .. } => {
                        log.lock().unwrap().push(format!("insert {text}"));
                        let reply = InsertReply::PasteNow(PasteKey::CtrlShiftV);
                        ep.send_insert_reply(id, reply).unwrap();
                    }
                    Event::InsertPasted { .. } => log.lock().unwrap().push("pasted".into()),
                    Event::ListDir { id, target } => {
                        let path = match target {
                            DirTarget::Open(p) => p,
                            _ => "/home/me".into(),
                        };
                        let entry = DirEntry {
                            name: "a.txt".into(),
                            dir: false,
                            size: 3,
                        };
                        ep.send_dir_list(
                            id,
                            Ok(Listing {
                                path,
                                entries: vec![entry],
                                truncated: false,
                            }),
                        )
                        .unwrap();
                    }
                    Event::Fetch { id, dir, name } => {
                        log.lock().unwrap().push(format!("fetch {dir}|{name}"));
                        if name == "missing" {
                            ep.send_ack(id, Err("no such file".into())).unwrap();
                            continue;
                        }
                        ep.send_ack(id, Ok(())).unwrap();
                        let purpose = cometdesk_clip::Purpose::Save;
                        let mut f = FileSender::start(&mut ep, &serves, &name, purpose).unwrap();
                        while let Pump::Sent(_) = f.pump(&mut ep).unwrap() {}
                    }
                    Event::FileEnd { id, intact } => {
                        log.lock()
                            .unwrap()
                            .push(format!("got {received} intact {intact}"));
                        ep.send_file_result(id, Ok("/home/me/Downloads/up.bin".into()))
                            .unwrap();
                    }
                    Event::Power { id, action } => {
                        log.lock().unwrap().push(format!("{action:?}"));
                        ep.send_ack(id, Ok(())).unwrap();
                    }
                    Event::SetDisplay { id, .. } => {
                        ep.send_ack(id, Err("no such mode".into())).unwrap();
                    }
                    _ => {}
                }
            }
            if tcp.write_all(&ep.take_outgoing()).await.is_err() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

struct Setup {
    dev: MockDevice,
    agent: Agent,
    log: Log,
}

async fn setup(name: &str) -> Setup {
    let dev = MockDevice::start(Config {
        bridge: true,
        ..Config::default()
    })
    .await;
    let secret = Secret::generate();
    let agent = Agent::start_paired(&dev, name, &secret.to_code());
    let log = Log::default();
    let serves = agent.home.join("served");
    std::fs::write(&serves, vec![5u8; 200_000]).unwrap();
    tokio::spawn(fake_agent(
        dev.agent_addr().unwrap(),
        secret,
        serves,
        log.clone(),
    ));
    Setup { dev, agent, log }
}

fn said(r: &[Value]) -> &str {
    r[0]["text"].as_str().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn pastes_and_copies_exact_text() {
    let Setup {
        dev,
        agent: mut a,
        log,
    } = setup("text").await;
    a.call("paste", json!({"text": "naïve 😀", "enter": true}));
    let paste = [
        "+ControlLeft",
        "+ShiftLeft",
        "+KeyV",
        "-KeyV",
        "-ShiftLeft",
        "-ControlLeft",
        "+Enter",
        "-Enter",
    ];
    assert_eq!(keys(&dev), paste);
    assert_eq!(*log.lock().unwrap(), ["insert naïve 😀", "pasted"]);

    // Ctrl+C would interrupt the program in the focused terminal.
    assert_eq!(said(&a.call("copy", json!({}))), "größe\n");
    assert_eq!(
        keys(&dev)[paste.len()..][..3],
        ["+ControlLeft", "+ShiftLeft", "+KeyC"]
    );
    assert_eq!(dev.logins(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn moves_files() {
    let Setup {
        agent: mut a, log, ..
    } = setup("files").await;
    assert!(said(&a.call("list_files", json!({}))).contains(r#""path":"/home/me""#));
    assert!(said(&a.call("list_files", json!({"path": "~/x"}))).contains("/home/me/x"));

    let r = a.call("fetch_file", json!({"path": "~/logs/out.txt"}));
    let here = said(&r).strip_prefix("saved on this machine as ").unwrap();
    assert!(here.starts_with(a.home.to_str().unwrap()), "{here}");
    assert_eq!(std::fs::read(here).unwrap(), vec![5u8; 200_000]);
    assert_eq!(
        a.fail("fetch_file", json!({"path": "/missing"})),
        "no such file"
    );
    assert!(
        a.fail("fetch_file", json!({"path": "out.txt"}))
            .contains("absolute")
    );

    let up = a.home.join("up.bin");
    std::fs::write(&up, vec![1u8; 150_000]).unwrap();
    let r = a.call("send_file", json!({"path": up}));
    assert_eq!(said(&r), "saved on the target as /home/me/Downloads/up.bin");
    assert!(
        a.fail("send_file", json!({"path": "/"}))
            .contains("not a file")
    );
    assert_eq!(
        *log.lock().unwrap(),
        [
            "fetch /home/me/logs/|out.txt",
            "fetch /|missing",
            "got 150000 intact true"
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn asks_the_target_os() {
    let Setup {
        agent: mut a, log, ..
    } = setup("os").await;
    let info: Value = serde_json::from_str(said(&a.call("target_info", json!({})))).unwrap();
    assert_eq!(info["focus"]["app"], "xterm");
    assert_eq!(info["name"], "target");
    a.call("power", json!({"action": "lock"}));
    assert_eq!(*log.lock().unwrap(), ["Lock"]);
    assert_eq!(
        a.fail("set_resolution", json!({"width": 1, "height": 1})),
        "no such mode"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn says_what_is_missing() {
    let Setup { dev, .. } = setup("wrongcode").await;
    let mut a = Agent::start_paired(&dev, "wrong", &Secret::generate().to_code());
    assert!(
        a.fail("target_info", json!({}))
            .contains("COMETDESK_PAIRING")
    );

    // No pairing code: the tools are not offered, and say why if called anyway.
    let mut a = Agent::start(&dev, "nocode");
    let list = a.request("tools/list", json!({})).to_string();
    assert!(!list.contains("fetch_file\",") && list.contains("\"media\""));
    assert!(
        a.fail("power", json!({"action": "lock"}))
            .contains("COMETDESK_PAIRING")
    );

    // No relay on the device.
    let dev = MockDevice::start(Config::default()).await;
    let mut a = Agent::start_paired(&dev, "norelay", &Secret::generate().to_code());
    assert!(a.fail("target_info", json!({})).contains("not installed"));
}
