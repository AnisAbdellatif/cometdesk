//! Runs the tools: `call` parses the arguments and returns MCP content blocks.
//! To add a tool: an entry in `schema.rs`, an arm in `call`, an action in `comet/`.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cometdesk::api::atx::PowerAction;
use cometdesk::hid::MouseButton;
use cometdesk_clip::{Content, PowerAction as SessionPower};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::time::sleep;

use crate::comet::{Comet, WaitFor};

/// Characters of copied text returned; more would flood the agent's context.
const MAX_COPY: usize = 50_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Status {
    totp: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Screenshot {
    #[serde(default)]
    full: bool,
    region: Option<[f64; 4]>,
    frames: Option<u32>,
    interval_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wait {
    until: Option<String>,
    quiet_ms: Option<u64>,
    timeout_s: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Type {
    text: String,
    #[serde(default)]
    enter: bool,
    keymap: Option<String>,
    #[serde(default)]
    slow: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    keys: Vec<String>,
    repeat: Option<u32>,
    hold_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Click {
    x: f64,
    y: f64,
    button: Option<String>,
    count: Option<u32>,
    #[serde(default)]
    with: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Drag {
    x: f64,
    y: f64,
    to_x: f64,
    to_y: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scroll {
    x: f64,
    y: f64,
    direction: String,
    amount: Option<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Power {
    action: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wake {
    mac: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Media {
    action: Option<String>,
    image: Option<String>,
    drive: Option<String>,
    path: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Paste {
    text: String,
    #[serde(default)]
    enter: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Copy {
    keys: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Folder {
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePath {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resolution {
    width: u32,
    height: u32,
    #[serde(default)]
    display: u32,
}

fn text(s: impl Into<String>) -> Value {
    json!({"type": "text", "text": s.into()})
}

fn image(data: &[u8], mime: &str) -> Value {
    json!({"type": "image", "data": STANDARD.encode(data), "mimeType": mime})
}

async fn picture(comet: &mut Comet, full: bool, note: &str) -> Result<[Value; 2]> {
    let (jpeg, (w, h)) = comet.screenshot(full).await?;
    Ok([text(format!("{note}{w}x{h}")), image(&jpeg, "image/jpeg")])
}

const SENT: &str = "sent; use `wait` or `screenshot` to see the effect";

/// Runs tool `name`; the result is MCP content blocks.
pub async fn call(comet: &mut Comet, name: &str, args: Value) -> Result<Vec<Value>> {
    fn parse<T: DeserializeOwned>(args: Value) -> Result<T> {
        serde_json::from_value(args).context("bad arguments")
    }
    Ok(match name {
        "status" => {
            let a: Status = parse(args)?;
            if let Some(code) = a.totp {
                comet.use_totp(code);
            }
            vec![text(comet.status().await?.to_string())]
        }
        "screenshot" => {
            let a: Screenshot = parse(args)?;
            let frames = a.frames.unwrap_or(1).clamp(1, 10);
            let pause = Duration::from_millis(a.interval_ms.unwrap_or(1000).clamp(100, 10_000));
            let mut out = Vec::new();
            for i in 1..=frames {
                if i > 1 {
                    sleep(pause).await;
                }
                let note = if frames > 1 {
                    format!("frame {i}: ")
                } else {
                    String::new()
                };
                if let Some(region) = a.region {
                    let (png, (w, h)) = comet.region(region).await?;
                    out.push(text(format!("{note}region, {w}x{h}")));
                    out.push(image(&png, "image/png"));
                } else {
                    out.extend(picture(comet, a.full, &note).await?);
                }
            }
            out
        }
        "wait" => {
            let a: Wait = parse(args)?;
            let what = match a.until.as_deref().unwrap_or("stable") {
                "stable" => WaitFor::Stable,
                "change" => WaitFor::Change,
                other => bail!("bad `until`: {other}"),
            };
            let quiet = Duration::from_millis(a.quiet_ms.unwrap_or(1000).clamp(250, 30_000));
            let limit = Duration::from_secs(a.timeout_s.unwrap_or(20).clamp(1, 120));
            let note = match (comet.wait(what, quiet, limit).await?, what) {
                (Some(t), WaitFor::Stable) => format!("stable after {:.1} s; ", t.as_secs_f32()),
                (Some(t), WaitFor::Change) => format!("changed after {:.1} s; ", t.as_secs_f32()),
                (None, WaitFor::Stable) => "TIMED OUT, not stable yet; ".into(),
                (None, WaitFor::Change) => "TIMED OUT, nothing changed; ".into(),
            };
            picture(comet, false, &note).await?.into()
        }
        "type" => {
            let mut a: Type = parse(args)?;
            if a.enter {
                a.text.push('\n');
            }
            ensure!(!a.text.is_empty(), "nothing to type");
            vec![text(comet.type_text(&a.text, a.keymap, a.slow).await?)]
        }
        "key" => {
            let a: Key = parse(args)?;
            let repeat = a.repeat.unwrap_or(1).clamp(1, 100);
            let hold = Duration::from_millis(a.hold_ms.unwrap_or(0).min(10_000));
            ensure!(
                hold * repeat <= Duration::from_secs(60),
                "holding the keys for over a minute in all"
            );
            comet.press(&a.keys, repeat, hold).await?;
            vec![text(SENT)]
        }
        "click" => {
            let a: Click = parse(args)?;
            let button = match a.button.as_deref().unwrap_or("left") {
                "left" => MouseButton::Left,
                "right" => MouseButton::Right,
                "middle" => MouseButton::Middle,
                other => bail!("bad `button`: {other}"),
            };
            let count = a.count.unwrap_or(1).min(3);
            comet.click((a.x, a.y), button, count, &a.with).await?;
            vec![text(SENT)]
        }
        "drag" => {
            let a: Drag = parse(args)?;
            comet.drag((a.x, a.y), (a.to_x, a.to_y)).await?;
            vec![text(SENT)]
        }
        "scroll" => {
            let a: Scroll = parse(args)?;
            let n = a.amount.unwrap_or(5).clamp(1, 50) as i8;
            let delta = match a.direction.as_str() {
                "up" => (0, n),
                "down" => (0, -n),
                "left" => (-n, 0),
                "right" => (n, 0),
                other => bail!("bad `direction`: {other}"),
            };
            comet.scroll((a.x, a.y), delta).await?;
            vec![text(SENT)]
        }
        "power" => {
            let a: Power = parse(args)?;
            let button = match a.action.as_str() {
                "on" => PowerAction::On,
                "off" => PowerAction::Off,
                "off_hard" => PowerAction::OffHard,
                "reset_hard" => PowerAction::ResetHard,
                other => {
                    comet
                        .session_power(match other {
                            "lock" => SessionPower::Lock,
                            "sleep" => SessionPower::Sleep,
                            "log_off" => SessionPower::Logoff,
                            "restart" => SessionPower::Restart,
                            "shut_down" => SessionPower::Shutdown,
                            _ => bail!("bad `action`: {other}"),
                        })
                        .await?;
                    return Ok(vec![text("the target's OS accepted it")]);
                }
            };
            vec![text(comet.power(button).await?)]
        }
        "wake" => {
            let a: Wake = parse(args)?;
            vec![text(match a.mac {
                Some(mac) => {
                    comet.wake(&mac).await?;
                    "magic packet sent; the machine does not confirm it".to_owned()
                }
                None => match comet.wake_list().await?.as_slice() {
                    [] => "no saved machines; pass `mac`".to_owned(),
                    saved => saved
                        .iter()
                        .map(|(n, mac)| format!("{mac} {n}\n"))
                        .collect(),
                },
            })]
        }
        "media" => {
            let a: Media = parse(args)?;
            let cdrom = match a.drive.as_deref() {
                None => None,
                Some("cdrom") => Some(true),
                Some("usb") => Some(false),
                Some(other) => bail!("bad `drive`: {other}"),
            };
            let state = match a.action.as_deref().unwrap_or("list") {
                "list" => comet.media().await?,
                "insert" => {
                    let image = a.image.context("`insert` needs `image`")?;
                    comet.insert_media(&image, cdrom).await?
                }
                "eject" => comet.eject_media().await?,
                "upload" => {
                    let path = a.path.context("`upload` needs `path`")?;
                    comet.upload_media(&path).await?
                }
                other => bail!("bad `action`: {other}"),
            };
            vec![text(state.to_string())]
        }
        "target_info" => {
            let NoArgs {} = parse(args)?;
            vec![text(comet.target_info().await?.to_string())]
        }
        "paste" => {
            let a: Paste = parse(args)?;
            ensure!(!a.text.is_empty(), "nothing to paste");
            comet.paste(&a.text, a.enter).await?;
            vec![text(SENT)]
        }
        "copy" => {
            let a: Copy = parse(args)?;
            match comet.copy(a.keys).await? {
                Content::Text(t) => match t.char_indices().nth(MAX_COPY) {
                    None => vec![text(t)],
                    Some((cut, _)) => vec![
                        text(&t[..cut]),
                        text(format!(
                            "CUT after {MAX_COPY} characters; save the rest to a file and use `fetch_file`"
                        )),
                    ],
                },
                picture => vec![image(&picture.to_png()?, "image/png")],
            }
        }
        "list_files" => {
            let a: Folder = parse(args)?;
            let l = comet.list_files(a.path.as_deref()).await?;
            vec![text(serde_json::to_string(&l)?)]
        }
        "fetch_file" => {
            let a: FilePath = parse(args)?;
            let saved = comet.fetch_file(&a.path).await?;
            vec![text(format!("saved on this machine as {saved}"))]
        }
        "send_file" => {
            let a: FilePath = parse(args)?;
            let saved = comet.send_file(a.path.as_ref()).await?;
            vec![text(format!("saved on the target as {saved}"))]
        }
        "set_resolution" => {
            let a: Resolution = parse(args)?;
            comet.set_resolution(a.display, (a.width, a.height)).await?;
            vec![text("changed; take a new screenshot before clicking")]
        }
        other => bail!("unknown tool `{other}`"),
    })
}
