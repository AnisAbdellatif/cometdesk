# `crates/cometdesk-mcp/src/`

- `main.rs` — entry point: flags, credentials, and the MCP stdio loop (JSON-RPC, one message per line).
- `schema.rs` — the tools agents see: names, descriptions, argument schemas (`list`).
- `tools.rs` — argument parsing and running a tool (`call`).
- `comet/` — `Comet`: the lazy device session behind the tools, and every action.
- `screen.rs` — JPEG size, brightness and cropping, and the "did the screen change" comparison.
- `keys.rs` — key names the device accepts.
- `tests.rs` — unit tests for `screen`, `keys` and the tool list. End-to-end tests are in `../tests/mcp.rs`.
