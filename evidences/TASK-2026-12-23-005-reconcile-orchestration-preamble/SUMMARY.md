# TASK-2026-12-23-005 — Reconcile orchestration preamble with the actual repo

## 0. TL;DR

The TASK-005 source-of-truth claim (“capability-router / preflight / task
folders do not exist”) is true **only inside the CodeNomad checkout**. Those
files exist in StarWORLD, which is the repo the PMA preamble is written for.

`~/starworld/CodeNomad` is a symlink to `~/tokenizin/CodeNomad`. Relative
preamble paths resolve to StarWORLD when the session is opened through the
symlink location, and miss when the same files are opened through the
physical `tokenizin/CodeNomad` path.

**Chosen resolution: (c)** — document the divergence as an interim control.
Do **not** implement a second capability-router inside CodeNomad (a). Do
**not** rewrite the StarWORLD PMA preamble to match CodeNomad’s flat
`tasks/` layout (the original (b) recommendation). That rewrite would break
the real StarWORLD orchestration surface.

## 1. Why the original grep reported 0 hits

The investigation that opened this task grepped and ran preflight from the
CodeNomad working tree. CodeNomad is a nested product repo, not the
NomadWorks root.

| Probe | CodeNomad cwd | StarWORLD cwd |
|---|---|---|
| `src/lib/nomadworks/capability-router.ts` | ABSENT | PRESENT |
| `scripts/nomadworks-delegation-preflight.ts` | ABSENT | PRESENT |
| `tasks/todo` `tasks/done` `tasks/blocked` `tasks/current.md` | ABSENT | PRESENT |
| `bun scripts/nomadworks-delegation-preflight.ts technical_architect` | `Module not found` | prints PRIMARY / F1 / F2 / F3 |
| Task files | 21 flat `tasks/TASK-*.md` | 696 todo / 462 done / 8 blocked |

Logs: `logs/01-codenomad-inventory.txt`, `logs/02-starworld-inventory.txt`,
`logs/03-preflight-codenomad-cwd.txt`, `logs/04-preflight-starworld-cwd.txt`.

## 2. AC-1 inventory — preamble reference vs real equivalent

Two PMA files are in play:

1. StarWORLD `.nomadworks/agents/product_manager.md` — contains the
   capability-router / preflight / F1-F2-F3 block.
2. CodeNomad `.nomadworks/agents/product_manager.md` — no capability-router
   block, but still tells PMA to create `tasks/todo/` and `tasks/current.md`.

CodeNomad `.opencode/opencode.jsonc` loads PMA with
`{file:../../.nomadworks/agents/product_manager.md}`.

| Preamble reference | StarWORLD (PMA home) | CodeNomad physical tree | Real equivalent |
|---|---|---|---|
| `src/lib/nomadworks/capability-router.ts` (`AGENT_CAPABILITY_PINS`, `spawnOverride`) | PRESENT | ABSENT | StarWORLD file; CodeNomad model pins live in `.opencode/opencode.jsonc` |
| `scripts/nomadworks-delegation-preflight.ts` | PRESENT; live run succeeds | ABSENT; live run fails | Run from `~/starworld`, or `~/starworld/scripts/...` |
| F1 / F2 / F3 fallback tiers | Implemented by preflight + `F3_FALLBACK_MODEL = ollama/qwen4:latest` | Not implemented as a router | CodeNomad fallback is env-based: `CODENOMAD_OLLAMA_FALLBACK_MODEL` (opencode-plugin, default `qwen3.6:latest`) and `OLLAMA_FALLBACK_MODEL` (voice, default `qwen3:8b`) |
| `tasks/todo/` `tasks/blocked/` `tasks/done/` `tasks/current.md` | PRESENT | ABSENT | CodeNomad uses flat `tasks/TASK-YYYY-MM-DD-NNN-*.md` |
| `task-template.md` | ABSENT under that name | ABSENT | StarWORLD real file is `tasks/template.md` |
| Model registration | OpenCode + CodeNomad model-sync cache | `.opencode/opencode.jsonc` (`model: ollama/qwen3.8:27b`), shared `/Users/Shared/opencode/config/opencode.json`, `packages/server/src/model-sync/*`, `packages/server/src/local-llm/*` | Matches the TASK-005 “real surface” note for CodeNomad itself |

