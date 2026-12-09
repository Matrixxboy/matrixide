# ADR-0002: Multi-Actor Edits (Actor-Tagged Op-Log vs Full CRDT)

- **Status:** Accepted
- **Date:** 2026-12-08
- **Phase:** 0 — Foundation

## Context

OpenIDE treats humans, AI agents, extensions, and external MCP clients as first-class concurrent writers through a single `openide-core` edit API (`plan/01-architecture.md`, `plan/03-agent-editing.md`). Key requirements:

1. Fast single-machine typing latency on large files (backed by a rope data structure such as `ropey`, `MIT`).
2. Every mutation tagged with an `Actor` (`Human`, `Agent(id)`, `Extension(id)`, `External(id)`).
3. Agent output modeled as multi-file **Proposals** (`Pending -> Accepted | Rejected -> Applied`) anchored to the buffer state when generated.
4. **Checkpoints** and **per-actor undo** (revert an agent's edits without losing subsequent human edits).
5. Permissive licensing (`MIT` / `Apache-2.0` only).

## Options Considered

1. **Actor-Tagged Op-Log with Span Rebasing (OT) over `ropey` (`MIT`)**
   - Maintain a `ropey::Rope` as the canonical text buffer paired with an append-only, actor-tagged operation log (`OpId`, `Revision`, `Actor`, byte/char span edit, inverse edit) and lightweight checkpoint markers.
   - Non-overlapping human and agent edits rebase deterministically using operational-transformation rules on linear spans; overlapping edits against a stale proposal revision are flagged explicitly as conflicts for user review instead of silently interleaving characters.
   - Per-actor undo computes inverse operations for an actor's target ops and transforms them across intervening operations by other actors.

2. **Full Sequence CRDT (`loro` `MIT` or `yrs` `MIT`)**
   - Built-in decentralized convergence without a central coordinator.
   - Trade-off: OpenIDE already routes all local writers through a single authoritative `openide-core` engine on `tokio`. Full CRDT tombstone metadata increases memory overhead for large local files, complicates atomic multi-file proposal staging/rejection, and makes semantic overlap detection (alerting the user when a human rewrote code targeted by a pending agent proposal) require extra diffing on top of the CRDT anyway.

## Decision

Adopt an **Actor-Tagged Operation Log with Span Rebasing over `ropey`** for `openide-core`, behind an internal buffer/history abstraction.

- **Single authority:** `openide-core` assigns monotonic `Revision` numbers to committed edits.
- **Proposals:** Store base `Revision` and target span edits. On `Accepted -> Applied`, non-overlapping edits rebase cleanly onto the current revision; overlapping edits report a conflict cleanly.
- **Per-actor undo & checkpoints:** Checkpoints snapshot revision markers; per-actor undo transforms inverse edits past newer operations by other actors.
- **Future multiplayer:** If distributed multi-user collaboration is added post-v1, a CRDT backend (such as `loro`, `MIT`) can be introduced behind `openide-core`'s internal history interface.

## Consequences

- **Positive:** Low memory overhead, fast rope-backed editing, explicit conflict handling for AI proposals, and clean transactional semantics for multi-file proposals and checkpoints.
- **Negative / Risks:** Requires thorough property/unit testing of span rebasing and per-actor inverse-op transformation in Phase 1 and Phase 5.
