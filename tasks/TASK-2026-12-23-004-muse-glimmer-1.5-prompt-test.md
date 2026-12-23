---
id: TASK-2026-12-23-004
title: Prompt-test muse-glimmer-1.5:30b-mlx-bf16 so it appears in model-sync-available.json
complexity: tiny
track: implementation
slice: qa
status: done
assignee: dev_ops
origin: flagged by TASK-2026-12-23-001 closure
depends_on: TASK-2026-12-23-001
created: 2026-12-23
---

# Source of truth

- `/Users/alexshapiro/.config/codenomad/model-sync-available.json` — a model appears here only after a **passed prompt test** (`available` = tested-and-verified). `muse-glimmer-1.5:30b-mlx-bf16` is deliberately absent; the 6 `muse-glimmer` refs present are the *other* (already-tested) entries (`muse-glimmer:latest`, `muse-glimmer:30b-q4_K_M-pinned`, the `meta/muse-glimmer-30b` cloud entries).
- TASK-2026-12-23-001 evidence: the model is pulled, registered, and in `model-sync-cache.json` + `model-availability.json`, but not yet prompt-tested.

# Scope

Run a prompt test for `muse-glimmer-1.5:30b-mlx-bf16` so it is promoted into `model-sync-available.json`.

- **Timing:** the test loads the 65 GB MLX model, which **evicts the resident large model** (e.g. the `qwen3.8:27b` runtime). Run it **off-peak** and coordinate so the eviction doesn't disrupt active agent work (check `/api/ps` + active sessions first).
- Keep the test bounded (small `num_ctx`/`num_predict`) to avoid a long full-1M load; a passing prompt test is the gate, not a full-context stress run.
- If the user wants a one-off full-1M-context stress run, do it separately under memory watch.

# Acceptance criteria

- **AC-1:** A prompt test for `muse-glimmer-1.5:30b-mlx-bf16` runs and passes; the model is promoted into `model-sync-available.json`.
- **AC-2:** The run is timed off-peak / coordinated with the eviction; no active session is disrupted (evidence of the check).
- **AC-3:** Evidence in `evidences/TASK-2026-12-23-004-muse-glimmer-1.5-prompt-test/` (test log + the `available` file diff).

# Notes

- This is the only remaining step for the model to be treated as "available" (tested) rather than just "present" in the UI.

# Closure — 2026-12-23

Official `POST /api/model-sync/test` passed (`status: available`, `acknowledged: true`, 49.2 s). `muse-glimmer-1.5:30b-mlx-bf16` is now in `~/.config/codenomad/model-sync-available.json`. Precheck showed the 65 GB weight already co-resident with `qwen3.8:27b`; after the bounded test both models were still loaded. Evidence: `evidences/TASK-2026-12-23-004-muse-glimmer-1.5-prompt-test/`. No commit.
