# cometdesk

Native console for [GL.iNet GLKVM](https://github.com/gl-inet/glkvm) devices (GL-RM1 "Comet"
and friends): low-latency hardware-decoded video, keyboard/mouse, power control, clipboard and
file transfer. macOS (Apple Silicon) first.

## Layout

| Path | What |
|---|---|
| `crates/cometdesk` | Rust SDK for the device REST/WebSocket API, HID, login, TLS pinning |
| `crates/cometdesk-media` | Video/audio transports (direct, Pion, Janus) and decode |
| `crates/cometdesk-view` | Render pipeline, input mapping, QoS |
| `crates/cometdesk-clip` | Noise-secured clipboard / file / notification protocol |
| `crates/cometdesk-cli` | Command-line tool |
| `crates/cometdesk-mcp` | Headless MCP server: lets AI agents see and control the target |
| `apps/cometdesk-gui` | The desktop console |
| `apps/cometdesk-agent` | Target-side agent (clipboard, info, update) |
| `crates/cometdesk-mock` | Fake device for tests and for trying the app without hardware |
| `bridge/` | KVM-side relay (Python) and the target installers |
| `scripts/`, `tools/` | Build, packaging and code generation; GUI automation and benchmarks |

## Install

```sh
brew install --cask anisabdellatif/tap/cometdesk
```

or take the signed, notarized dmg from the
[releases](https://github.com/AnisAbdellatif/cometdesk/releases) (Apple Silicon, macOS 12+).
The agent for clipboard sync and file transfer is optional; the console installs it on a Windows
or Linux target from *Panel → Target → Clipboard*. Developed on a GL-RM1 with
firmware V1.10.1; the bridge setup also handles V1.10.3.

## Build

```sh
cargo build --release --workspace
cargo run -p cometdesk-gui       # signs the binary first, so the Keychain trusts it (scripts/sign-run.sh)
scripts/package-dmg.sh           # app bundle + dmg in dist/, with the Linux agents
```

The released dmg also carries the Windows agent, which the release workflow builds on Windows. To put
it in a local dmg, build it there (`cargo build --release -p cometdesk-agent`) and run
`COMETDESK_WINDOWS_AGENT=<path to cometdesk-agent.exe> scripts/package-dmg.sh`.

The GUI, the CLI and `cometdesk-view` are built and tested on macOS only; the SDK, the protocol, the
MCP server, the agent and the mock also build on Linux, the agent on Windows too.

Verify:

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

Try it without a device: `cargo run -p cometdesk-mock -- --atx` starts a mock GLKVM device
(self-signed TLS, user `admin`) and prints the host to connect to. Flags: `--port N`, `--atx`, `--twofa`, `--keep-alive`.

## Docs

- [PLAN.md](PLAN.md): goals and decisions
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): data flow
- [docs/protocol.md](docs/protocol.md): device protocol
- [docs/clipboard-bridge.md](docs/clipboard-bridge.md): the agent, its relay on the Comet, and their protocol
- [docs/automation.md](docs/automation.md): AI agents (headless MCP server) and driving the GUI from scripts
- [bench/results.md](bench/results.md): power and latency measurements
- [PRODUCT.md](PRODUCT.md), [DESIGN.md](DESIGN.md): product and visual design

## License

[MIT](LICENSE). Clean-room: GPL/AGPL sources were read for behavior only.
