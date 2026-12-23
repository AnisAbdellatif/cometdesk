//! `Comet`: one device session, opened on first use and kept for the life of the server, and the
//! actions the tools map to. Nothing stays pressed between calls.
//!
//! To change what an action sends read `cometdesk::hid`; for the session, `cometdesk::events`.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use cometdesk::api::atx::PowerAction;
use cometdesk::api::streamer::SnapshotOptions;
use cometdesk::events::{ConnState, EventOptions, EventSession};
use cometdesk::hid::{HidCommand, MouseButton, to_abs};
use cometdesk::layout::{self, Platform};
use cometdesk::tls::PinStore;
use cometdesk::{Credentials, Session};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep, timeout};

use crate::{keys, screen};

/// Default screenshot box: about what vision models take without scaling it down again, which
/// would shift the coordinates they answer with.
const VIEW_SIZE: (u32, u32) = (1400, 800);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// The device needs 1-2 s to start capturing.
const PICTURE_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(250);
/// Pause after each key event while typing, as in the GUI.
const TYPE_GAP: Duration = Duration::from_millis(5);
/// Pause after each event of a key combination, click or drag.
const INPUT_GAP: Duration = Duration::from_millis(20);
const REPEAT_GAP: Duration = Duration::from_millis(100);
const DRAG_STEPS: i32 = 10;
/// About a minute of typing.
pub const MAX_TYPE: usize = 4000;

pub struct Comet {
    host: String,
    creds: Credentials,
    /// Keyboard layout of the target; the device's default if `None`.
    keymap: Option<String>,
    platform: Platform,
    live: Option<(Session, EventSession)>,
    /// Size of the last picture handed out: pointer coordinates are pixels in it.
    shown: Option<(u32, u32)>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum WaitFor {
    Stable,
    Change,
}

impl Comet {
    pub fn new(
        host: String,
        creds: Credentials,
        keymap: Option<String>,
        platform: Platform,
    ) -> Self {
        Self {
            host,
            creds,
            keymap,
            platform,
            live: None,
            shown: None,
        }
    }

    /// Logs in afresh with this 2FA code on the next call.
    pub fn use_totp(&mut self, code: String) {
        self.creds.totp = Some(code);
        self.live = None;
    }

    async fn live(&mut self) -> Result<&(Session, EventSession)> {
        if self.live.is_none() {
            let pins = Arc::new(PinStore::load_default()?);
            let session = match Session::login(&self.host, &self.creds, pins).await {
                Err(cometdesk::Error::TotpRequired) => bail!(
                    "the device wants a 2FA code: ask the user for the current one and call `status` with `totp`"
                ),
                r => r.context("login")?,
            };
            // Streaming on: the device only captures while such a session exists.
            let events = EventSession::spawn(session.clone(), EventOptions::default());
            self.live = Some((session, events));
        }
        let live = self.live.as_ref().expect("set above");
        let mut conn = live.1.conn_state();
        let up = timeout(
            CONNECT_TIMEOUT,
            conn.wait_for(|s| matches!(s, ConnState::Connected | ConnState::Kicked)),
        )
        .await
        .is_ok();
        match &*live.1.conn_state().borrow() {
            // Not reopened: ending the session on the device is how a person stops the agent.
            ConnState::Kicked => bail!(
                "this session was ended on the device; stop here, only restarting cometdesk-mcp reconnects"
            ),
            ConnState::Connected if up => {}
            s => bail!("no connection to the device ({s:?}); it keeps retrying"),
        }
        Ok(live)
    }

    pub async fn status(&mut self) -> Result<Value> {
        let (platform, keymap) = (self.platform, self.keymap.clone());
        let (session, _) = self.live().await?;
        let (hid, atx, streamer, keymaps) = tokio::try_join!(
            session.hid_state(),
            session.atx_state(),
            session.streamer_state(),
            session.hid_keymaps(),
        )?;
        let video = streamer.streamer.unwrap_or_default();
        let size = video.source.resolution;
        Ok(json!({
            "host": session.host(),
            "video": {"signal": video.has_signal(), "width": size.width, "height": size.height},
            "keyboard": {
                "online": hid.keyboard.online,
                "caps_lock": hid.keyboard.leds.caps,
                "keymap": keymap.unwrap_or(keymaps.default),
                "target": match platform { Platform::Mac => "macos", Platform::Windows => "windows/linux" },
            },
            "mouse": {"online": hid.mouse.online, "absolute": hid.mouse.absolute},
            "power": {"control": atx.enabled, "state": atx.power},
        }))
    }

