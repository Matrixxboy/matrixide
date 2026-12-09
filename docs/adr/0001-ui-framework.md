# ADR-0001: UI Framework (GPUI vs Alternatives)

- **Status:** Accepted
- **Date:** 2026-12-08
- **Phase:** 0 — Foundation

## Context

OpenIDE targets a native, fast code editor with sub-200 ms cold start, imperceptible typing latency on large files, cross-platform desktop support (Windows, macOS, Linux), and a strict permissive license policy (`MIT` / `Apache-2.0` only). Per `AGENTS.md` and `plan/01-architecture.md`, all non-UI crates (`core`, `fs`, `lang`, `providers`, `agent`, `mcp`, `ext-host`) must remain headless and never depend on `ui`.

## Options Considered

1. **GPUI (`Apache-2.0`)**
   - GPU-accelerated, hybrid immediate/retained-mode Rust UI framework designed specifically for high-throughput code editor rendering.
   - Permissively licensed (`Apache-2.0` for the `gpui` crate itself; note that Zed's higher-level editor crates are GPL/AGPL and must never be copied or depended upon).
   - Trade-off: Less mature standalone documentation and faster-moving APIs outside Zed's own repository, plus native graphics/platform build dependencies to manage in CI.

2. **Iced (`MIT`)**
   - Mature Elm-inspired pure-Rust GUI framework with `wgpu` and `tiny-skia` renderers.
   - Trade-off: Less tailored out of the box for dense multi-pane IDE workflows, virtualized code viewports, and custom editor keybinding/IME pipelines.

3. **egui (`MIT OR Apache-2.0`)**
   - Immediate-mode Rust GUI with strong portability and quick iteration.
   - Trade-off: Immediate-mode architecture requires significant custom work to match native-feeling crisp typography, complex docking/split layouts, and low-idle-CPU rendering in a full IDE.

4. **Floem (`MIT`)**
   - Fine-grained reactive Rust GUI framework used by Lapce.
   - Trade-off: Smaller ecosystem and fewer standalone cross-platform text/IME deployments than GPUI.

5. **WebView (Tauri / Electron)**
   - Mature web styling and ecosystem.
   - Trade-off: Harder to meet strict <200 ms cold-start, low memory footprint, and zero-jank large-file rendering goals.

## Decision

Adopt **GPUI (`Apache-2.0`)** exclusively inside `crates/ui` (`openide-ui`).

- All editor UI components, panes, and diff/proposal views will be implemented cleanly in `openide-ui` under `MIT OR Apache-2.0` without copying any GPL/AGPL code from Zed's editor crates.
- `openide-core` and all headless crates communicate with `openide-ui` strictly via typed commands and events, keeping the UI layer replaceable if GPUI's standalone ergonomics prove blocking during Phase 1.

## Consequences

- **Positive:** GPU-accelerated rendering aligned with latency goals, strict license compliance (`Apache-2.0`), and full isolation of UI dependencies inside `crates/ui`.
- **Negative / Risks:** Integrating standalone `gpui` across Windows, macOS, and Linux in Phase 1 requires careful dependency and CI verification. Any GPUI-specific types must stay encapsulated inside `crates/ui`.
