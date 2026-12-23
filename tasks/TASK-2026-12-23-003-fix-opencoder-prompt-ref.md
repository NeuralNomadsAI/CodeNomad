---
id: TASK-2026-12-23-003
title: Fix opencoder agent missing prompt-file reference
complexity: standard
track: implementation
slice: logic
status: done
assignee: tech_lead
origin: flagged by TASK-2026-12-23-001 closure
depends_on: none
created: 2026-12-23
resolved: 2026-12-23
---

# Source of truth

- `/Users/alexshapiro/starworld/CodeNomad/.opencode/opencode.jsonc` — `opencoder` agent (L291-295) is `mode: "primary"` with `"prompt": "{file:../../.opencode/agents/opencoder.md}"`.
- **FALSE POSITIVE (pre-sync correction, PMA + tech_lead, 2026-12-23):** the original premise — that this ref is broken and `.opencode/agents/opencoder.md` is missing — is **wrong**. The ref resolves relative to the **config file's directory** (as OpenCode does), to `/Users/alexshapiro/starworld/.opencode/agents/opencoder.md`, which **exists** (24,398 bytes). No `opencoder.md` was created and no config was edited.

# Resolution: false positive confirmed; residual = a deterministic ref guard (AC-3)

## Why the flag was wrong

The ref resolves relative to the config file's **own directory**, not the repo root or cwd:

```
base  = <config dir> = /Users/alexshapiro/starworld/CodeNomad/.opencode
ref   = ../../.opencode/agents/opencoder.md
=>     /Users/alexshapiro/starworld/.opencode/agents/opencoder.md   ← EXISTS (24,398 B)
```

### The symlink wrinkle

`/Users/alexshapiro/starworld/CodeNomad` is a **symlink** to the real repo
`/Users/alexshapiro/tokenizin/CodeNomad`. The *same* ref resolves **differently**
by base:

| base (config dir) | resolves to | exists? |
| --- | --- | --- |
| `starworld/CodeNomad/.opencode` (symlink location — how a user loads it) | `starworld/.opencode/agents/opencoder.md` | **YES** |
| `tokenizin/CodeNomad/.opencode` (physical realpath) | `tokenizin/.opencode/agents/opencoder.md` | **NO** |

The flag used the wrong base (realpath/repo-root). A resolution against the
symlink location — what OpenCode does — passes. This is the exact failure mode the
new guard makes deterministic and visible.

## The new guard (AC-3)

`scripts/validate-opencode-prompt-refs.mjs` — Node core only, no deps, runs under
`node` and `bun`. Companion to `validate-opencode-agent-pins.mjs` (model pins);
kept standalone so TASK-002's committed guard is untouched.

- Walks **every** `{file:...}` ref in a config (all string leaves, any field),
  not just `agent[*].prompt`.
- Resolves each against the **config file's directory** via `path.resolve`
  (lexical, no symlink-follow on the `..` climb), then `fs.existsSync` (follows
  symlinks at the final hop, so symlinked shared-config dirs resolve).
