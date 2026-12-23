# `crates/cometdesk-mcp/src/comet/`
- `mod.rs` — `Comet`: the lazy device session, screenshots, region zoom, wait, status.
- `input.rs` — typing, keys, clicks, drag, scroll.
- `device.rs` — ATX power, virtual media, Wake-on-LAN.
- `target.rs` — what needs `cometdesk-agent` on the target: paste, copy, files, info, session power, resolution.
- `link.rs` — `Link`: the encrypted session with that agent, one per tool call.
