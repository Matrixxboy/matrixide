# OpenIDE

An open-source, Rust-native, agent-ready code editor where humans and AI models edit the same buffers safely.

> **Status:** Roadmap **Phases 0–4** are implemented (Foundation, Editor Skeleton, Real Editor, Language + Tooling, Model Providers, and Configuration UI). **Phases 5–8** (Agent runtime loop, MCP runtime client/server, release packaging, and WASM extensions) are upcoming — see [`plan/02-roadmap.md`](plan/02-roadmap.md).

---

## Features Implemented Today

- **Fast GPU-rendered editor (`openide-ui` via GPUI):** Multi-tab rope buffer (`ropey`), multi-cursor editing, undo/redo, actor-tagged edits (`Human`, `Agent`, `External`, `Extension`), checkpoints, and revision tracking.
- **Language & project tooling:**
  - Tree-sitter syntax highlighting (`Rust`, `Python`, `JavaScript`, `JSON`, `TOML`)
  - Language Server Protocol (`LSP`) client for diagnostics, autocomplete, go-to-definition, and symbol rename
  - File tree sidebar, file watcher (`notify`), and ripgrep-backed project search
  - Integrated PTY terminal (`portable-pty`)
  - Git status, diff viewer, and commit workflow powered by `gix`
- **Multi-provider model layer (`openide-providers`):**
  - Unified `Provider` trait with normalized SSE streaming, tool calls, reasoning tokens, usage reporting, and `429`/`5xx` retry/backoff
  - Wire adapters for **OpenAI-compatible**, **Anthropic**, and **Google Gemini**
  - Built-in presets for **OpenAI**, **OpenRouter**, **Ollama (local)**, **AgentRouter**, **Anthropic**, **Gemini**, and custom OpenAI-compatible endpoints (LM Studio, vLLM, Groq, etc.)
  - Secure API key storage in the OS keychain (`keyring` + `secrecy::SecretString`) with environment-variable fallback and automatic log/error redaction
  - Role-based model registry (`agent`, `edit`, `completion`, `summarizer`) and live `/models` discovery
- **Tabbed Settings & Configuration UI:**
  - **General:** Themes (`openide-dark`, `openide-light`, `nord-dark`), font size, line height, tab size, spaces/line-numbers toggles, and custom keybindings
  - **Providers & Models:** Enable/disable providers, store OS keychain keys, add custom providers and `[[models]]`, and pick role models
  - **Agents & Skills:** Configure default permission tiers (`read_only`, `ask_first`, `autonomous`), create/manage Markdown agent profiles (`.openide/agents/*.md` or `~/.config/openide/agents/*.md`), and create/toggle skills (`*/SKILL.md`)
  - **MCP:** Configure external `stdio` and `http` MCP servers (`[mcp.servers.*]`) and approval policies ready for Phase 6

---

## Editions

Editions are controlled via Cargo feature flags (one codebase, no forks):

| Edition | Feature Flag | Contents |
|---|---|---|
| `lite` | `--no-default-features --features lite` | Human editor, LSP, terminal, Git, local settings UI (zero network/agent crates) |
| `standard` *(default)* | `--no-default-features --features standard` | `lite` + `openide-providers`, `openide-agent`, `openide-mcp` |
| `full` | `--no-default-features --features full` | `standard` + `openide-ext-host` (WASM extension host) |

---

## Quick Start

### Prerequisites

- **Rust** `1.85+` (Edition `2024`)
- **Windows:** Visual Studio Build Tools (MSVC `x64` toolchain / Windows SDK) — run from *x64 Native Tools Command Prompt for VS 2022* or initialize `vcvars64.bat`
- Optional LSP servers on `PATH` for diagnostics/completion (e.g. `rust-analyzer`, `pyright-langserver` / `pylsp`, `typescript-language-server`)

### Build & Run

```bash
# Run the desktop editor (default standard edition)
cargo run -p openide-ui -- .

# Run the network-free lite edition
cargo run -p openide-ui --no-default-features --features lite -- .

# Run the CLI (prints version, active edition, and linked subsystems)
cargo run -p openide-cli
```

---

## Key Shortcuts

| Action | Shortcut |
|---|---|
| Command Palette | `Ctrl/Cmd+Shift+P` or `F1` |
| Settings UI | `Ctrl/Cmd+,` |
| Model & Provider Picker (`standard`/`full`) | `Ctrl/Cmd+Shift+L` |
| Search in Project | `Ctrl/Cmd+Shift+F` |
| Toggle File Explorer | `Ctrl/Cmd+B` |
| Toggle Git Panel | `Ctrl/Cmd+Shift+G` |
| Toggle Integrated Terminal | ``Ctrl+` `` or `Ctrl/Cmd+J` |
| Toggle Diagnostics | `Ctrl/Cmd+Shift+M` |
| Trigger Completion / Go to Def / Rename | `Ctrl+Space` / `F12` / `F2` |
| Add Cursor Above / Below | `Ctrl/Cmd+Alt+Up` / `Down` |

---

## Configuration

Settings load from defaults, then `~/.config/openide/config.toml`, then project `<workspace>/.openide/config.toml`. You can edit settings through the **Settings UI** (`Ctrl/Cmd+,`) or open raw `config.toml` directly from the Settings header.

> **Security rule:** Never place plaintext API keys inside `config.toml` (inline `api_key` fields are rejected). Store API keys in the OS keychain via the UI or use `api_key_env`.

```toml
theme = "openide-dark"
font_size = 14.0
line_height = 22.0
tab_size = 4
insert_spaces = true
show_line_numbers = true

[providers.ollama]
enabled = true
kind = "openai_compat"
base_url = "http://localhost:11434/v1"

[[models]]
id = "qwen2.5-coder:latest"
provider = "ollama"
context_window = 32768
tools = true

[roles.agent]
provider = "ollama"
model = "qwen2.5-coder:latest"

[agent]
default_permission = "ask_first"
max_steps = 24
auto_checkpoint = true

[mcp.servers.filesystem]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
```

Custom agent profiles and skills live as Markdown with YAML frontmatter:

- **Project agents:** `.openide/agents/<slug>.md`
- **Global agents:** `~/.config/openide/agents/<slug>.md`
- **Project skills:** `.openide/skills/<slug>/SKILL.md`
- **Global skills:** `~/.config/openide/skills/<slug>/SKILL.md`

---

## Workspace Layout

```text
crates/
  core/       # Headless rope buffer, actor-tagged edits, CRDT/op-log, settings & catalog schemas
  fs/         # Project tree, file watcher, ripgrep search, gix Git backend, agent/skill file I/O
  lang/       # Tree-sitter highlighting and LSP client
  providers/  # Provider trait, OpenAI-compat/Anthropic/Gemini adapters, presets, keyring, registry
  agent/      # Agent loop, tools, proposals, permissions (Phase 5)
  mcp/        # MCP client/server & ACP (Phase 6)
  ext-host/   # WASM extension runtime (Phase 8)
  ui/         # GPUI desktop application
  cli/        # Headless binary
plan/         # Architecture, roadmap, and design specs
docs/adr/     # Architecture Decision Records
```

---

## Development Checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --no-default-features --features lite
cargo build --no-default-features --features standard
cargo build --no-default-features --features full
cargo deny check
```

---

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE). See [CONTRIBUTING.md](CONTRIBUTING.md) for contribution guidelines.
