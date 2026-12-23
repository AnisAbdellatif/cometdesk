//! Keyboard and mouse actions of `Comet`. Nothing stays pressed between calls.
//! To change what an action sends read `cometdesk::hid`.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use cometdesk::hid::{HidCommand, MouseButton, to_abs};
use cometdesk::layout;
use tokio::time::sleep;

use super::Comet;
use crate::keys;

/// Pause after each key event while typing, as in the GUI.
const TYPE_GAP: Duration = Duration::from_millis(5);
/// For firmware screens and other programs that miss fast keys: about 12 characters a second.
const SLOW_TYPE_GAP: Duration = Duration::from_millis(40);
/// Pause after each event of a key combination, click or drag.
const INPUT_GAP: Duration = Duration::from_millis(20);
const REPEAT_GAP: Duration = Duration::from_millis(100);
const DRAG_STEPS: i32 = 10;
/// About a minute of typing.
pub const MAX_TYPE: usize = 4000;

/// The events that press `names` in order, and those that release them in reverse.
fn combo(names: &[String]) -> Result<(Vec<HidCommand>, Vec<HidCommand>)> {
    let codes = names
        .iter()
        .map(|n| {
            keys::lookup(n).with_context(|| {
                format!("unknown key `{n}`; use W3C codes such as KeyA, Enter, ControlLeft")
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let key = |pressed| move |&code: &&'static str| HidCommand::Key { code, pressed };
    Ok((
        codes.iter().map(key(true)).collect(),
        codes.iter().rev().map(key(false)).collect(),
    ))
}

impl Comet {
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
    pub async fn type_text(
        &mut self,
        text: &str,
        keymap: Option<String>,
        slow: bool,
    ) -> Result<String> {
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
        let gap = if slow { SLOW_TYPE_GAP } else { TYPE_GAP };
        self.send(cmds.into_iter().flatten(), gap).await?;
        let mut note = format!("typed {n} characters");
        if hid.keyboard.leds.caps {
            note += "; WARNING: Caps Lock is on, letters came out in the wrong case";
        }
        if !hid.keyboard.online {
            note += "; WARNING: the target has not picked up the USB keyboard";
        }
        Ok(note)
    }

    /// Presses `names` in order, holds them for `hold` and releases them in reverse, `repeat` times.
    pub async fn press(&mut self, names: &[String], repeat: u32, hold: Duration) -> Result<()> {
        ensure!(!names.is_empty(), "`keys` is empty");
        let (press, release) = combo(names)?;
        for i in 0..repeat {
            if i > 0 {
                sleep(REPEAT_GAP).await;
            }
            self.send(press.clone(), INPUT_GAP).await?;
            sleep(hold).await;
            self.send(release.clone(), INPUT_GAP).await?;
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

    /// Clicks `count` times while holding the keys `with`.
    pub async fn click(
        &mut self,
        at: (f64, f64),
        button: MouseButton,
        count: u32,
        with: &[String],
    ) -> Result<()> {
        let (press, release) = combo(with)?;
        let (x, y) = self.position(at).await?;
        let mut cmds = vec![HidCommand::MoveAbs { x, y }];
        cmds.extend(press);
        for _ in 0..count {
            for pressed in [true, false] {
                cmds.push(HidCommand::Button { button, pressed });
            }
        }
        cmds.extend(release);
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
}
