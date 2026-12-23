# TASK-2026-12-23-003 — opencoder prompt-ref audit — EVIDENCE

## 0. TL;DR

The original premise of TASK-003 — that the `opencoder` agent has a **broken**
`prompt` file reference — was a **FALSE POSITIVE**. The ref
`{file:../../.opencode/agents/opencoder.md}` resolves correctly when resolved
relative to the **config file's own directory** (as OpenCode does), landing on a
file that **exists**. No `opencoder.md` was created and **no config was edited**.

The useful residual (AC-3) is a deterministic guard:
`scripts/validate-opencode-prompt-refs.mjs` — it walks every `{file:...}` ref in
a config, resolves each against the config file's directory (with a `--base`
override and auto-detection of the `~/.config/opencode/opencode.json` symlink),
and fails loudly — printing the resolved path — when a ref is genuinely
unresolved, so a wrong-base false alarm is impossible to miss.

## 1. The false-positive correction

**What the flag claimed:** `opencoder` (a `mode: "primary"` agent in
`.opencode/opencode.jsonc`, L291-295) points its `prompt` at
`{file:../../.opencode/agents/opencoder.md}` and that target "does not exist", so
the agent would fail to load.

**Why it was wrong:** the ref resolves relative to the **config file's directory**,
not the repo root or cwd. The repo config is
`…/CodeNomad/.opencode/opencode.jsonc`, so `../../` climbs out of the repo to the
parent's `.opencode/agents/`:

```
base  = <config dir> = /Users/alexshapiro/starworld/CodeNomad/.opencode
ref   = ../../.opencode/agents/opencoder.md
=>     /Users/alexshapiro/starworld/.opencode/agents/opencoder.md   ← EXISTS
```

Verified target: `/Users/alexshapiro/starworld/.opencode/agents/opencoder.md`
(24,398 bytes, mtime 2026-12-23 11:06). The ref **resolves**; the flag was a
wrong-base resolution.

### The symlink wrinkle (why this is subtle)

`/Users/alexshapiro/starworld/CodeNomad` is a **symlink** to the real repo at
`/Users/alexshapiro/tokenizin/CodeNomad`. The same ref resolves **differently**
depending on the base:

| base (config dir) | `../../.opencode/agents/opencoder.md` resolves to | exists? |
| --- | --- | --- |
| `starworld/CodeNomad/.opencode` (symlink location, how a user loads it) | `starworld/.opencode/agents/opencoder.md` | **YES (24,398 B)** |
| `tokenizin/CodeNomad/.opencode` (physical realpath) | `tokenizin/.opencode/agents/opencoder.md` | **NO** |

A check that resolves against the physical realpath (or repo root) reports a
broken ref; a check that resolves against the symlink location (what OpenCode does)
reports it fine. The earlier flag used the wrong base. This is the exact failure
mode the new guard makes deterministic and visible.

## 2. The new guard

`scripts/validate-opencode-prompt-refs.mjs` — Node core only, no deps, runs under
`node` and `bun` (verified). Companion to the committed `validate-opencode-agent-pins.mjs`
(model pins); kept standalone (own copy of `stripJsonc`) so TASK-002's guard is
untouched.

**What it does**
- Parses each config (strips JSONC comments; tolerates trailing commas/`.json`),
  then recursively walks **every** string leaf and extracts every `{file:PATH}`
  ref — any field (`prompt`, `command`, …), not just `agent[*].prompt`.
- Resolves each `PATH` with `path.resolve(base, PATH)` (lexical — does **not**
  follow the symlink for the `..` climb), then `fs.existsSync` (which **does**
  follow symlinks at the final hop, so symlinked shared-config dirs resolve).
