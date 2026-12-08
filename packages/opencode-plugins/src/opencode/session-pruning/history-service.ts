import type { Plugin } from "@opencode/plugin"
import { historyQuerySchema, pruneBatchSchema, type HistoryNativeResult } from "./history-contract"
import { queryHistoryPage } from "./history-store"
import { withHistoryDatabase } from "./history-database"
import { pruneBoundBatchMessages } from "./service"
import type { PruneResult } from "./contract"

export async function queryBoundHistory(ctx: Plugin.Context, value: unknown, signal: AbortSignal): Promise<HistoryNativeResult> {
  const input = historyQuerySchema.parse(value)
  return withHistoryDatabase(ctx, input.sessionID, signal, (db, scope) => queryHistoryPage(db, scope, input, signal), { reuseBinding: true })
}

export async function pruneBoundBatch(ctx: Plugin.Context, value: unknown, signal: AbortSignal,
  notify: (sessionID: string, result: Extract<PruneResult, { status: "pruned" }>) => Promise<void>) {
  const input = pruneBatchSchema.parse(value)
  signal.throwIfAborted()
  const results = await pruneBoundBatchMessages(ctx, input.sessionID, input.candidates, signal)
  let lastPruned: Extract<PruneResult, { status: "pruned" }> | undefined
  for (const entry of results) {
    if (entry.result.status === "pruned") lastPruned = entry.result
  }
  if (lastPruned) await notify(input.sessionID, lastPruned).catch(() => {})
  return { results }
}
