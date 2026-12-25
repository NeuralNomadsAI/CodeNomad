# Orchestrator Dispatch Protocol

**Status:** Draft v1 (2026-12-05)
**Scope:** How a NomadWorks task is assigned to an *independent orchestrator* that runs in its own session, spawns a managed agent process, and executes delegation/handover per this standard.
**Audience:** PMA (dispatching orchestrator), dispatched orchestrator sessions, Tech Lead, reviewers.

---

## 1. Review: how dispatching works today

### 1.1 Components that exist in this repo

| Layer | Path | Role |
| :-- | :-- | :-- |
| Orchestrator agent definition | `.nomadworks/agents/product_manager.md` | PMA persona: sole task assigner, owns closure, bounce-back/reopen protocols |
| Task registry | `tasks/{todo,blocked,done}/`, `tasks/current.md` | File-based lifecycle; moving a file between lanes *is* the state transition |
| Change proposals | `docs/scrs/SCR-*.md` | Negotiation phase; no code before approval |
| Evidence | `evidences/<task-id>/{SUMMARY.md,logs/,screenshots/}` | Mandatory closure packet for `implementation` tasks |
| Bridge (runtime dispatch) | `packages/server/src/server/routes/nomadworks-bridge.ts` | WS `nomadworks_invoke` → task file on disk → `watchTask` event bus → status/evidence back to client |
| DAG execution | `packages/server/src/plugins/tokidapp/orchestrator/` (`dag-engine`, `workflow-executor`, `invokePmaNode`) | Multi-node executions; PMA delegate nodes become task files with `executionId`/`executionNodeId` frontmatter and evidence backlinks |
| Knowledge cache | `packages/server/src/plugins/tokidapp/concierge/knowledge-cache.ts` | Warm architecture digest (5-min TTL) consumed by voice/realtime sessions |

### 1.2 Current dispatch flow (as-built)

```
Client (TokiDAPP / voice / CLI)
  │ WS: nomadworks_invoke {intent, agentType, track, sessionId}
  ▼
nomadworks-bridge.createTaskFile()
  ├─ idempotency cache: sessionId::track::intent → existing taskId (no dupes)
  ├─ writes tasks/todo/TASK-<slug>.md (YAML frontmatter: task_id, agentType,
  │    complexity, track, slice, status: created, progress_*)
  └─ appends to tasks/current.md (## Bridge-Initiated Tasks)
  ▼
watchTask(taskId) — ProgressEventBus + fs.watch fallback
  ├─ updateTaskProgress() writes progress_stage/message to frontmatter AND emits
  └─ streams nomadworks_task_status / agent_progress to subscribers
  ▼
Specialist session executes from the task file (source of truth on disk)
  ▼
Completion → collectEvidence() reads evidences/<taskId>/SUMMARY.md
  └─ (execution mode) apiPut backlinks evidence to the DAG node
```

### 1.3 Gaps vs. the "independent orchestrator" goal

1. **No session spawn.** The bridge creates task *files*, but the actual specialist work runs inside whichever session picks the file up. There is no `spawn → session_id → managed process` step the dispatcher controls.
2. **Orchestrator role is monolithic.** PMA both assigns *and* is expected to retain lifecycle control; there is no defined "orchestrator session" that owns one task end-to-end and delegates downward.
3. **Handover contract is implicit.** The `Specialist Output Contract` (role_contracts) exists, but there is no formal handover *message* format between sessions (dispatcher ↔ dispatched orchestrator ↔ specialists).
4. **Hindsight is not wired.** No `hindsight` references exist in this repo's code. The Hindsight memory system (retain/recall/reflect, memory banks, `document_id` upsert) is available as a skill but is not part of the dispatch loop. Session learnings, task outcomes, and handover records are not persisted to a durable memory bank.
5. **Status vocabulary drift is papered over.** `normalizeStatus` maps ~11 frontmatter spellings to a canonical set; the protocol should mandate the canonical vocabulary at write time instead.

---

## 2. Standard protocol: independent orchestrator dispatch

### 2.1 Actors

| Actor | Definition |
| :-- | :-- |
| **Dispatcher** | The session that receives the intent (user, PMA, or DAG node). Assigns exactly one task and spawns one orchestrator process. |
| **Orchestrator (dispatched)** | A *managed process running in its own session* for one task. Owns the task lifecycle, delegates to specialists, reports back. |
| **Specialist** | Bounded subagent (developer, qa_engineer, tech_lead, …) that receives a task file + handover message and returns the Specialist Output Contract. |

### 2.2 Lifecycle (state machine)