- **Base** = the config file's own directory, unless:
  - `--base DIR` overrides it (for a symlinked shared config, pass the symlink's
    directory, e.g. `~/.config/opencode`);
  - **auto-detect**: if the config is the target of the `~/.config/opencode/opencode.json`
    symlink (the shared config's real file at `/Users/Shared/opencode/config/opencode.json`),
    the effective base is the symlink's directory (`~/.config/opencode/`);
  - passing the symlink path itself (`~/.config/opencode/opencode.json`) already
    yields that directory as base.
- **Exit codes:** `0` all resolve · `1` at least one unresolved ref · `2`
  read/parse error. On failure it prints, for each bad ref, its location, the
  base used, and the **resolved path** it looked for — so a wrong-base false
  alarm is obvious.

**Usage**
```
node scripts/validate-opencode-prompt-refs.mjs                          # default = CWD/.opencode/opencode.jsonc
node scripts/validate-opencode-prompt-refs.mjs <cfg> --base DIR         # explicit base
node scripts/validate-opencode-prompt-refs.mjs <cfg> --no-autodetect    # force literal dirname
node scripts/validate-opencode-prompt-refs.mjs <cfg> --list             # show every ref + resolved path
node scripts/validate-opencode-prompt-refs.mjs --help
```
> NB: the **default** base is CWD-relative and cannot auto-derive the *symlink
> location* for a symlinked checkout (neither `process.cwd()` nor the script's
> realpath does — both resolve to the physical path). For the symlinked repo
> checkout, pass the config path as you load it, or `--base
> /Users/alexshapiro/starworld/CodeNomad/.opencode`.

## 3. Proof results (all in `logs/`, `.txt` because `*.log` is git-ignored)

| # | Case | Command (short) | Result | exit |
|---|------|-----------------|--------|------|
| 01 | REPO via symlink path, no `--base` (natural load) | `… .opencode/opencode.jsonc` | **PASS 40/40** | 0 |
| 02 | REPO `--base` = `starworld/CodeNomad/.opencode` (PMA base) | `… --base …/starworld/…/.opencode` | **PASS 40/40** | 0 |
| 03 | REPO `--base` = `tokenizin/…/.opencode` (**wrong** base) | `… --base …/tokenizin/…/.opencode` | **FAIL 38/40** | 1 |
| 04 | SHARED via symlink path `~/.config/opencode/opencode.json` | `… ~/.config/opencode/opencode.json` | **PASS 41/41** | 0 |
| 05 | SHARED via real target **+ auto-detect** | `… /Users/Shared/opencode/config/opencode.json` | **PASS 41/41** | 0 |
| 06 | SHARED via real target `--no-autodetect` | `… --no-autodetect` | **PASS 41/41** | 0 |
| 07 | SYNTHETIC config w/ 1 broken ref (`does-not-exist-zzz.md`) | `… --base …/starworld/…/.opencode` | **FAIL 1/2** | 1 |
| 08 | REPO `--list` (all 40 refs + resolved paths) | `… --list` | all **OK** | 0 |
| 09 | SHARED `--list` (all 41 refs + resolved paths) | `… --list` | all **OK** | 0 |
| 10 | Nonexistent config (read error) | `… <missing>` | **ERROR** | 2 |
| 11 | Malformed JSONC (parse error) | `… <malformed>` | **ERROR** | 2 |
| 12 | `--help` | `… --help` | usage | 0 |

- **AC coverage:** PASS on repo config (40/40) and shared config (41/41);
  **FAIL-as-expected** on the synthetic broken ref (case 07, exit 1, broken ref's
  resolved path printed); parse/read error path (cases 10-11, exit 2) confirmed.
- **Base sensitivity (the crux, case 03):** the *same* repo config PASSES from the
  symlink-location base and FAILS 38/40 from the physical realpath base — exactly
  the wrong-base mechanism that produced the original false positive.
- **Robustness (case 06):** the shared config resolves 41/41 from *both* its
  symlink location and its real-target dir, because
  `/Users/Shared/opencode/config/.nomadworks` and `.opencode/agents` are
  themselves symlinks into `starworld`. Auto-detect is thus a correctness
  guarantee, not a hard requirement for this config.
- The synthetic fixture was written to the approved temp dir, run, then deleted;
  a reproducible copy is saved at `logs/synthetic-broken-config.fixture.jsonc`.

## 4. Discrepancies found (per Discrepancy Resolution Policy)

1. **Ref count "41/41" vs actual 40.** PMA's handoff said "41/41 `{file:...}`
   refs in repo config". The authoritative walk (and a raw `grep -o` cross-check)
   find **40** live `{file:...}` refs in the repo config; **41** in the shared
   config; **81** total (not 82). Likely the repo count was conflated with the
   shared config's 41. No ref is in a comment (all are live string values).
   **Action for PMA:** correct the "82/82" figure to 81/81 (40 + 41).
2. **`opencoder.md` size 23,846 vs 24,398.** PMA quoted 23,846 bytes; the file is
   now 24,398 bytes (mtime 2026-12-23 11:06). The existence fact (the material
   one) holds; the size drifted, consistent with the file having been updated
   after PMA's snapshot.
3. **`opencoder.md` is OUT OF the git repo.** The git repo root is
   `tokenizin/CodeNomad`; `starworld/.opencode/agents/opencoder.md` lives in the
   parent tree and is **not tracked** (confirmed `git ls-files --error-unmatch` →
   "outside repository"). The ref resolves because the file exists there, but it
   is not under version control and was modified recently (11:06, just before this
   session). **Action for PMA:** confirm the file is the intended `opencoder`
   prompt content and decide whether it should be tracked (it is reachable only
   via the out-of-repo symlink location). This is an open item, **not** a blocker
   for the false-positive correction.
4. **Evidence dir name.** AC-4 names
   `evidences/TASK-2026-12-23-003-fix-opencoder-prompt-ref/`; PMA's pre-sync
   correction names `…-opencoder-prompt-ref-audit/`. This audit uses the
   PMA-corrected name. **Action for PMA:** update AC-4's path when closing.

## 5. What was NOT done (per PMA's DO-NOT list)

- ❌ No `opencoder.md` created (the pre-existing out-of-repo file stands as-is).
- ❌ No edit to `.opencode/opencode.jsonc` or the shared
  `/Users/Shared/opencode/config/opencode.json` (git status clean for both).
- ❌ TASK-002's committed guard `scripts/validate-opencode-agent-pins.mjs` left
  untouched (companion script added instead; git status clean for it).
- ❌ No subagents spawned. ❌ No commit (PMA owns the commit).

## 6. Files

- `scripts/validate-opencode-prompt-refs.mjs` — the new guard (Node core only).
- `logs/01…12*.txt` — captured command output for each proof/robustness case.
- `logs/synthetic-broken-config.fixture.jsonc` — reproducible copy of the FAIL fixture.

## 7. How to re-run

```
cd /Users/alexshapiro/starworld/CodeNomad
node scripts/validate-opencode-prompt-refs.mjs \
  /Users/alexshapiro/starworld/CodeNomad/.opencode/opencode.jsonc --base /Users/alexshapiro/starworld/CodeNomad/.opencode
node scripts/validate-opencode-prompt-refs.mjs \
  /Users/alexshapiro/.config/opencode/opencode.json
```
