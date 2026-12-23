//! Actions that need `cometdesk-agent` running on the target: exact text both ways, files, target
//! information, session power and resolution. Each opens a `Link` and closes it again.
//! The agent's side is `apps/cometdesk-agent/src/session.rs`.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use cometdesk::layout::Platform;
use cometdesk_clip::{
    Content, DirTarget, Event, FileReceiver, FileSender, InsertReply, Listing, MAX_INSERT,
    PasteKey, PastePref, PowerAction, Pump, Purpose,
};
use serde_json::{Value, json};
use tokio::time::sleep;

use super::Comet;
use super::link::{ANSWER_TIMEOUT, Link};

/// Bytes per `paste`.
pub const MAX_PASTE: usize = MAX_INSERT;
/// The agent looks at the clipboard every 0.5 s, for pictures every 2 s.
const COPY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the receiver gets to check and save a file after its last byte.
const FILE_TIMEOUT: Duration = Duration::from_secs(60);
/// Lets the program take the pasted text before Enter follows.
const PASTE_SETTLE: Duration = Duration::from_millis(200);

fn names(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|k| (*k).to_owned()).collect()
}

/// Splits a target path into its folder (separator kept, so a drive root stays one) and name.
pub fn split(path: &str, windows: bool) -> Option<(&str, &str)> {
    let at = path.rfind(|c| c == '/' || (windows && c == '\\'))?;
    let (dir, name) = path.split_at(at + 1);
    (!name.is_empty()).then_some((dir, name))
}

async fn list(link: &mut Link, target: DirTarget) -> Result<Listing> {
    let id = link.ep.send_list_dir(target)?;
    link.find(ANSWER_TIMEOUT, |e| match e {
        Event::DirList { id: i, result } if i == id => Some(result),
        _ => None,
    })
    .await?
    .context("the target's agent did not answer")?
    .map_err(anyhow::Error::msg)
}

/// `path` with a leading `~` replaced by the home folder of the target's user.
async fn expand(link: &mut Link, path: &str) -> Result<String> {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            Ok(list(link, DirTarget::Home).await?.path + rest)
        }
        _ => Ok(path.to_owned()),
    }
}

impl Comet {
    async fn link(&mut self, may_copy: bool) -> Result<Link> {
        let secret = self.pairing.clone().context(
            "this needs cometdesk-agent on the target and its pairing code in COMETDESK_PAIRING",
        )?;
        let (session, _) = self.live().await?;
        Link::open(session, &secret, may_copy).await
    }

    pub async fn target_info(&mut self) -> Result<Value> {
        let mut link = self.link(false).await?;
        let mut v = serde_json::to_value(link.info().await?)?;
        if let Some(peer) = link.ep.peer() {
            v["name"] = json!(peer.name);
            v["os"] = json!(peer.os);
            v["arch"] = json!(peer.arch);
            v["agent_version"] = json!(peer.version);
        }
        link.close().await?;
        Ok(v)
    }

    /// Puts `text` where the target's focus is, whatever its keyboard layout.
    pub async fn paste(&mut self, text: &str, enter: bool) -> Result<()> {
        ensure!(
            text.len() <= MAX_PASTE,
            "{} bytes; paste at most {MAX_PASTE} per call, or use `send_file`",
            text.len()
        );
        let mut link = self.link(false).await?;
        let id = link.ep.send_insert(text, PastePref::Auto)?;
        let reply = link.find(ANSWER_TIMEOUT, |e| match e {
            Event::InsertReply { id: i, reply } if i == id => Some(reply),
            _ => None,
        });
        match reply.await?.context("the target's agent did not answer")? {
            InsertReply::Inserted => {}
            InsertReply::PasteNow(key) => {
                let keys: &[&str] = match key {
                    PasteKey::CtrlV => &["ControlLeft", "KeyV"],
                    PasteKey::CtrlShiftV => &["ControlLeft", "ShiftLeft", "KeyV"],
                    PasteKey::CmdV => &["MetaLeft", "KeyV"],
                };
                self.press(&names(keys), 1, Duration::ZERO).await?;
                link.ep.send_insert_pasted(id)?;
            }
            InsertReply::Failed(e) => bail!("nothing pasted: {e}"),
        }
        link.close().await?;
        if enter {
            sleep(PASTE_SETTLE).await;
            self.press(&names(&["Enter"]), 1, Duration::ZERO).await?;
        }
        Ok(())
    }

