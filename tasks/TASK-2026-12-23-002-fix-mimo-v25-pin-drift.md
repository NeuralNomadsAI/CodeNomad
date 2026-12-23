---
id: TASK-2026-12-23-002
title: Fix dev_ops / infra_sme opencode-go/mimo-v2.5 pin drift (blocks agent spawns)
complexity: standard
track: implementation
slice: foundation
status: done
assignee: tech_lead
origin: flagged by TASK-2026-12-23-001 closure (most impactful follow-up)
depends_on: none
created: 2026-12-23
---

# Source of truth

- `/Users/alexshapiro/starworld/CodeNomad/.opencode/opencode.jsonc` — `opencode-go` provider (L279) declares model `mimo-v2.5` (L287-288); `infra_sme` (L451) and `dev_ops` (L461) are pinned to `"model": "opencode-go/mimo-v2.5"`.
- `/Users/Shared/opencode/config/opencode.json` — also declares `mimo-v2.5` / `mimo-v2.5-pro` / `xiaomi/mimo-v2.5*` (L11195/11205/13087/13102); audit whether the same agent pins exist there.
- Evidence of the failure: TASK-2026-12-23-001 first `dev_ops` spawn failed immediately with `Model mimo-v2.5 isn't included in OpenCode Go. See the models it includes at https://opencode.ai/console/go.` (workaround: spawned on `ollama/qwen3.8:27b` explicitly).

# Scope

`opencode-go/mimo-v2.5` was removed from OpenCode Go's live catalog, but both `dev_ops` and `infra_sme` still pin to it — so **any spawn of either agent fails at model resolution** (the most impactful follow-up: two core ops agents are currently unspawneable by their configured model).

- Decide the replacement model and repoint both pins in the repo config. Options (choose + record):
  - (a) global default `ollama/qwen3.8:27b` (local, available, tools+reasoning — what 001 ran on);
  - (b) `opencode-go/<a model that OpenCode Go currently lists>` — discover the live list first (the console link in the error);
  - (c) `xiaomi/mimo-v2.5-pro` or another provider that still serves a MiMo-class model (present in the shared config).
- Audit `/Users/Shared/opencode/config/opencode.json` for the same pins and fix in parallel (the effective config is the shared one via symlink).
- Add a guard so a dead provider/model pin cannot silently break agent spawns (e.g. a pre-spawn reachability check, or a CI/gate that validates each agent `model` against the live provider catalog).

# Acceptance criteria

- **AC-1:** No `opencode-go/mimo-v2.5` pin remains in either the repo or shared config; both `dev_ops` and `infra_sme` resolve to a model that is actually available.
- **AC-2:** Spawning `dev_ops` and `infra_sme` (fresh subagent) succeeds without a model-resolution error.
- **AC-3:** A guard/test exists that catches a dead provider/model pin before it blocks a spawn (or a documented manual check is recorded as the interim control).
- **AC-4:** Evidence in `evidences/TASK-2026-12-23-002-fix-mimo-v25-pin-drift/` (the successful spawn logs + the guard).

# Notes

- This is the highest-impact item: until fixed, `dev_ops`/`infra_sme` require an explicit model override on every spawn (as was done for TASK-001).
- Coordinate with TASK-2026-12-23-005 (the preamble references `spawnOverride`/`F1/F2/F3` model-fallback tiers that assume a `capability-router.ts` which does not exist — see that task).

# Post Implementation Task Updates

## tech_lead: Post Implementation Expectations

**Implementation complete (option a, DRY — per PMA pre-sync decision). AC-2 deferred to PMA.**

### Files changed
- `.opencode/opencode.jsonc` — removed the two dead `"model": "opencode-go/mimo-v2.5",`
  lines (`infra_sme` first key, `dev_ops` first key). Both now inherit the global
  `"model": "ollama/qwen3.8:27b"` (L3). `opencode-go` provider block left untouched
  (out of scope). Fixed config still parses as strict JSON; 0 dead pins remain (was 2).
