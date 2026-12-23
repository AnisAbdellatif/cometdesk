//! Remote keystroke typing (`hid/print`) subcommand.
//!
//! Entry point: `type_text`.

use std::io::Read;

use anyhow::{Result, bail};
use cometdesk::Session;
use cometdesk::api::hid::{CHUNK_CHARS, PrintOptions, chunks};

pub async fn type_text(
    session: &Session,
    text: Option<String>,
    keymap: Option<&str>,
    slow: bool,
) -> Result<()> {
    let text = match text {
        Some(t) => t,
        None => {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf)?;
            buf
        }
    };
    if text.is_empty() {
        bail!("nothing to type");
    }
    // One request per chunk, each short enough to be typed before the HTTP timeout.
    let max = if slow { 100 } else { CHUNK_CHARS };
    for chunk in chunks(&text, max) {
        session
            .hid_print(chunk, PrintOptions { keymap, slow })
            .await?;
    }
    println!("typed {} characters", text.chars().count());
    Ok(())
}
