# Contributing to OpenIDE

Thank you for helping build OpenIDE!

## Architecture Rules

Before contributing, read [AGENTS.md](AGENTS.md) and the documents in [plan/](plan/00-overview.md):

1. **Keep core headless:** `openide-core`, `openide-fs`, `openide-lang`, `openide-providers`, `openide-agent`, `openide-mcp`, and `openide-ext-host` must never depend on `openide-ui`.
2. **One edit path:** All mutations flow through `openide-core`.
3. **Permissive licenses only:** Dependencies must be `MIT` or `Apache-2.0` compatible (verified by `deny.toml`). Never copy GPL/AGPL code (including from Zed's editor crates; `gpui` itself is `Apache-2.0`).
4. **Error handling & safety:** Do not use `unwrap()` or `expect()` in library crates. Use `thiserror` in libraries and `anyhow` in binaries. Never store secrets in config files, logs, or tests.

## Local Checks

Run all checks before opening a pull request:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
cargo build --no-default-features --features lite
cargo build --no-default-features --features standard
cargo build --no-default-features --features full
```

## Architecture Decision Records (ADRs)

Significant technical choices (frameworks, persistence, protocols, dependencies) are recorded in `docs/adr/NNNN-title.md` with context, options considered, decision, and consequences.

## Licensing

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in OpenIDE is dual-licensed under `MIT OR Apache-2.0`, without additional terms or conditions.