- `.gitignore` — added `.opencode/opencode.jsonc.bak-*` (timestamped backup rule) so the
  rollback snapshot stays untracked. (Project already ignores `.env.backup.*`.)
- `scripts/validate-opencode-agent-pins.mjs` — new deterministic guard (Node core only;
  `node` or `bun`; no deps). Structural declared-model check + documented `KNOWN_DEAD`
  registry (interim control for AC-3). String-aware JSONC comment stripping.
- `evidences/TASK-2026-12-23-002-fix-mimo-v25-pin-drift/` — `SUMMARY.md` + `logs/`
  (`guard-fixed-config.log`, `guard-backup.log`, `guard-shared-config.log`,
  `guard-jsonc-selftest.log`, `config-diff.txt`).
- `.opencode/opencode.jsonc.bak-TASK-2026-12-23-002.1797991689` — timestamped rollback
  snapshot (untracked via the new gitignore rule; **not** part of the commit surface).

### Guard results (evidence in `logs/`)
- Fixed repo config → **PASS** (1 pin checked, 0 dead, exit 0).
- Pre-edit backup → **FAIL** naming both `opencode-go/mimo-v2.5` pins
  (`infra_sme`, `dev_ops`), exit 1 — proves the guard catches the exact defect.
- Shared config `/Users/Shared/opencode/config/opencode.json` → **PASS** (23 pins, 0 dead).
- JSONC self-test → comments stripped + URLs-with-`//` preserved + dead pin caught.

### Shared config (verified per PMA "no edits needed")
`grep -c '"opencode-go/mimo-v2.5"'` on the shared config = **0**; its 45 agents pin to
`ollama/*`. The repo `.opencode/opencode.jsonc` is a regular file, not a symlink, and the
shared config is a separate file — so no edits were required there.

### AC status
| AC | Status | Evidence |
| --- | --- | --- |
| AC-1 No `opencode-go/mimo-v2.5` pin in repo config; both agents resolve to an available model | ✅ DONE | 0 dead pins (was 2); `infra_sme`/`dev_ops` inherit `ollama/qwen3.8:27b`; strict-JSON parse OK; shared config also 0 dead |
| AC-2 Live spawn of `dev_ops` + `infra_sme` succeeds, no model-resolution error | ⏳ PENDING (PMA) | To be verified by PMA directly after this handoff |
| AC-3 Guard/test catches a dead pin before it blocks a spawn | ✅ DONE | `scripts/validate-opencode-agent-pins.mjs`; FAIL on backup, PASS on fixed (documented interim control) |
| AC-4 Evidence in `evidences/TASK-2026-12-23-002-fix-mimo-v25-pin-drift/` | ✅ DONE | `SUMMARY.md` + `logs/` (PASS/FAIL outputs + config diff) |

### Open risks / follow-ups (out of scope, noted for PMA)
- The `opencode-go` provider block still declares `mimo-v2.5` and points at a catalog
  that no longer serves it. Recommend removing the dead declaration and/or repointing the
  provider so the `KNOWN_DEAD` registry entry can be pruned.
- The guard is static. A live-catalog reachability check (gated on `OPENCODE_GO_API_KEY`)
  would supersede `KNOWN_DEAD` and could be wired into a pre-spawn hook / CI gate.
- No `capability-router.ts` exists (per TASK-005 note) — the `spawnOverride`/`F1/F2/F3`
  fallback tiers referenced in the preamble are not yet implemented; this fix does not add
  them. `infra_sme`/`dev_ops` will resolve on `ollama/qwen3.8:27b` until then.

### Recommended next step
PMA: run the AC-2 live-spawn verification of `dev_ops` + `infra_sme`, then close the task
and commit the changed surface (`.opencode/opencode.jsonc`, `.gitignore`,
`scripts/validate-opencode-agent-pins.mjs`, `evidences/TASK-2026-12-23-002-fix-mimo-v25-pin-drift/`,
this task file). The `.opencode/opencode.jsonc.bak-*` snapshot is intentionally untracked.
