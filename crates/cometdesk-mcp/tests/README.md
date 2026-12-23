# `crates/cometdesk-mcp/tests/`
- `mcp.rs` — the `cometdesk-mcp` binary over stdio against the in-process mock device.
- `target.rs` — the tools that need `cometdesk-agent`, against the mock's relay and a scripted agent.
- `common/mod.rs` — the MCP client both use.