    /// The current picture, scaled down to `VIEW_SIZE` unless `full`. Waits for the device to start capturing.
    pub async fn screenshot(&mut self, full: bool) -> Result<(Bytes, (u32, u32))> {
        let (session, _) = self.live().await?;
        let deadline = Instant::now() + PICTURE_TIMEOUT;
        loop {
            let video = session.streamer_state().await?.streamer;
            if video.is_some_and(|v| v.has_signal() && v.source.captured_fps > 0) {
                break;
            }
            if Instant::now() > deadline {
                bail!("no picture: the target is off, asleep or restarting (no HDMI signal)");
            }
            sleep(POLL).await;
        }
        let jpeg = session
            .snapshot(SnapshotOptions {
                allow_offline: false,
                preview: (!full).then_some(VIEW_SIZE),
            })
            .await?;
        let size = screen::size(&jpeg)?;
        self.shown = Some(size);
        Ok((jpeg, size))
    }

    /// Waits until the picture holds still for `quiet`, or differs from what it is now. Says how
    /// long that took, or `None` on timeout. A lost signal (reboot) is a change, not an error.
    pub async fn wait(
        &mut self,
        what: WaitFor,
        quiet: Duration,
        limit: Duration,
    ) -> Result<Option<Duration>> {
        let (session, _) = self.live().await?;
        let start = Instant::now();
        let opts = SnapshotOptions {
            allow_offline: false,
            preview: Some(screen::COMPARE_SIZE),
        };
        let look = async || {
            let jpeg = session.snapshot(opts).await.ok()?;
            screen::luma(&jpeg).ok()
        };
        let mut reference = look().await;
        let mut still_since = Instant::now();
        while start.elapsed() < limit {
            sleep(POLL).await;
            let now = look().await;
            let changed = match (&reference, &now) {
                (Some(a), Some(b)) => screen::differs(a, b),
                (None, None) => false,
                _ => true,
            };
            if changed {
                if what == WaitFor::Change {
                    return Ok(Some(start.elapsed()));
                }
                reference = now;
                still_since = Instant::now();
            } else if what == WaitFor::Stable
                && reference.is_some()
                && still_since.elapsed() >= quiet
            {
                return Ok(Some(start.elapsed()));
            }
        }
        Ok(None)
    }

    async fn send(
        &mut self,
        cmds: impl IntoIterator<Item = HidCommand>,
        gap: Duration,
    ) -> Result<()> {
        let (_, events) = self.live().await?;
        let mut conn = events.conn_state();
        events
            .hid()
            .send_paced(&mut conn, cmds, gap)
            .await
            .map_err(|e| anyhow::anyhow!("{e}; the input may be incomplete, take a screenshot"))
    }

    /// Types `text` key by key. Refuses text the layout cannot produce before typing any of it.
    pub async fn type_text(&mut self, text: &str, keymap: Option<String>) -> Result<String> {
        let n = text.chars().count();
        ensure!(
            n <= MAX_TYPE,
            "{n} characters; type at most {MAX_TYPE} per call"
        );
        let (platform, configured) = (self.platform, self.keymap.clone());
        let (session, events) = self.live().await?;
        let name = match keymap.or(configured) {
            Some(k) => k,
            None => session.hid_keymaps().await?.default,
        };
        let layout = layout::layout(&name, platform)
            .with_context(|| format!("no layout `{name}`; have {}", layout::names().join(" ")))?;
        let missing = layout.missing(text);
        ensure!(
            missing.is_empty(),
            "nothing typed: the {name} layout cannot type {missing:?}"
        );
        let hid = events.device_state().borrow().hid().unwrap_or_default();
        let cmds: Vec<_> = text.chars().filter_map(|c| layout.keys(c)).collect();
        self.send(cmds.into_iter().flatten(), TYPE_GAP).await?;
        let mut note = format!("typed {n} characters");
        if hid.keyboard.leds.caps {
            note += "; WARNING: Caps Lock is on, letters came out in the wrong case";
        }
        if !hid.keyboard.online {
            note += "; WARNING: the target has not picked up the USB keyboard";
        }
        Ok(note)
    }

