import type { Plugin } from "@opencode/plugin"
import { historyQuerySchema, pruneBatchSchema, pruneKindBatchSchema, type HistoryNativeResult } from "./history-contract"
import { queryHistoryPage } from "./history-store"
import { withHistoryDatabase } from "./history-database"
import { pruneBoundBatchMessages } from "./service"
import type { PruneResult } from "./contract"

export async function queryBoundHistory(ctx: Plugin.Context, value: unknown, signal: AbortSignal): Promise<HistoryNativeResult> {
  const input = historyQuerySchema.parse(value)
  return withHistoryDatabase(ctx, input.sessionID, signal, (db, scope) => queryHistoryPage(db, scope, input, signal), { reuseBinding: true })
}

export async function pruneBoundBatch(ctx: Plugin.Context, value: unknown, signal: AbortSignal,
  notify: (sessionID: string, result: Extract<PruneResult, { status: "pruned" }>) => Promise<void>,
  budget?: { maxBytes?: number; maxMs?: number }, selective = false) {
  const input = selective ? pruneKindBatchSchema.parse(value) : pruneBatchSchema.parse(value)
  const candidates = "only" in input
    ? input.candidates.map(candidate => ({ ...candidate, only: input.only }))
    : input.candidates
  signal.throwIfAborted()
  let lastPruned: Extract<PruneResult, { status: "pruned" }> | undefined
  try {
    const results = await pruneBoundBatchMessages(ctx, input.sessionID, candidates, signal, budget, (entry) => {
      if (entry.result.status === "pruned") lastPruned = entry.result
    })
    return { results }
  } finally {
    if (lastPruned) await notify(input.sessionID, lastPruned).catch(() => {})
  }
}
