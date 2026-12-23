# `crates/cometdesk-mcp/src/`

- `main.rs` — entry point: flags, credentials, and the MCP stdio loop (JSON-RPC, one message per line).
- `tools.rs` — the tools agents see: names, descriptions, schemas, argument parsing (`list`, `call`).
- `comet.rs` — `Comet`: the lazy device session behind the tools (screenshots, wait, typing, keys, mouse, power).
- `screen.rs` — JPEG size and brightness, and the "did the screen change" comparison.
- `keys.rs` — key names the device accepts.
- `tests.rs` — unit tests for `screen`, `keys` and the tool list. End-to-end tests are in `../tests/mcp.rs`.
