//! Device-wide video configuration reads/writes and viewer transport mapping.
//! Entry points: `transport_for_mode`, `Console::refresh_video_info`, `Console::apply_video`.

use std::time::Duration;

use cometdesk::Session;
use cometdesk::api::system::{LatencyMode, Orientation, VencMode, VideoFormat, VideoMode};
use cometdesk_media::Transport;
use tokio::sync::oneshot;
use winit::event_loop::EventLoopProxy;

use super::Console;
use super::state::{VideoChange, VideoInfo};
use crate::app::UserEvent;

/// Maps the device's `video_mode` (`COMETDESK_TRANSPORT` overrides it for debugging) to the
/// viewer transport.
pub(super) fn transport_for_mode(mode: Option<VideoMode>) -> Transport {
    if let Some(t) = std::env::var("COMETDESK_TRANSPORT")
        .ok()
        .and_then(|t| t.parse().ok())
    {
        return t;
    }
    match mode {
        Some(VideoMode::FlexFec) => Transport::Pion,
        Some(VideoMode::Webrtc) => Transport::Janus,
        Some(VideoMode::DirectH264 | VideoMode::GlWebrtc) | None => Transport::Direct,
    }
}

/// `read`, tried up to 3 times: changing a setting restarts the streamer.
async fn retry<T, F>(what: &str, read: impl Fn() -> F) -> Option<T>
where
    F: Future<Output = cometdesk::Result<T>>,
{
    for attempt in 1..=3 {
        match read().await {
            Ok(v) => return Some(v),
            Err(e) => tracing::warn!(%e, attempt, "cannot read the {what}"),
        }
        if attempt < 3 {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    None
}

/// Reads the device-wide video settings. `None`: the config could not be read, and defaults
/// in its place would switch the transport and rotation.
async fn read_video_info(session: &Session) -> Option<VideoInfo> {
    let (cfg, st, edid, presets) = tokio::join!(
        retry("video settings", || session.system_config()),
        retry("streamer state", || session.streamer_state()),
        session.edid(),
        session.edid_presets(),
    );
    let cfg = cfg?;
    let st = st.unwrap_or_default();
    let codec = cfg.video_format.and_then(VideoFormat::from_wire);
    let h265_supported = st.features.h265;
    Some(VideoInfo {
        codec,
        h265_supported,
        mode: cfg.video_mode.as_deref().and_then(VideoMode::parse),
        venc: cfg.venc_mode.as_deref().and_then(VencMode::parse),
        latency: cfg.video_processing.as_deref().and_then(LatencyMode::parse),
        orientation: cfg
            .orientation
            .and_then(Orientation::from_degrees)
            .unwrap_or_default(),
        edid: edid.unwrap_or_default(),
        edid_presets: presets.unwrap_or_default(),
        params: st.params,
        limits: st.limits,
    })
}

/// Reads the settings into `tx` and wakes the UI. On failure `tx` is dropped, so the console
/// keeps the values it has.
async fn send_video_info(
    session: Session,
    tx: oneshot::Sender<VideoInfo>,
    proxy: EventLoopProxy<UserEvent>,
) {
    match read_video_info(&session).await {
        Some(info) => drop(tx.send(info)),
        None => drop(tx),
    }
    let _ = proxy.send_event(UserEvent::Refresh);
}

impl Console {
    /// Reads the device-wide video mode and encoder settings in the background.
    pub(super) fn refresh_video_info(&mut self) {
        let (tx, rx) = oneshot::channel();
        self.video_info_rx = Some(rx);
        self.rt.spawn(send_video_info(
            self.session.clone(),
            tx,
            self.proxy.clone(),
        ));
    }

    /// Writes a device-wide video setting, then re-reads the state. The read must follow the
    /// write inside one task: as separate tasks they race and the menu shows the old value.
    pub(super) fn apply_video(&mut self, change: VideoChange) {
        let session = self.session.clone();
        let proxy = self.proxy.clone();
        let (tx, rx) = oneshot::channel();
        self.video_info_rx = Some(rx);
        self.rt.spawn(async move {
            let msg = match change {
                VideoChange::Mode(m) => session
                    .set_video_mode(m)
                    .await
                    .map(|()| format!("Video mode: {}", m.wire_name()))
                    .map_err(|e| format!("Cannot set video mode: {e}")),
                VideoChange::Encoder(u) => session
                    .set_streamer_params(u)
                    .await
                    .map(|_| "Encoder quality changed".to_string())
                    .map_err(|e| format!("Cannot set quality: {e}")),
                VideoChange::Codec(f) => session
                    .set_video_format(f)
                    .await
                    .map(|()| format!("Codec: {}", f.label()))
                    .map_err(|e| format!("Cannot set codec: {e}")),
                VideoChange::Venc(m) => session
                    .set_venc_mode(m)
                    .await
                    .map(|()| format!("Encoder mode: {}", m.wire_name()))
                    .map_err(|e| format!("Cannot set encoder mode: {e}")),
                VideoChange::Latency(m) => session
                    .set_latency_mode(m)
                    .await
                    .map(|()| "Latency mode changed".to_string())
                    .map_err(|e| format!("Cannot set latency mode: {e}")),
                VideoChange::Orientation(o) => session
                    .set_orientation(o)
                    .await
                    .map(|()| format!("Orientation: {}°", o.degrees()))
                    .map_err(|e| format!("Cannot set orientation: {e}")),
                VideoChange::Edid(p) => session
                    .set_edid(&p.content)
                    .await
                    .map(|()| format!("Display: {}", p.label))
                    .map_err(|e| format!("Cannot set the display: {e}")),
            };
            let _ = proxy.send_event(UserEvent::Notice(msg.unwrap_or_else(|e| e)));
            send_video_info(session, tx, proxy).await;
        });
    }
}

pub(super) fn video_mode_label(m: VideoMode) -> &'static str {
    match m {
        VideoMode::FlexFec => "WebRTC with error correction",
        VideoMode::Webrtc => "WebRTC",
        VideoMode::GlWebrtc => "GL native (no Janus)",
        VideoMode::DirectH264 => "Direct H.264",
    }
}
