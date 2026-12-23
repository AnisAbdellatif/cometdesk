# Architecture

Crate dependencies (arrows = "depends on"):

    cometdesk-gui ─┬─> cometdesk-view ─> cometdesk-media ─> cometdesk (SDK)
                   ├─> cometdesk-media
                   ├─> cometdesk-clip   (no cometdesk deps; shared with the agent)
                   └─> cometdesk
    cometdesk-cli ──> cometdesk, cometdesk-media, cometdesk-view
    cometdesk-mcp ──> cometdesk, cometdesk-clip   (headless: no window, GPU or video decoder)
    cometdesk-agent ─> cometdesk-clip, desktop-kit   (runs on the target machine)
    cometdesk-mock     (no cometdesk deps; dev-dependency of the SDK, media and CLI tests)

- `cometdesk`: SDK. Login/session, typed REST APIs, `/api/ws` events + HID path, TLS pinning,
  keyboard layouts for typing text over HID.
- `cometdesk-media`: video/audio transports (direct H.264/H.265 WS, Pion WebRTC, Janus), FlexFEC,
  VideoToolbox decode.
- `cometdesk-view`: frames to GPU (zero-copy), input mapping, keymap, QoS.
- `cometdesk-clip`: encrypted (Noise) protocol between GUI and target agent: clipboard, files,
  notifications, device info, updates.
- `cometdesk-gui`: egui/winit app. `app` owns window and events; `devices` the connect screen;
  `console` one live session; `clipsync` the background task talking to the agent; `theme` widgets.
- `cometdesk-agent`: runs in the target's desktop session: clipboard, files, telemetry, screenshots,
  power and display actions. OS access goes through the external
  [desktop-kit](https://github.com/AnisAbdellatif/desktop-kit) library.
- `cometdesk-mock`: dev-only fake GLKVM device (TLS, REST from recorded fixtures, `/api/ws`, looping
  H.264 on `/api/media/ws`) used by the SDK, media and CLI tests.
- `cometdesk-mcp`: MCP server for AI agents. Screenshots come from the device's JPEG snapshots, input
  goes through the SDK's HID path, text and files through the target agent (`docs/automation.md`).
- `bridge/`: Python relay on the Comet. The agent reaches it over the USB network link, the GUI
  through the Comet's nginx; it only forwards ciphertext (`docs/clipboard-bridge.md`).

Where data goes:

    video     device ─ /api/media/ws, /pion/ws or /janus/ws ─> media ─> VideoToolbox ─> view ─> GPU
    input     winit ─> view (keymap) ─> SDK HID queue ─ /api/ws ─> device ─ USB ─> target
    agent     gui (clipsync), mcp ─ wss /cometdesk-bridge/ws ─> bridge ─ USB network ─> agent

Saved devices are in `devices.json` in the app's config folder, passwords and pairing secrets in the
Keychain. A `devices.json` that cannot be read is set aside as `devices.json.bad-<unix time>`, never
overwritten.

Each module directory has a `README.md` listing its files.
