---
id: TASK-2026-12-23-005
title: Reconcile orchestration preamble (capability-router/preflight/task structure) with the actual repo
complexity: standard
track: investigation
slice: foundation
status: done
assignee: technical_architect
origin: flagged by TASK-2026-12-23-001 closure
depends_on: none
created: 2026-12-23
---

# Source of truth

- The injected PMA orchestration preamble (top of agent context) references infrastructure that **does not exist in this repo**:
  - `src/lib/nomadworks/capability-router.ts` with `AGENT_CAPABILITY_PINS`, `spawnOverride`, and `F1`/`F2`/`F3` model-fallback tiers — **grep: 0 hits**.
  - `scripts/nomadworks-delegation-preflight.ts` — **does not exist** (running it errors: "Module not found").
  - `tasks/todo/`, `tasks/blocked/`, `tasks/done/`, `tasks/current.md`, `task-template.md` — **none exist**; the real task system is **flat** `tasks/TASK-YYYY-MM-DD-NNN-*.md` (up to `TASK-2026-12-23-001`).
- The real model-registration surface is the opencode configs (`.opencode/opencode.jsonc` + shared `/Users/Shared/opencode/config/opencode.json`) + the model-sync layer (`packages/server/src/model-sync/*`, `packages/server/src/local-llm/*`) + fallback envs (`CODENOMAD_OLLAMA_FALLBACK_MODEL`, `OLLAMA_FALLBACK_MODEL`) — **not** a capability-router file.

# Scope

The preamble describes an orchestration layer that the repo doesn't have, creating a drift that misleads every agent session (it was the reason the "mandatory preflight" could not be run for TASK-001). Investigate first, then choose a resolution:

- (a) **Implement** the referenced infra (capability-router SSOT + delegation-preflight + the task-folder structure) — large; would be a multi-slice effort.
- (b) **Correct/remove** the preamble so it matches the repo's real task + model-pinning surface (flat `tasks/`, opencode-config + model-sync registration, env-based fallbacks) — likely the right-sized fix.
- (c) **Document** the divergence explicitly (a "what exists vs what the preamble assumes" note) as an interim control.
- Decide which, and note the interplay with TASK-2026-12-23-002 (the `spawnOverride`/`F1-F3` fallback tiers the preamble describes are exactly what's missing when a dead model pin like `opencode-go/mimo-v2.5` breaks a spawn).

# Acceptance criteria

- **AC-1:** An investigation report listing every preamble reference that is absent vs present, with the real equivalent for each.
- **AC-2:** A chosen resolution (a/b/c) with rationale, and (if (a)) a slice decomposition; (if (b)) the corrected preamble text; (if (c)) the interim documentation.
- **AC-3:** No agent session is misled by the preamble after the chosen fix (or the divergence is explicitly documented as interim).
- **AC-4:** Evidence in `evidences/TASK-2026-12-23-005-reconcile-orchestration-preamble/`.

# Notes

- Highest value is (b): it makes the "mandatory preflight / capability-router" instruction stop pointing at non-existent files and aligns with the opencode-config + model-sync reality that TASK-001 used.
- Coordinate with TASK-2026-12-23-002 (model-pin guard) and TASK-2026-12-23-003 (prompt-ref guard): a real pre-spawn validation gate would cover both dead model pins and dead prompt refs.

# Closure — 2026-12-23

The "0 hits / file missing" source-of-truth is a CodeNomad-cwd scope error. StarWORLD has `capability-router.ts`, the preflight script, and `tasks/todo|done|blocked` + `current.md`. Chosen resolution **(c)**: document the divergence as interim (`evidences/TASK-2026-12-23-005-reconcile-orchestration-preamble/`, plus the CodeNomad `AGENTS.md` fact). Do not copy the StarWORLD router into CodeNomad, and do not rewrite the StarWORLD PMA preamble to the flat CodeNomad task layout. Follow-up (b) is a StarWORLD PMA qualifier that those paths are repo-root relative, plus renaming the `task-template.md` mention to `tasks/template.md`. No commit.
