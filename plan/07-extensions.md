# 07 — Extensions (Phase 8, later)

## Approach
WASM components via `wasmtime` (component model + WIT interfaces). Sandboxed, language-agnostic, safe to install.

## Capabilities
Extensions declare permissions in a manifest (fs paths, network hosts, run commands, edit buffers). User approves on install. Deny by default.

## API v0 scope
Commands, keybindings, themes, language/grammar packs, simple panels. Edits go through the core edit API as `Extension(id)` actors.

## Stability
Version the API (`ext-api 0.x`); document breaking changes; keep a compatibility shim policy once 1.0.

## Distribution
Manifest + `.wasm` package, install from a registry or Git URL. Registry design deferred.

## Not now
Do not design extension internals into earlier phases beyond keeping the edit API actor-aware.