    /// Presses `names` in order and releases them in reverse, `repeat` times.
    pub async fn press(&mut self, names: &[String], repeat: u32) -> Result<()> {
        ensure!(!names.is_empty(), "`keys` is empty");
        let codes = names
            .iter()
            .map(|n| {
                keys::lookup(n).with_context(|| {
                    format!("unknown key `{n}`; use W3C codes such as KeyA, Enter, ControlLeft")
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let press = codes.iter().map(|&code| (code, true));
        let release = codes.iter().rev().map(|&code| (code, false));
        let combo: Vec<_> = press
            .chain(release)
            .map(|(code, pressed)| HidCommand::Key { code, pressed })
            .collect();
        for i in 0..repeat {
            if i > 0 {
                sleep(REPEAT_GAP).await;
            }
            self.send(combo.clone(), INPUT_GAP).await?;
        }
        Ok(())
    }

    /// Pixels in the last screenshot to device units.
    async fn position(&mut self, (x, y): (f64, f64)) -> Result<(i16, i16)> {
        let (w, h) = self
            .shown
            .context("take a screenshot first: coordinates are pixels in the latest one")?;
        ensure!(
            (0.0..f64::from(w)).contains(&x) && (0.0..f64::from(h)).contains(&y),
            "({x}, {y}) is outside the latest screenshot ({w}x{h})"
        );
        let (_, events) = self.live().await?;
        let hid = events.device_state().borrow().hid();
        ensure!(
            hid.is_none_or(|h| h.mouse.absolute),
            "the device's mouse is in relative mode; switch it to absolute in the device's settings"
        );
        let abs = |v: f64, size: u32| to_abs(((v + 0.5) / f64::from(size)) as f32);
        Ok((abs(x, w), abs(y, h)))
    }

    pub async fn click(&mut self, at: (f64, f64), button: MouseButton, count: u32) -> Result<()> {
        let (x, y) = self.position(at).await?;
        let mut cmds = vec![HidCommand::MoveAbs { x, y }];
        for _ in 0..count {
            for pressed in [true, false] {
                cmds.push(HidCommand::Button { button, pressed });
            }
        }
        self.send(cmds, INPUT_GAP).await
    }

    pub async fn drag(&mut self, from: (f64, f64), to: (f64, f64)) -> Result<()> {
        let (x0, y0) = self.position(from).await?;
        let (x1, y1) = self.position(to).await?;
        let part = |a: i16, b: i16, i: i32| {
            (i32::from(a) + (i32::from(b) - i32::from(a)) * i / DRAG_STEPS) as i16
        };
        let button = |pressed| HidCommand::Button {
            button: MouseButton::Left,
            pressed,
        };
        let mut cmds = vec![HidCommand::MoveAbs { x: x0, y: y0 }, button(true)];
        cmds.extend((1..=DRAG_STEPS).map(|i| HidCommand::MoveAbs {
            x: part(x0, x1, i),
            y: part(y0, y1, i),
        }));
        cmds.push(button(false));
        self.send(cmds, INPUT_GAP).await
    }

    /// Turns the wheel `(dx, dy)` notches at `at`; positive is right and up.
    pub async fn scroll(&mut self, at: (f64, f64), (dx, dy): (i8, i8)) -> Result<()> {
        let (x, y) = self.position(at).await?;
        let cmds = [HidCommand::MoveAbs { x, y }, HidCommand::Wheel { dx, dy }];
        self.send(cmds, INPUT_GAP).await
    }

    pub async fn power(&mut self, action: PowerAction) -> Result<String> {
        let (session, _) = self.live().await?;
        ensure!(
            session.atx_state().await?.enabled,
            "ATX is not enabled on this device (no ATX board configured)"
        );
        session.atx_power(action, true).await?;
        let led = session.atx_state().await?.power;
        Ok(format!(
            "done; power LED: {}",
            led.as_deref().unwrap_or("unknown")
        ))
    }

    pub async fn close(self) {
        if let Some((session, events)) = self.live {
            let _ = timeout(Duration::from_secs(1), events.close()).await;
            let _ = timeout(Duration::from_secs(2), session.logout()).await;
        }
    }
}
