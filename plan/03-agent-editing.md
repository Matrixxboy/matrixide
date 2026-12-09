# 03 — Agent + Human Editing

## Model
- All writers (human, agent, extension, external MCP client) go through the `core` edit API with an **actor tag**.
- Concurrent edits are merged via CRDT/op log (decision: ADR-0002).
- Agent output becomes a **Proposal** (multi-file edit set), rendered as a diff.

## Proposal lifecycle
`Pending -> Accepted | Rejected -> Applied`. Auto-apply only at Autonomous level.

## Checkpoints and undo
- Auto-checkpoint before each agent run and before each applied proposal.
- **Per-actor undo:** revert agent changes without losing human edits made since.
- Restore-to-checkpoint for whole-run rollback.

## Permission levels
| Level | Read | Edit | Run commands | Network/MCP tools |
|---|---|---|---|---|
| Read-only | yes | no | no | ask |
| Ask-first (default) | yes | proposal | ask | ask |
| Autonomous | yes | auto-apply | allowlist | allowlist |

Per-tool and per-path allow/deny lists; project config can restrict but not exceed user config.

## Built-in agent tools
`read_file`, `list_dir`, `search`, `edit` (returns proposal), `run_command` (sandboxed, cwd-bound), `diagnostics`, `git_diff`. External tools arrive via MCP.

## Loop
1. Build context (open files, selection, diagnostics, user prompt; budget tokens)
2. Call provider (streaming) with tool schemas
3. Execute tool calls under permissions; collect proposals
4. Feed results back; stop on completion, user cancel, or step/cost limit
5. Present proposals for review

## Safety
- Step, time, and cost limits per run
- Treat tool output and file contents as untrusted (prompt-injection aware); never let them change permissions
- Full audit log of agent actions
