# 06 — Editions and Release

## Feature flags
```toml
[features]
default = ["standard"]
lite = []
standard = ["lite", "providers", "agent", "mcp"]
full = ["standard", "ext-host"]
```
Build: `cargo build --release --no-default-features --features lite`

## Versioning
SemVer + edition suffix: `1.2.0-lite`, `1.2.0-standard`, `1.2.0-full`. Channels: stable, beta, nightly (`YYYYMMDD`).

## Distribution
- `cargo-dist` for installers and GitHub Releases (Win/macOS/Linux)
- Homebrew, winget, AUR, Flatpak/AppImage
- Signed releases + checksums; reproducible builds as a goal
- In-app update check (opt-in), per channel

## CI matrix
OS x edition x channel. Every PR builds all three editions.

## Community
LICENSE (Apache-2.0 or MIT), CONTRIBUTING, CODE_OF_CONDUCT, issue templates, ADR process, good-first-issue labels.