    /// Presses the copy keys and returns what lands on the target's clipboard.
    pub async fn copy(&mut self, keys: Option<Vec<String>>) -> Result<Content> {
        let mut link = self.link(true).await?;
        let info = link.info().await?;
        let keys = keys.unwrap_or_else(|| {
            names(if self.platform == Platform::Mac {
                &["MetaLeft", "KeyC"]
            } else if info.focus.is_some_and(|f| f.terminal) {
                // Ctrl+C would interrupt the running program.
                &["ControlLeft", "ShiftLeft", "KeyC"]
            } else {
                &["ControlLeft", "KeyC"]
            })
        });
        self.press(&keys, 1, Duration::ZERO).await?;
        let copied = link.find(COPY_TIMEOUT, |e| match e {
            Event::Clip(c) => Some(Some(c)),
            Event::FileOffer { .. } => Some(None),
            _ => None,
        });
        let copied = copied.await?.context(
            "nothing new was copied: nothing is selected, or the clipboard already held the same",
        )?;
        link.close().await?;
        copied.context("files were copied, not text; get them with `fetch_file`")
    }

    /// The folder `path` of the target, or the user's home folder.
    pub async fn list_files(&mut self, path: Option<&str>) -> Result<Listing> {
        let mut link = self.link(false).await?;
        let target = match path {
            None => DirTarget::Home,
            Some(p) => DirTarget::Open(expand(&mut link, p).await?),
        };
        let listing = list(&mut link, target).await?;
        link.close().await?;
        Ok(listing)
    }

    /// Copies a local file to the target's Downloads folder; returns where it was saved.
    pub async fn send_file(&mut self, path: &Path) -> Result<String> {
        ensure!(path.is_file(), "{} is not a file here", path.display());
        let name = path.file_name().and_then(|n| n.to_str());
        let name = name.context("`path` has no usable file name")?;
        let mut link = self.link(false).await?;
        let mut file = FileSender::start(&mut link.ep, path, name, Purpose::Save)
            .map_err(anyhow::Error::msg)?;
        let result = |id| {
            move |e| match e {
                Event::FileResult { id: i, result } if i == id => Some(result),
                _ => None,
            }
        };
        let saved = loop {
            let pumped = file.pump(&mut link.ep).map_err(anyhow::Error::msg)?;
            let limit = match pumped {
                Pump::Sent(_) => Duration::ZERO, // only if it was refused already
                Pump::Finished => FILE_TIMEOUT,
            };
            match (link.find(limit, result(file.id)).await?, pumped) {
                (Some(r), _) => break r.map_err(anyhow::Error::msg)?,
                (None, Pump::Finished) => bail!("the target's agent did not confirm the file"),
                (None, Pump::Sent(_)) => {}
            }
        };
        link.close().await?;
        Ok(saved)
    }

    /// Copies a file of the target to the local Downloads folder; returns where it was saved.
    pub async fn fetch_file(&mut self, path: &str) -> Result<String> {
        let mut link = self.link(false).await?;
        let path = expand(&mut link, path).await?;
        let windows = link.ep.peer().is_some_and(|p| p.os == "windows");
        let (dir, name) = split(&path, windows).context("`path` must be absolute, or ~/...")?;
        let asked = link.ep.send_fetch(dir, name)?;
        let mut files = FileReceiver::new(cometdesk_clip::default_staging_dir());
        let mut current = None;
        let saved = loop {
            let event = link.event(FILE_TIMEOUT).await?;
            match event.context("the target's agent stopped sending")? {
                Event::Ack { id, result } if id == asked => result.map_err(anyhow::Error::msg)?,
                Event::FileOffer {
                    id,
                    name,
                    size,
                    purpose: Purpose::Save,
                } if current.is_none() => {
                    files
                        .offer(id, &name, size, Purpose::Save)
                        .map_err(anyhow::Error::msg)?;
                    current = Some(id);
                }
                Event::FileData { id, data } if current == Some(id) => {
                    files.data(id, &data).map_err(anyhow::Error::msg)?;
                }
                Event::FileEnd { id, intact } if current == Some(id) => {
                    let result = files.end(id, intact);
                    link.ep.send_file_result(id, result.clone())?;
                    break result.map_err(anyhow::Error::msg)?;
                }
                Event::FileCancel { id } if current == Some(id) => {
                    bail!("the target's agent could not read the whole file")
                }
                _ => {}
            }
        };
        link.close().await?;
        Ok(saved)
    }

    pub async fn set_resolution(&mut self, display: u32, size: (u32, u32)) -> Result<()> {
        let mut link = self.link(false).await?;
        let id = link.ep.send_set_display(display, Some(size), false)?;
        link.ack(id).await?;
        link.close().await
    }

    /// Asks the target's OS; it may still be busy with it when this returns.
    pub async fn session_power(&mut self, action: PowerAction) -> Result<()> {
        let mut link = self.link(false).await?;
        let id = link.ep.send_power(action)?;
        link.ack(id).await?;
        link.close().await
    }
}