```
ASSIGNED → SPAWNED → IN_PROGRESS ⇄ BLOCKED → REVIEW → COMPLETED | FAILED | CANCELLED
```

Every transition is recorded **two ways**: (a) task-file frontmatter `status:` using the *canonical* vocabulary (`created|queued|in_progress|blocked|review|completed|failed|cancelled`), and (b) a handover message (Section 2.5). Lane moves (`tasks/todo|blocked|done/`) mirror the status: `blocked` lane ⇄ `blocked` status; `done` lane ⇄ `completed`.

### 2.3 Spawning the orchestrator process

**Rules:**

1. **One task, one session, one process.** The dispatcher never executes the task it assigned. It spawns (or delegates via the Agent tool) and then only supervises.
2. **The task file is the contract.** The spawn prompt must contain: absolute path to the task file, the canonical `task_id`, and the instruction to *read the task file in full before acting*. A delegation without a task file is refused (PMA rule, retained).
3. **Spawn record.** On spawn, the dispatcher writes into the task frontmatter:
   - `orchestrator_session_id:` — the spawned session's identifier
   - `orchestrator_pid:` — the managed process PID (for supervised kill/restart)
   - `dispatched_at:` — ISO 8601 timestamp
4. **Supervision.** The dispatcher watches via the bridge event bus (`watchTask`), not polling. A `blocked` status from the orchestrator is the only way work pauses; otherwise the dispatcher expects `progress_*` heartbeats and a terminal status.
5. **Bounce-back / reopen.** On rejection during review, resume the *same* orchestrator: reuse the same `orchestrator_session_id` and, where the runtime supports it, the same Task tool `task_id`. Never spawn a replacement for a paused/running orchestrator of the same task.

### 2.4 Standard task file frontmatter (dispatched tasks)

```yaml
---
task_id: TASK-YYYY-MM-DD-NNN-<slug>
title: "<one line>"
complexity: tiny | standard | complex
track: implementation | investigation | spec | deep_research
slice: foundation | core | logic | ui | polish | qa | docs
status: created            # canonical vocabulary only — see nomadworks-bridge.ts STATUS_ALIASES
assignee: <specialist-role>
scr: SCR-YYYY-MM-DD-NNN    # required for behavior changes
origin: <parent task or evidence>
created: YYYY-MM-DD
# dispatcher-written on spawn:
orchestrator_session_id: <id>
orchestrator_pid: <pid>
dispatched_at: <ISO 8601>
progress_stage: thinking | tool_call | tool_result | executing | reviewing | blocked | complete | error
progress_message: "<one line>"
progress_pct: 0
---
```

The allowed `track` values live in `packages/server/src/server/routes/nomadworks-task-tracks.ts`; the bridge refuses others.

**`deep_research` track.** Owned by the `deep_research` agent (`.opencode/agent/deep_research.md`), which gathers from many sources and saves a cited report at `evidences/<task_id>/SUMMARY.md`. It changes no code, so it needs no `logs/` or `screenshots/` and may run next to an implementation task. Ways to start one:

- In a CodeNomad session: `/deep-research <question>`, or pick the `deep_research` agent.
- TokiDAPP chat: `/deep-research <question>` or `@deep_research <question>`; voice: ask for deep research.
- Socket: `nomadworks_invoke` with `track: "deep_research"` (`agentType` may be left out).

The last two create a task file, which a session then picks up (gap 1 in Section 1.3). Web search needs OpenCode's `websearch` tool (the OpenCode provider, or `OPENCODE_ENABLE_EXA=1`); without it the agent can only open pages it knows or is given, and the report says so.

### 2.5 Handover standard protocol (message format)

All inter-session handovers are signed, structured, and idempotent. First line is always the PMA signature form:

```
[Agent Message] From: <agent> To: <agent> Re: <task_id> Kind: <handover-kind>
```

Kinds: `dispatch` (dispatcher → orchestrator), `delegate` (orchestrator → specialist), `return` (specialist → orchestrator), `report` (orchestrator → dispatcher), `bounce` (review rejection), `handback` (final closure).

**Required body sections per kind:**

| Kind | Sections |
| :-- | :-- |
| `dispatch` | Task file path · Constraints (scope, no-go list) · Evidence destination (`evidences/<task_id>/`) · Memory bank + tags to write at closure |
| `delegate` | Task file path · Disjoint write scope (files/dirs the specialist may touch) · Acceptance criteria subset |
| `return` | Summary · Work Performed · AC Coverage · Documentation Impact · Open Risks · Recommended Next Step *(Specialist Output Contract, mandatory)* |
| `report` | Status transition · Evidence packet path · AC traceability · Memory-retain confirmation (Section 3) · Blockers |
| `bounce` | Failed AC list · Repro/evidence · Instruction to resume same `task_id` |
| `handback` | Final status · Committed SHA · Archive/lane move · Memory-retain confirmation · Closure authority signature |

