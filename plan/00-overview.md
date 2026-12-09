# 00 — Overview

## Goal
Fast, open-source, Rust IDE: a full **agentic code editor** and a **classic human editor** in one app, where "anyone can do anything."

## Principles
1. **Speed first:** native Rust, GPU-rendered UI, rope buffer, async everything.
2. **Humans and agents are equal actors** on the same buffers.
3. **Bring your own model/tools:** any provider, any MCP server, later any extension.
4. **Headless core:** same engine powers GUI, CLI, and MCP server.
5. **Editions by feature flag:** one codebase, several downloads.
6. **Open and safe:** permissive license, sandboxed extensions, explicit permissions.

## Non-goals (for now)
- Replacing every VS Code extension on day one
- Hosting our own models or a paid cloud service
- Mobile/web build (revisit after v1)

## Editions
| Edition | Contents |
|---|---|
| `lite` | Human editor, LSP, terminal, git. No agent, no network features. |
| `standard` | lite + providers + agent + MCP |
| `full` | standard + WASM extensions + extras |

## Success criteria for v1
- Cold start well under 200 ms; typing latency imperceptible on large files
- Edit a real project, with LSP, terminal, git
- Run an agent with any of the supported providers, review and accept diffs, roll back
- Use external MCP servers; expose the editor as an MCP server
