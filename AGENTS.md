# AGENTS.md — Guide for AI Agents Building This IDE

Working name: **OpenIDE** (rename freely). Open-source, Rust, agent-native, human-editable.

## Mission

A fast Rust IDE where humans and AI agents edit the same buffers safely. Anyone can bring any model (Gemini, OpenAI, Anthropic, Ollama, OpenRouter, AgentRouter, any OpenAI-compatible endpoint), any MCP server, and later any WASM extension.

## Read first (in order)

1. `plan/00-overview.md` — goals, non-goals, principles
2. `plan/01-architecture.md` — crates and boundaries
3. `plan/02-roadmap.md` — phases; **work only on the current phase**
4. Then the topic doc for your task: `03-agent-editing`, `04-providers`, `05-mcp-acp`, `06-editions-release`, `07-extensions`

## Hard rules

- **Core is headless.** `core`, `fs`, `lang`, `agent`, `providers`, `mcp` must never depend on `ui`.
- **One edit path.** Humans, agents, MCP tools, and extensions all edit through the `core` edit API. No side doors.
- **Agent edits are proposals** until accepted (unless permission level is Autonomous). Always checkpointed and undoable per actor.
- **Providers are behind one trait** (`providers::Provider`). No provider-specific types outside `providers/`.
- **Secrets** go in the OS keychain (`keyring`) wrapped in `secrecy::SecretString`. Never in config files, logs, or tests.
- **Features, not forks.** Editions are Cargo feature flags (`lite`, `standard`, `full`). Do not copy code between editions.
- **Licenses:** Apache-2.0 / MIT only. Run `cargo deny check` before adding a dependency. **Do not copy code from Zed's editor (GPL/AGPL).** GPUI itself is Apache-2.0.
- **No `unwrap()`/`expect()`** in library crates; use `thiserror` for libs, `anyhow` in binaries.
- **Async** = `tokio`. Never block the UI thread; the UI only sends commands and renders state.

## Definition of done (every task)

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`, `cargo deny check` all pass
- Public items documented; behavior covered by tests (unit; integration for cross-crate flows)
- Edition builds still compile: `--no-default-features --features lite`, `standard`, `full`
- Docs in `plan/` updated if a decision changed (add an ADR in `docs/adr/NNNN-title.md`)
- Small, focused commits; one concern per PR

## Workflow for the agent

1. Pick the next unchecked item in the current roadmap phase.
2. Restate the task and list files you will touch. Ask if the plan conflicts with the docs.
3. Write the failing test first where practical.
4. Implement the smallest change; keep crate boundaries.
5. Run the full checks above. Fix before reporting.
6. Tick the roadmap box and note any follow-ups. Do not start the next phase without being told.

## Do not

- Add features outside the current phase
- Add a dependency without stating why and checking its license/maintenance
- Invent provider API details: **verify against the provider's current official docs** and note the doc URL in a code comment
- Weaken permission checks, sandboxing, or secret handling to make something work

## Repo layout

```
openide/
  AGENTS.md
  Cargo.toml            # workspace
  deny.toml
  crates/
    core/               # buffer (rope), undo, selections, CRDT/op log, edit API
    fs/                 # files, watcher, search
    lang/               # tree-sitter, LSP client
    providers/          # LLM provider trait + adapters + model registry
    agent/              # agent loop, tools, proposals, checkpoints, permissions
    mcp/                # MCP client + server (rmcp)
    ext-host/           # WASM runtime (later)
    ui/                 # GPUI frontend
    cli/                # headless binary
  docs/
    plan/               # these plan files
    adr/                # decision records
```