### 2.6 Delegation rules for the dispatched orchestrator

1. Classify on intake: `complexity` + `track` + `slice` before any work (PMA complexity-first rule).
2. One specialist per slice; concurrent specialists only with **disjoint write scopes**.
3. Never implement delegated work yourself when a specialist owns it (mirrors PMA's no-technical-implementation rule, applied one level down).
4. Escalate per the 3-Attempt Rule; on escalation, send `bounce`-style `report` to the dispatcher with the failing evidence, not a retry of the same approach.
5. Closure gate: evidence packet exists (`SUMMARY.md` + `logs/` [+ `screenshots/` for UI]), all ACs traced, docs updated or explicitly marked N/A, then `report` → dispatcher closes.

---

## 3. Hindsight knowledge-base integration (required at closure)

Every dispatched task retains its outcome to a Hindsight memory bank so future dispatches recall prior context. Hindsight is not yet wired in this repo; this section is the target contract.

**Bank layout:** one bank per project area (e.g. `codenomad-orchestration`), scoped by tags.

**Retain at closure (mandatory, in the `handback` message):**

```python
client.retain(
    bank_id="codenomad-orchestration",
    items=[{
        "content": full_session_record,        # raw handover chain, never pre-summarized
        "document_id": task_id,                  # stable: re-retain upserts, never duplicates
        "tags": [f"task:{task_id}", f"topic:{track}", f"slice:{slice}", "team:nomadworks"],
        "context": f"NomadWorks orchestration record for {task_id}: {title}",
        "timestamp": dispatched_at,
    }],
)
```

**Recall at dispatch (dispatcher, before spawn):** `recall(query=<intent>, tags=["topic:"+track], budget="mid")` to surface prior failures/decisions for the same track; attach hits to the `dispatch` handover.

**Rules:**
- `document_id` = `task_id` always (upsert semantics).
- Never retain secrets (API keys, tokens) — redact before retain; same policy as SCR-002 AC-4.
- Retain happens **after** the terminal status write; do not retain-and-recall in the same turn.
- A `report` is only accepted by the dispatcher when it confirms the retain (fact IDs or async-retain confirmation).

---

## 4. Git execution for updates

1. **Branch & scope.** Dispatched work commits on the active branch (or a dedicated task branch when the dispatcher specifies one in `dispatch`). Only paths belonging to the task are staged — never `git add -A`.
2. **Commit message.** `<type>(<scope>): <task_id> <summary>` + body explaining *why*, AC coverage, and verification (repo commit-message policy).
3. **Atomic closure.** Code + truth docs + evidence packet + task-file lane move land in one commit; the SCR (if any) is marked `Implemented` in the same commit.
4. **Orchestrator commit authority.** The dispatched orchestrator may commit only what the `dispatch` message authorized; final push/merge authority stays with the dispatcher (PMA).
5. **Post-commit.** `git status` must be clean for task paths before `handback`; the commit SHA is recorded in the `handback` message and in the task file frontmatter (`closed_sha:`).

---

## 5. Minimal dispatch checklist (dispatcher)

1. Recall prior context from Hindsight (or note absence).
2. Create/confirm task file with canonical frontmatter (2.4).
3. Spawn orchestrator process in its own session; record `orchestrator_session_id` / `orchestrator_pid` / `dispatched_at`.
4. Send signed `dispatch` handover (2.5) with task path, constraints, evidence destination, memory tags.
5. Supervise via event bus; handle `blocked` reports; apply 3-Attempt escalations.
6. On `handback`: verify evidence + git cleanliness + retain confirmation → move task to `tasks/done/` → close.

---

## 6. Known deviations & open items

- The bridge today writes `status: created` and lane files but does **not** spawn sessions; `orchestrator_session_id`/`orchestrator_pid` frontmatter and the spawn step are the main net-new additions this protocol defines.
- Hindsight integration is contract-only in this repo (no code references). Wiring it into `nomadworks-bridge.ts` closure (`collectEvidence`) is a follow-up SCR.
- `docs/core/` currently does not exist as committed files in this repo; this document is the first `docs/core/` artifact. PMA persona references (`docs/core/agent_orchestration.md`, `task_model.md`, `role_contracts.md`) are embedded in `.nomadworks/agents/product_manager.md` for now.
