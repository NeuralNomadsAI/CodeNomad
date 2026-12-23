# TASK-2026-12-23-002 — Fix `dev_ops` / `infra_sme` `opencode-go/mimo-v2.5` pin drift

## What was wrong
`infra_sme` and `dev_ops` in `.opencode/opencode.jsonc` were pinned to
`"model": "opencode-go/mimo-v2.5"`. That pin is dead twice over:
1. OpenCode Go no longer serves `mimo-v2.5` — live spawn error:
   `Model mimo-v2.5 isn't included in OpenCode Go. See the models it includes at https://opencode.ai/console/go.`
   (first observed in TASK-2026-12-23-001, where `dev_ops` was worked around by
   spawning on `ollama/qwen3.8:27b` explicitly).
2. `OPENCODE_GO_API_KEY` is unset, so a live `/v1/models` probe returns
   `Invalid credential` even if the catalog were reachable.

Any spawn of `dev_ops` or `infra_sme` failed at model resolution.

## Fix applied (option a, DRY — per PMA pre-sync decision)
Removed the two dead `"model": "opencode-go/mimo-v2.5",` lines so both agents
inherit the global `"model": "ollama/qwen3.8:27b"` (top-level, L3) — consistent
with every other agent in the file. The `opencode-go` provider block was left
untouched (out of scope; noted as a follow-up).

Exact diff (pre-edit backup → fixed):

```diff
     "infra_sme": {
-      "model": "opencode-go/mimo-v2.5",
       "description": "Infrastructure SME — ...",
...
     "dev_ops": {
-      "model": "opencode-go/mimo-v2.5",
       "description": "DevOps — ...",
```

- `infra_sme` and `dev_ops` were the **only** two agents with an explicit
  `model` key, and in each case it was the **first** key (followed by
  `description`), so removing it left no trailing-comma / structural problem.
- Fixed config still parses as **strict JSON** (`python3 -c "import json; json.load(...)"`).
- No `opencode-go/mimo-v2.5` pin remains in the repo config (0; was 2).

## Shared config audit (PMA decision: no edits needed — verified)
`/Users/Shared/opencode/config/opencode.json` declares the `opencode-go`
provider and `mimo-v2.5`, but **no agent pins to `opencode-go/mimo-v2.5`**
(`grep -c '"opencode-go/mimo-v2.5"'` = 0; its 45 agents pin to `ollama/*`).
The repo `.opencode/opencode.jsonc` is a regular file (not a symlink), and the
shared config is a separate file — so no edits were required there. The guard
was run against it too: **PASS, 23 pins checked, 0 dead**.

## Guard added (AC-3 — deterministic, KISS, no deps)
`scripts/validate-opencode-agent-pins.mjs` (Node core only; runs under `node` or
`bun`). For each config it:
1. **Structural check** — every `agent[name].model` (and the top-level `model`
   default that un-pinned agents inherit) must resolve to a model declared under
   `provider[provider].models` in the same config. Catches typos / undeclared /
   renamed models.
2. **Known-dead registry** — a small, human-maintained `KNOWN_DEAD` map of pins
   that are structurally declared but unreachable in the live provider catalog
   (here `opencode-go/mimo-v2.5`). This is the documented interim control: a
   purely static "is it declared?" check cannot know OpenCode Go dropped
   `mimo-v2.5` while the config still declares it, so the registry records that
   fact deterministically — no network, no creds. Prune an entry when the model
   returns to the live catalog.

JSONC comments (`//` and `/* */`) are stripped by a string-aware scanner so
URLs (`https://…`) and `${env:…}` values inside strings are preserved. Proven by
`logs/guard-jsonc-selftest.log`.

## Evidence (this folder / logs/)
| File | Expectation | Result |
| --- | --- | --- |
| `guard-fixed-config.log` | PASS on fixed repo config | PASS — 1 pin checked, 0 dead, exit 0 |
| `guard-backup.log` | FAIL on pre-edit backup, naming both pins | FAIL — 2 dead (`infra_sme`, `dev_ops` → `opencode-go/mimo-v2.5`), exit 1 |
| `guard-shared-config.log` | PASS on shared config (completeness) | PASS — 23 pins checked, 0 dead, exit 0 |
| `guard-jsonc-selftest.log` | comments stripped, URLs intact, dead pin caught | FAIL-as-expected (1 dead pin in fixture), exit 1 |
| `config-diff.txt` | unified + git diff, strict-JSON checks, dead-pin counts | recorded |

The backup FAIL and the fixed PASS together **prove the guard catches the exact
defect** (naming both `opencode-go/mimo-v2.5` pins) and that the fix clears it.

## AC coverage
- **AC-1** ✅ No `opencode-go/mimo-v2.5` pin remains in the repo config (0; was
  2); both `dev_ops` and `infra_sme` now inherit the available
  `ollama/qwen3.8:27b`. Shared config verified clean (0 dead pins).
- **AC-2** ⏳ Deferred to PMA: live spawn of `dev_ops` + `infra_sme` will be
  verified by PMA directly after this handoff.
- **AC-3** ✅ `scripts/validate-opencode-agent-pins.mjs` exists and catches the
  dead pin (FAIL on backup, PASS on fixed). Documented interim control.
- **AC-4** ✅ This folder (`SUMMARY.md` + `logs/`).

## Follow-ups (out of scope, noted)
- The `opencode-go` provider block still declares `mimo-v2.5` and points at a
  catalog that no longer serves it. Consider removing that dead declaration
  (and/or repointing `opencode-go` to a live model) so the `KNOWN_DEAD`
  registry entry can be pruned and the provider block stops advertising a model
  it can't serve.
- `scripts/validate-opencode-agent-pins.mjs` is a static guard. A live-catalog
  reachability check (when `OPENCODE_GO_API_KEY` is set) would supersede the
  `KNOWN_DEAD` registry and could be wired into a pre-spawn hook / CI gate.