- **Base** = the config file's directory, unless: `--base DIR` overrides it; or
  **auto-detect** — if the config is the target of the `~/.config/opencode/opencode.json`
  symlink (shared config's real file at `/Users/Shared/opencode/config/opencode.json`),
  the effective base is the symlink's directory (`~/.config/opencode/`); or the
  symlink path itself is passed (its directory is already the base).
- **Exit:** `0` all resolve · `1` an unresolved ref (printed with its location,
  base, and resolved path — so a wrong-base false alarm is obvious) · `2`
  read/parse error.

**Re-run:**
```
cd /Users/alexshapiro/starworld/CodeNomad
node scripts/validate-opencode-prompt-refs.mjs \
  /Users/alexshapiro/starworld/CodeNomad/.opencode/opencode.jsonc --base /Users/alexshapiro/starworld/CodeNomad/.opencode
node scripts/validate-opencode-prompt-refs.mjs /Users/alexshapiro/.config/opencode/opencode.json
```

# Acceptance criteria

- **AC-1:** `opencoder` resolves to an existing prompt file. → **DONE.** Resolves to
  `/Users/alexshapiro/starworld/.opencode/agents/opencoder.md` (exists, 24,398 B).
  No agent created/edited/removed — the false positive meant nothing needed changing.
- **AC-2:** No agent/subagent in the repo or shared config references a
  non-existent `{file:...}` prompt (audit result recorded). → **DONE.** Repo config
  **40/40** resolve; shared config **41/41** resolve; total **81/81** (see
  discrepancy #1: the earlier "82/82" was off by one — repo is 40, not 41).
- **AC-3:** A check exists that validates all `{file:...}` prompt refs resolve. →
  **DONE.** `scripts/validate-opencode-prompt-refs.mjs` (deterministic, Node-core
  only, symlink-aware, prints the resolved path on failure). Proven PASS on both
  real configs and FAIL-as-expected on a synthetic broken ref.
- **AC-4:** Evidence in `evidences/TASK-2026-12-23-003-opencoder-prompt-ref-audit/`
  (per PMA's pre-sync correction; the AC-4 text's original
  `…-fix-opencoder-prompt-ref/` path was superseded — see discrepancy #4). Contains
  `SUMMARY.md` + `logs/` (`*.txt`, since `*.log` is git-ignored).

# Proof summary (full outputs in `evidences/.../logs/`)

| # | Case | Result | exit |
|---|------|--------|------|
| 01 | REPO via symlink path, no `--base` | **PASS 40/40** | 0 |
| 02 | REPO `--base` = `starworld/…/.opencode` (PMA base) | **PASS 40/40** | 0 |
| 03 | REPO `--base` = `tokenizin/…/.opencode` (**wrong** base) | **FAIL 38/40** | 1 |
| 04 | SHARED via symlink path | **PASS 41/41** | 0 |
| 05 | SHARED via real target **+ auto-detect** | **PASS 41/41** | 0 |
| 06 | SHARED via real target `--no-autodetect` | **PASS 41/41** | 0 |
| 07 | SYNTHETIC broken ref (`does-not-exist-zzz.md`) | **FAIL 1/2** | 1 |
| 10-11 | Nonexistent config / malformed JSONC | **ERROR** | 2 |

Case 03 is the crux: the *same* repo config PASSES from the symlink-location base
and FAILS 38/40 from the physical-realpath base — the exact wrong-base mechanism
behind the original false positive.

# Discrepancies surfaced (for PMA on closure)

1. **Ref count "82/82" → 81/81.** Authoritative walk finds **40** live refs in the
   repo config, **41** in the shared config. The "41/41 repo" figure was off by one
   (likely conflated with the shared config's 41). No ref is in a comment.
2. **`opencoder.md` size 23,846 → 24,398 B.** The existence fact (material) holds;
   the size drifted — the file was updated after PMA's snapshot (mtime 11:06).
3. **`opencoder.md` is OUT of the git repo.** Repo root is `tokenizin/CodeNomad`;
   `starworld/.opencode/agents/opencoder.md` is untracked (git: "outside
   repository") and was modified just before this session (11:06). **Open item:**
   PMA to confirm it is the intended prompt content and decide whether to track it.
   Not a blocker for the false-positive correction.
4. **Evidence dir name.** This audit uses `…-opencoder-prompt-ref-audit/` per PMA's
   pre-sync correction; AC-4's original `…-fix-opencoder-prompt-ref/` is superseded.

# Notes

- `opencoder` is primary-mode, so a *genuinely* dangling ref would surface as a hard
  failure when a session uses it. The new guard catches that deterministically,
  resolving against the correct (config-directory, symlink-aware) base.
- No config change to `opencoder` or any agent. No subagents. No commit (PMA owns it).

# Post Implementation Task Updates

## tech_lead: Post Implementation Expectations

Observable outcomes / expected changes after this task:
- **False positive resolved:** `opencoder`'s `{file:../../.opencode/agents/opencoder.md}`
  ref is confirmed RESOLVING (to `starworld/.opencode/agents/opencoder.md`, 24,398 B)
  when resolved against the config file's directory (the symlink location), as OpenCode
  does. No agent was created/edited/removed.
- **New deterministic guard:** `scripts/validate-opencode-prompt-refs.mjs` (Node core
  only, `node`/`bun`). Walks every `{file:...}` ref in a config, resolves each against
  the config file's directory (`--base` override + auto-detect of the
  `~/.config/opencode/opencode.json` symlink), exits non-zero on any unresolved ref and
  prints the resolved path. Companion to the committed `validate-opencode-agent-pins.mjs`
  (which is untouched).
- **Proven:** PASS on repo config (40/40) and shared config (41/41); FAIL-as-expected on
  a synthetic broken ref (exit 1) and on a wrong-base run (38/40, exit 1 — the false-
  positive mechanism, made visible); parse/read errors exit 2.
- **Evidence:** `evidences/TASK-2026-12-23-003-opencoder-prompt-ref-audit/` — `SUMMARY.md`
  + `logs/01…12*.txt` + `logs/synthetic-broken-config.fixture.jsonc`.
- **Change surface for PMA's commit:** add `scripts/validate-opencode-prompt-refs.mjs`;
  add `evidences/TASK-2026-12-23-003-opencoder-prompt-ref-audit/**`; commit the
  `tasks/TASK-2026-12-23-003-*.md` update (`status: done`). No tracked source/config was
  modified.
- **Open items for PMA on closure:** (1) correct the ref count "82/82" → 81/81 (repo is
  40, not 41); (2) `opencoder.md` is untracked and out of the git repo — confirm it is
  the intended prompt content and decide whether to track it; (3) update AC-4's evidence
  path to `…-opencoder-prompt-ref-audit/`; (4) run `nomadworks_validate` (a PMA-agent
  tool, not exposed to the subagent) — navigability is unaffected since the change is
  additive-only.
