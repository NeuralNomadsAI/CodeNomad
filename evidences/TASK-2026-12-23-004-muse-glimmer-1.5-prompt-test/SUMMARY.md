# TASK-2026-12-23-004 — Prompt-test `muse-glimmer-1.5:30b-mlx-bf16`

## 0. TL;DR

The official CodeNomad model-sync prompt test passed. The model acknowledged
`Say 'OK' if you can receive this message.` and is now listed in
`~/.config/codenomad/model-sync-available.json`.

The 65 GB weight was already resident beside `qwen3.8:27b`, so the bounded
test did not load-from-disk and did not evict the qwen runtime. After the
test both models were still in `/api/ps`.

## 1. Precheck (AC-2)

Captured 2026-12-23 13:21:48 WITA, weekday afternoon, with live CodeNomad
and OpenCode processes on the Mac Studio.

| Check | Result |
|---|---|
| `/api/ps` before | `muse-glimmer-1.5:30b-mlx-bf16` ~71 GB, ctx 262144; `qwen3.8:27b` ~46 GB, ctx 262144 |
| RAM | 256 GB unified; both large models already co-resident |
| Active sessions | CodeNomad `:9940` plus multiple `opencode serve` processes; qwen keep-alive kept refreshing |
| Available file before | ollama count 27; target absent |
| Cache before | target present, `status: unknown`, `lastTested: 0` |

Decision: run the test **because the weight was already loaded**. A cold
65 GB load at this hour would have been the eviction risk the task warned
about; that load was not required.

Logs: `logs/00-precheck-time.txt`, `logs/01-ollama-ps-before.json`,
`logs/05-active-sessions.txt`, `logs/model-sync-available.before.json`.

## 2. Prompt test (AC-1)

Path: authenticated `POST http://127.0.0.1:9940/api/model-sync/test`

```json
{"providerId":"ollama","modelId":"muse-glimmer-1.5:30b-mlx-bf16","baseUrl":"http://127.0.0.1:11434","timeoutMs":180000}
```

The server tester (`packages/server/src/model-sync/tester-ollama.ts`) sends
Ollama `/api/generate` with `think: false`, `num_predict: 64`,
`temperature: 0`. It does not override `num_ctx`; the already-loaded 262144
context was reused. This was a prompt-ack gate, not a 1M-context stress run.

Result (`logs/02-model-sync-test-result.json`):

```json
{"providerId":"ollama","modelId":"muse-glimmer-1.5:30b-mlx-bf16","status":"available","latencyMs":49216,"testedAt":1798003399167,"acknowledged":true}
```

Then `GET /api/model-sync/available` wrote the mapping.

## 3. Promotion and non-disruption (AC-1, AC-2, AC-3)

| After | Result |
|---|---|
| Cache row | `status: available`, `verifiedAt` set (`logs/07-cache-row-after.json`) |
| Available file | ollama 27 → 28; only added id is `muse-glimmer-1.5:30b-mlx-bf16` (`logs/06-available-diff.txt`) |
| Other muse-glimmer entries | `muse-glimmer:latest` and `muse-glimmer:30b-q4_K_M-pinned` still present |
| `/api/ps` after | both `qwen3.8:27b` and glimmer still resident; qwen keep-alive extended to 13:28 |

No other available-model ids were removed.

## 4. Acceptance

| AC | Status | Evidence |
|---|---|---|
| AC-1 prompt test passes and model is promoted | PASS | test result + available diff |
| AC-2 coordinated with eviction; no active session disrupted | PASS | precheck showed both models already resident; after-ps still shows qwen + glimmer |
| AC-3 evidence packet | PASS | this folder |

## 5. Notes

- TASK-2026-12-23-001 smoke used `num_predict: 16` and got an empty thinking
  reply. The official tester disables thinking and allows 64 tokens, which
  is why this run acknowledged.
- A separate full-1M-context stress run was not requested and was not done.
