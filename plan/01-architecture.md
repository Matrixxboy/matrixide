# 01 — Architecture

## Layers
```
          ui (GPUI)          cli (headless)        external agents (MCP/ACP)
              \                  |                       /
               +------ agent (loop, tools, proposals) ---+
               |             |            |
            providers       mcp        ext-host (later)
               \             |            /
                +----- core (edit API) --+
                       |        |
                      fs       lang
```

## Crates
| Crate | Responsibility | Key deps |
|---|---|---|
| `core` | Rope buffer, selections, undo, **actor-tagged ops**, CRDT/op log, edit API | `ropey`, `loro`/`yrs` (decide in ADR) |
| `fs` | Project files, watcher, search | `notify`, `ignore`, `grep-searcher` |
| `lang` | Syntax + language intelligence | `tree-sitter`, `lsp-types`, `async-lsp` |
| `providers` | Model providers, registry, streaming, credentials | `reqwest`, `serde`, `keyring`, `secrecy` |
| `agent` | Loop, tool calling, proposals, checkpoints, permissions | `tokio` |
| `mcp` | MCP client + MCP server | `rmcp` |
| `ext-host` | WASM extension runtime | `wasmtime` (component model) |
| `ui` | Window, panes, rendering | `gpui` |
| `cli` | Headless runs, scripting, CI use | `clap` |

## Core concepts
- **Actor:** `Human`, `Agent(id)`, `Extension(id)`, `External(mcp-client)`. Every edit carries an actor.
- **Edit API:** `apply(Proposal | Edit) -> Result`. Single path for all writers.
- **Proposal:** a set of edits + metadata, shown as a diff; states: Pending, Accepted, Rejected, Applied.
- **Checkpoint:** snapshot/op-log marker; enables per-actor undo.
- **Event bus:** typed events from core to UI/agent (buffer changed, diagnostics, etc.).

## Threading
UI thread renders state only. Core, LSP, agent, providers run on `tokio`. Commands flow UI -> core; events flow core -> UI.

## Config
- `~/.config/openide/config.toml` (user), `.openide/config.toml` (project)
- Secrets never stored here (see 04-providers)
