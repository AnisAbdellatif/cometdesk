//! `Comet`: one device session, opened on first use and kept for the life of the server, and the
//! actions the tools map to. This file has the session and the picture; `input` types and clicks,
//! `device` has power, virtual media and Wake-on-LAN, `target` talks to `cometdesk-agent` over `link`.
//!
//! For the session itself read `cometdesk::events`.

mod device;
mod input;
mod link;
mod target;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use cometdesk::api::streamer::SnapshotOptions;
use cometdesk::events::{ConnState, EventOptions, EventSession};
use cometdesk::layout::Platform;
use cometdesk::tls::PinStore;
use cometdesk::{Credentials, Session};
use cometdesk_clip::Secret;
use serde_json::{Value, json};
use tokio::time::{Instant, sleep, timeout};

use crate::screen;

pub use self::input::MAX_TYPE;
pub use self::target::MAX_PASTE;

/// Default screenshot box: about what vision models take without scaling it down again, which
/// would shift the coordinates they answer with.
const VIEW_SIZE: (u32, u32) = (1400, 800);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// The device needs 1-2 s to start capturing.
const PICTURE_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(250);
/// Largest `region` cut-out, in pixels: a lossless picture of more than this is slow to look at.
const MAX_REGION: usize = 2_000_000;

pub struct Comet {
    host: String,
    creds: Credentials,
    /// Keyboard layout of the target; the device's default if `None`.
    keymap: Option<String>,
    platform: Platform,
    /// Pairing secret of `cometdesk-agent` on the target, if the user gave it.
    pairing: Option<Secret>,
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
        pairing: Option<Secret>,
    ) -> Self {
        Self {
            host,
            creds,
            keymap,
            platform,
            pairing,
            live: None,
            shown: None,
        }
    }

    /// Whether the tools that need `cometdesk-agent` on the target can work.
    pub fn paired(&self) -> bool {
        self.pairing.is_some()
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
            conn.wait_for(|s| {
                matches!(
                    s,
                    ConnState::Connected | ConnState::Kicked | ConnState::LoginRequired(_)
                )
            }),
        )
        .await
        .is_ok();
        match &*live.1.conn_state().borrow() {
            // Not reopened: ending the session on the device is how a person stops the agent.
            ConnState::Kicked => bail!(
                "this session was ended on the device; stop here, only restarting cometdesk-mcp reconnects"
            ),
            ConnState::LoginRequired(_) if self.creds.totp.is_some() => bail!(
                "the session expired: ask the user for a current 2FA code and call `status` with `totp`"
            ),
            // Not retried: repeated refusals trip the device's login lockout.
            ConnState::LoginRequired(reason) => bail!(
                "the session expired and the device refused a new login ({reason}); stop here, the user has to check the login and restart cometdesk-mcp"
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

    /// The current picture, scaled down to `VIEW_SIZE` unless `full`.
    pub async fn screenshot(&mut self, full: bool) -> Result<(Bytes, (u32, u32))> {
        let jpeg = self.capture(full).await?;
        let size = screen::size(&jpeg)?;
        self.shown = Some(size);
        Ok((jpeg, size))
    }

    /// Part of the screen (x, y, width, height in pixels of the latest screenshot) at full
    /// resolution, as PNG. Pointer coordinates keep referring to the latest screenshot.
    pub async fn region(&mut self, [x, y, w, h]: [f64; 4]) -> Result<(Vec<u8>, (u32, u32))> {
        let shown = self
            .shown
            .context("take a screenshot first: `region` is in pixels of the latest one")?;
        let (sw, sh) = (f64::from(shown.0), f64::from(shown.1));
        ensure!(
            x >= 0.0 && y >= 0.0 && w >= 1.0 && h >= 1.0 && x + w <= sw && y + h <= sh,
            "the region is not inside the latest screenshot ({}x{})",
            shown.0,
            shown.1
        );
        let jpeg = self.capture(true).await?;
        let part = [x / sw, y / sh, w / sw, h / sh];
        let (rgba, (w, h)) = screen::crop(&jpeg, part)?;
        ensure!(
            rgba.len() / 4 <= MAX_REGION,
            "the region is {w}x{h} at full resolution; pick a smaller one or use `full`"
        );
        Ok((cometdesk_clip::encode_png(w, h, &rgba)?, (w, h)))
    }

    /// Waits for the device to start capturing.
    async fn capture(&mut self, full: bool) -> Result<Bytes> {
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
        Ok(session
            .snapshot(SnapshotOptions {
                allow_offline: false,
                preview: (!full).then_some(VIEW_SIZE),
            })
            .await?)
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

    pub async fn close(self) {
        if let Some((session, events)) = self.live {
            let _ = timeout(Duration::from_secs(1), events.close()).await;
            let _ = timeout(Duration::from_secs(2), session.logout()).await;
        }
    }
}
