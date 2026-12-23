//! What the KVM device itself does for the target: ATX power, virtual media, Wake-on-LAN.
//! To change a request read `cometdesk::api::{atx, msd, wol}`.

use std::path::Path;

use anyhow::{Context, Result, ensure};
use cometdesk::api::atx::PowerAction;
use cometdesk::api::msd::MsdState;
use cometdesk::api::wol::Mac;
use serde_json::{Value, json};

use super::Comet;

fn describe(s: &MsdState) -> Value {
    let images: Vec<Value> = s
        .storage
        .images
        .iter()
        .map(|(name, i)| json!({"name": name, "size": i.size, "complete": i.complete}))
        .collect();
    json!({
        "inserted": s.mounted(),
        "drive": if s.drive.cdrom { "cdrom" } else { "usb" },
        "images": images,
        "free": s.free(),
    })
}

impl Comet {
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

    pub async fn media(&mut self) -> Result<Value> {
        let (session, _) = self.live().await?;
        let state = session.msd_state().await?;
        ensure!(state.enabled, "virtual media is off on this device");
        Ok(describe(&state))
    }

    /// Inserts a stored image. `cdrom`: as a CD-ROM, else as a USB drive; by its name if `None`.
    pub async fn insert_media(&mut self, image: &str, cdrom: Option<bool>) -> Result<Value> {
        let (session, _) = self.live().await?;
        let state = session.msd_state().await?;
        if let Some(other) = state.mounted() {
            anyhow::bail!("{other} is inserted; eject it first");
        }
        let stored = state.storage.images.get(image);
        let stored = stored.with_context(|| format!("no image `{image}` on the device"))?;
        ensure!(stored.complete, "the upload of {image} was interrupted");
        let cdrom = cdrom.unwrap_or_else(|| image.to_ascii_lowercase().ends_with(".iso"));
        session.msd_mount(image, cdrom).await?;
        self.media().await
    }

    pub async fn eject_media(&mut self) -> Result<Value> {
        let (session, _) = self.live().await?;
        session.msd_set_connected(false).await?;
        self.media().await
    }

    /// Stores a local image file on the device under its own name.
    pub async fn upload_media(&mut self, path: &Path) -> Result<Value> {
        let name = path.file_name().and_then(|n| n.to_str());
        let name = name.context("`path` has no usable file name")?;
        let size = std::fs::metadata(path)
            .with_context(|| path.display().to_string())?
            .len();
        let (session, _) = self.live().await?;
        let free = session.msd_state().await?.free();
        ensure!(
            free.is_none_or(|f| size <= f),
            "{name} has {size} bytes, the device only {} free",
            free.unwrap_or_default()
        );
        session.msd_upload(path, name, |_, _| {}).await?;
        self.media().await
    }

    /// Machines saved on the device, as (name, MAC).
    pub async fn wake_list(&mut self) -> Result<Vec<(String, String)>> {
        let (session, _) = self.live().await?;
        let saved = session.wol_list().await?;
        Ok(saved.into_iter().map(|d| (d.name, d.mac)).collect())
    }

    pub async fn wake(&mut self, mac: &str) -> Result<()> {
        let mac: Mac = mac.parse()?;
        let (session, _) = self.live().await?;
        Ok(session.wol_wake(mac).await?)
    }
}
