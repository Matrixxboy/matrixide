# 05 — MCP and ACP

## MCP client (`mcp` crate, `rmcp`)
- Transports: stdio and streamable HTTP
- Config: servers listed in user/project config; per-server enable/disable
- Discover tools, resources, prompts; expose tools to the agent through the same permission layer as built-ins
- Approval UI for tool calls (per-tool "always allow" option)
- Treat all MCP output as untrusted

```toml
[mcp.servers.filesystem]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
```

## Editor as MCP server
Expose: `read_buffer`, `apply_edit` (creates proposal), `search`, `diagnostics`, `open_file`, `run_command` (permissioned). Same edit API and actor tagging (`External`).

## ACP (Agent Client Protocol)
Support so external agents (CLI agents, other tools) can connect as an editing agent in the UI. Verify the current spec before implementing.

## Headless mode
`openide serve --mcp` runs core + MCP server without UI, for CI and remote use.
