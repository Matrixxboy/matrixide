# 02 — Roadmap

Agents: work only in the **current phase** (mark it). Tick boxes as done.

**Current phase: 4**

## Phase 0 — Foundation
- [x] Cargo workspace, CI (fmt, clippy, test, deny), license files, CONTRIBUTING
- [x] ADR-0001: UI framework (GPUI vs alternatives)
- [x] ADR-0002: CRDT vs op-log for multi-actor edits

## Phase 1 — Editor skeleton
- [x] Window + GPUI, rope buffer, type, save, open file
- [x] Undo/redo, selections, multi-cursor basics
- [x] Actor-tagged edit API in `core` (even if only Human exists)

## Phase 2 — Real editor
- [x] Tree-sitter highlighting, file tree, tabs, command palette
- [x] Project search (ripgrep libs), file watcher
- [x] Settings, keybindings, themes

## Phase 3 — Language + tooling
- [x] LSP client: diagnostics, completion, go-to-definition, rename
- [x] Integrated terminal
- [x] Git (`gix`): status, diff, commit

## Phase 4 — Providers
- [x] `Provider` trait, streaming, tool-call normalization
- [x] Adapters: OpenAI-compatible, Anthropic, Gemini
- [x] Presets: OpenAI, OpenRouter, Ollama, AgentRouter, custom endpoint
- [x] Credential store, model registry, selection UI

## Phase 5 — Agent
- [ ] Agent loop + built-in tools (read, search, edit, run)
- [ ] Proposals + diff review UI, checkpoints, per-actor undo
- [ ] Permission levels (read-only / ask / autonomous)

## Phase 6 — MCP and agent protocols
- [ ] MCP client (stdio + HTTP transports), tool/resource discovery, approval UI
- [ ] Editor as MCP server
- [ ] ACP support so external agents can drive the editor

## Phase 7 — Editions and release
- [ ] Feature flags: lite / standard / full
- [ ] `cargo-dist`, GitHub Releases, Homebrew, winget, AUR
- [ ] Stable / beta / nightly channels

## Phase 8 — Extensions
- [ ] WASM host, capability-based permissions
- [ ] Extension API v0 (commands, themes, languages), manifest, loader
- [ ] Registry / install flow