Path-resolution trap (`logs/05-prompt-path-resolution.txt`):

- Config opened as `~/starworld/CodeNomad/.opencode/opencode.jsonc`:
  lexical `../../.nomadworks/...` → `~/starworld/.nomadworks/...` **EXISTS**
- Same file opened as `~/tokenizin/CodeNomad/.opencode/opencode.jsonc`:
  `../../.nomadworks/...` → `~/tokenizin/.nomadworks/...` **MISSING**
- Shared OpenCode config: `~/.config/opencode/.nomadworks` → StarWORLD

This is the same class of false miss as TASK-2026-12-23-003: the files
exist, but only when resolved from the StarWORLD-side location.

## 3. AC-2 chosen resolution

Rejected:

- **(a) Implement the infra in CodeNomad.** The SSOT, preflight, validate:ci
  `DELEGATION_POLICY` gate, and StarWORLD task folders already exist one
  directory up. A CodeNomad copy would be a second source of truth.
- **(b) as originally scoped** (rewrite the preamble to CodeNomad’s flat
  tasks + model-sync). The injected StarWORLD preamble is correct for
  StarWORLD PMA sessions. Rewriting it to CodeNomad’s layout would mislead
  the repo that actually owns `capability-router.ts`.

Chosen: **(c) Document the divergence as interim.**

Interim operating rules (also recorded in CodeNomad `AGENTS.md`):

1. NomadWorks preamble paths (`capability-router`, preflight, `tasks/todo`,
   `tasks/current.md`) are **StarWORLD-root relative**. From a CodeNomad
   cwd, run `cd ~/starworld && bun scripts/nomadworks-delegation-preflight.ts <agent-id>`.
2. CodeNomad’s own work tracking stays the flat `tasks/TASK-*.md` files in
   this repo. Do not invent `tasks/todo` here to satisfy the preamble.
3. CodeNomad model pinning stays opencode config + model-sync + fallback
   envs. Dead pins (TASK-002) and prompt refs (TASK-003) are guarded by the
   CodeNomad validators, not by a local capability-router.
4. Open CodeNomad as `~/starworld/CodeNomad` when the PMA prompt ref must
   resolve `../../.nomadworks` to StarWORLD.

Follow-up (b), **not done in this investigation**, belongs in StarWORLD
PMA text: add an explicit “paths are relative to the StarWORLD repo root”
qualifier, and rename the `task-template.md` mention to `tasks/template.md`.
CodeNomad’s local PMA copy still names `tasks/todo/` / `task-template.md`
and should be aligned to the flat task layout in a later docs slice.

## 4. Interplay with TASK-002 / TASK-003

TASK-002 removed dead `opencode-go/mimo-v2.5` pins and added a static pin
guard. TASK-003 added a prompt-ref guard and showed that a wrong `--base`
produces false misses.

The StarWORLD preflight **does** exist and already prints F1/F2/F3. The
TASK-001 failure to run “mandatory preflight” was a cwd/path error, not
missing infra. A future pre-spawn gate in CodeNomad should call the
StarWORLD preflight by absolute path, then the two CodeNomad validators.

TASK-002’s closure note “No `capability-router.ts` exists” is true for the
CodeNomad tree and false for StarWORLD. This packet is the correction.

## 5. AC-3 — sessions after this interim

This investigation does not change the StarWORLD PMA prompt. Until the
follow-up qualifier lands, CodeNomad `AGENTS.md` and this packet are the
explicit interim documentation required by AC-3.

A CodeNomad-cwd agent that still follows the StarWORLD preamble literally
will fail preflight; the documented recovery is to re-run from `~/starworld`.

## 6. Acceptance

| AC | Status | Evidence |
|---|---|---|
| AC-1 investigation report, absent vs present, real equivalent | PASS | §2 + `logs/` |
| AC-2 chosen resolution (c) with rationale | PASS | §3 |
| AC-3 divergence documented as interim | PASS | §3–§5 + `AGENTS.md` fact |
| AC-4 evidence folder | PASS | this directory |

## 7. Out of scope

- No capability-router or preflight copy into CodeNomad
- No StarWORLD PMA prompt edit
- No commit
