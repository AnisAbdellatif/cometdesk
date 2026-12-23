# Automation

Two ways in: `cometdesk-mcp` for AI agents (headless), and the GUI's control socket for scripts and
for testing the GUI itself.

## AI agents: `cometdesk-mcp`

An [MCP](https://modelcontextprotocol.io) server over stdin/stdout. The agent sees the target's
screen as images and acts as its keyboard and mouse. It needs no window, GPU or running GUI, and
nothing installed on the target, so firmware screens and boot menus work too. With `cometdesk-agent`
on the target it can also exchange exact text and files. macOS and Linux.

```sh
cargo build --release -p cometdesk-mcp
claude mcp add cometdesk -- /path/to/cometdesk/target/release/cometdesk-mcp --host 192.168.1.5
```

The password comes from `COMETDESK_PASSWORD`, in the environment or in a `.env` in the folder the
client starts the server in (or a parent). Some clients do not pass their environment on: use the
`.env`, or the client's own setting for server variables. Flags: `--host`, `--user`, `--keymap de`
(the layout set on the target; default: the device's setting), `--target-macos`.

| tool | what |
|---|---|
| `status` | connection, video signal and resolution, layout, Caps Lock, power |
| `screenshot` | JPEG fitted to 1400x800, or `full` size; `region` zooms in; `frames` for a short sequence |
| `wait` | returns a screenshot once the screen is `stable`, or on the first `change` |
| `type`, `key` | text in the target's layout (`slow` for firmware); keys and combinations by W3C code, with `repeat` and `hold_ms` |
| `click`, `drag`, `scroll` | in pixels of the latest screenshot; `click` can hold keys (`with`) |
| `power` | ATX power and reset; with the agent also lock, sleep, log off, restart, shut down |
| `wake` | Wake-on-LAN, and the list of saved machines |
| `media` | virtual CD-ROM or USB drive: list, insert, eject, upload an image |
| `target_info` * | OS, user, locked or not, focused program, displays, load |
| `paste`, `copy` * | exact text in any language; `copy` returns the selection (up to 50,000 characters, or a picture) |
| `list_files`, `fetch_file`, `send_file` * | files between the target and the machine the server runs on, into Downloads |
| `set_resolution` * | of one of the target's displays |

\* Only listed when `COMETDESK_PAIRING` is set, see below.

- It connects on the first tool call and keeps one session, so the device's encoder runs until the
  client stops the server.
- **It has full control of the target**, including `power`. Let your MCP client ask before the
  input tools, or allow them only for a machine you can afford to lose. What is on the target's
  screen reaches the model, passwords included.
- Ending the session on the device (kick) stops the agent: the server does not reconnect by itself.
- With 2FA the first call fails and asks for a code, which the agent passes to `status`.
- EDID and encoder settings: `cometdesk-cli` (`--yes` skips the questions).

### With `cometdesk-agent` on the target

Set the target up from the desktop app first (`docs/clipboard-bridge.md`). Then give the server the
pairing code in `COMETDESK_PAIRING`, next to the password. The code is in the install command that the
app's setup dialog shows; the target keeps it in `~/.config/cometdesk-agent/pairing`
(`%APPDATA%\cometdesk-agent\pairing` on Windows). It is a secret: it gives access to the target's
clipboard and files. A new setup makes a new code, and the old one stops working.

- The relay on the Comet serves one client at a time. The server connects for each call and leaves
  again, and refuses while the desktop app is connected to the target's agent.
- `fetch_file` and `send_file` reach every file the two users can read.
- No tool runs commands directly: `type` or `paste` them into a terminal, send the output to a file
  and `fetch_file` it.

Try it without hardware: start `cargo run -p cometdesk-mock -- --atx` and use the host and password
it prints. The mock always shows the same tiny picture. With `--bridge` it also plays the relay and
prints the `cometdesk-agent` command that connects to it.

## The GUI's control socket

Scripts and agents can drive the GUI over a local control socket.

```
COMETDESK_CONTROL=1 COMETDESK_AUTOCONNECT=1 cargo run -p cometdesk-gui   # or COMETDESK_CONTROL=/path/to.sock
tools/cometdeskctl.py status
```

The socket (`<config dir>/cometdesk/control.sock` for `1`, mode 0600, Unix only) gives full
control of the target's keyboard and mouse: it is off unless `COMETDESK_CONTROL` is set.

Protocol: one JSON object per line in, one per line out. An optional `"id"` is echoed.
Replies are `{"ok":true,...}` or `{"ok":false,"error":"..."}`.

| cmd | args | result |
|---|---|---|
| `status` | | screen (`devices`/`connecting`/`console`), window and video size, connection, typing progress, last notice |
| `devices` | | saved device names |
| `connect` / `disconnect` / `quit` | `name` (name or host) | connect only starts; poll `status`. `disconnect` also cancels a connect in progress |
| `screenshot` | `path`? | PNG of the app window (video + UI) |
| `snapshot` | `path`? | the device's JPEG of the target |
| `ocr` | `path`? | snapshot plus `text` (macOS Vision) |
| `key` | `code` (W3C, e.g. `KeyA`), `action`: `tap`/`down`/`up` | |
| `combo` | `keys`: [codes] | press in order, release reversed |
| `type` | `text` | typed (or inserted by the agent); progress in `status.console.typing` |
| `mouse_move`, `click` | `x`,`y` in 0..1 of the target, or `px`,`py` in target pixels; `button`, `count` | |
| `mouse_button` | `button`, `action`: `down`/`up` | |
| `wheel` | `dx`, `dy` | |
| `release_all` | | |
| `ui_click`, `ui_text` | `x`,`y` window points; `text` | drives the app's own UI |

`cometdeskctl.py launch [device]` starts the app, waits for the socket and connects;
`wait connected|video|idle [secs]` polls `status`. `tools/smoke.py` is an end-to-end check
against a real device (connect, video, screenshots, input) that exits 1 on failure.

Python: `from cometdeskctl import Client; c = Client(); c.call("click", x=.5, y=.5)`.

Notes: `screenshot` needs the window visible (a hidden window never draws, so it times out).
Not yet covered: an accessibility tree of the egui UI, and returning pixels of the decoded
target video (macOS frames are zero-copy IOSurfaces); use `snapshot` for the target.
