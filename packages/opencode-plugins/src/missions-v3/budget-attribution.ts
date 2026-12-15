import { activeRun, type Autonomy, type MissionDocV3 } from "./schema"

export const USAGE_KEY_LIMIT = 64

export type UsageReceipt = Pick<Autonomy, "tokens" | "cost"> & Pick<MissionDocV3, "sessionID" | "revision"> & {
  runID?: string
  eventKeys?: readonly string[]
}

export type UsageAttributionDecision =
  | { readonly action: "reject"; readonly stopAncestors?: boolean; readonly reason: string }
  | { readonly action: "dedup"; readonly doc: MissionDocV3 }
  | { readonly action: "charge"; readonly runID: string; readonly usage: UsageReceipt }

/** Stable idempotence key for a durable `session.step.ended` event when present. */
export function usageEventKey(event: {
  readonly id?: unknown
  readonly durable?: { readonly aggregateID?: unknown; readonly seq?: unknown }
}): string | undefined {
  if (typeof event.id === "string" && event.id.trim()) return `evt:${event.id}`
  const agg = event.durable?.aggregateID
  const seq = event.durable?.seq
  if (typeof agg === "string" && agg.trim() && typeof seq === "number" && Number.isSafeInteger(seq)) {
    return `dur:${agg}:${seq}`
  }
  return undefined
}

/** Reject negative, non-finite, or zero-delta usage telemetry before touching storage. */
export function isValidUsageDelta(tokens: number, cost: number): boolean {
  return Number.isFinite(tokens) && Number.isFinite(cost) && tokens >= 0 && cost >= 0 && (tokens > 0 || cost > 0)
}

export function mergeUsageKeys(
  existing?: readonly string[],
  incoming?: readonly string[],
): readonly string[] | undefined {
  if (!existing?.length && !incoming?.length) return undefined
  const seen = new Set<string>()
  const merged: string[] = []
  for (const list of [existing, incoming]) {
    if (!list) continue
    for (const key of list) {
      if (!key || seen.has(key)) continue
      seen.add(key)
      merged.push(key)
    }
  }
  return merged.length > USAGE_KEY_LIMIT ? merged.slice(-USAGE_KEY_LIMIT) : merged
}

export function hasUsageKey(state: Pick<Autonomy, "usageKeys"> | undefined, key: string | undefined): boolean {
  return Boolean(key && state?.usageKeys?.includes(key))
}

export function usageSettled(state: Autonomy, usage: UsageReceipt): boolean {
  if (state.tokens < usage.tokens || state.cost < usage.cost) return false
  if (!usage.eventKeys?.length || usage.eventKeys.every(key => hasUsageKey(state, key))) return true
  return (state.usageKeys?.length ?? 0) >= USAGE_KEY_LIMIT
    && (state.tokens > usage.tokens || state.cost > usage.cost)
}

/** Absolute totals make a lost write acknowledgement safe to confirm.
 * A reporting step can arrive after its coordinator has closed the pass. */
export function matchesUsage(doc: MissionDocV3, usage: UsageReceipt): boolean {
  const run = doc.autonomy?.phase === "finished" ? doc.runs.find(r => r.id === doc.reportedRunID) : activeRun(doc)
  return Boolean(
    doc.autonomy && doc.status !== "stopped" && doc.sessionID === usage.sessionID
    && doc.revision >= usage.revision && !run?.shell && run?.status !== "stopped" && run?.id === usage.runID,
  )
}

/** Pure monotonic application of a cumulative usage receipt onto an Autonomy record. */
export function chargedState(state: Autonomy, usage: UsageReceipt): Autonomy {
  const tokens = Math.max(state.tokens, usage.tokens)
  const cost = Math.max(state.cost, usage.cost)
  const usageKeys = mergeUsageKeys(state.usageKeys, usage.eventKeys)
  const exhausted = state.phase !== "finished" && state.tokenBudget !== undefined
    && tokens - (state.budgetBase ?? 0) >= state.tokenBudget
  return {
    ...state,
    tokens: tokens === 0 ? 0 : tokens,
    cost: cost === 0 ? 0 : cost,
    ...(usageKeys ? { usageKeys } : {}),
    phase: exhausted ? "budget" : state.phase,
  }
}

/** Preserve monotonic accounting and budget exhaustion when an async state transition
 * writes a proposed Autonomy snapshot computed from an earlier read of the same pass. */
export function preserveAccounting(current: Autonomy, proposed: Autonomy): Autonomy {
  const tokens = Math.max(current.tokens, proposed.tokens)
  const cost = Math.max(current.cost, proposed.cost)
  const budgetBase = current.budgetBase === undefined && proposed.budgetBase === undefined
    ? undefined
    : Math.max(current.budgetBase ?? 0, proposed.budgetBase ?? 0)
  const usageKeys = mergeUsageKeys(current.usageKeys, proposed.usageKeys)
  const tokenBudget = proposed.tokenBudget ?? current.tokenBudget
  const exhausted = proposed.phase !== "finished" && tokenBudget !== undefined
    && tokens - (budgetBase ?? 0) >= tokenBudget
  const phase = proposed.phase !== "finished" && (current.phase === "budget" || exhausted)
    ? "budget" : proposed.phase
  return {
    ...proposed,
    tokens: tokens === 0 ? 0 : tokens,
    cost: cost === 0 ? 0 : cost,
    ...(tokenBudget !== undefined ? { tokenBudget } : {}),
    ...(budgetBase !== undefined ? { budgetBase } : {}),
    ...(usageKeys ? { usageKeys } : {}),
    phase,
  }
}

/** Pure decision: read state + step usage fact -> reject | dedup | authorized cumulative receipt. */
export function decideUsageAttribution(input: {
  readonly doc: MissionDocV3 | undefined
  readonly sid: string
  readonly runID: string | undefined
  readonly bound: boolean
  readonly created: number
  readonly tokens: number
  readonly cost: number
  readonly eventKey?: string
  readonly openingRejected?: boolean
  readonly pendingKeys?: readonly string[]
}): UsageAttributionDecision {
  const { doc, sid, runID, bound, created, tokens, cost, eventKey, openingRejected, pendingKeys } = input
  if (!isValidUsageDelta(tokens, cost)) return { action: "reject", reason: "invalid-usage" }
  if (openingRejected) return { action: "reject", stopAncestors: true, reason: "before-opening" }
  const state = doc?.autonomy
  if (!doc || !state) return { action: "reject", reason: "no-autonomy" }
  // Shell passes keep the previous coordinator's accounting. Only its
  // bound final step can charge it, never a later coordinator pass.
  const finalStep = bound && state.phase === "finished"
  // The report names the coordinator even when a command was appended
  // later without a shell marker. A subsequent report replaces that ID.
  const run = finalStep ? doc.runs.find(r => r.id === doc.reportedRunID) : (activeRun(doc) ?? doc.runs.at(-1))
  if (run?.shell || created < (run?.startedAt ?? state.since)) return { action: "reject", reason: "before-pass" }
  // Without a context-hook binding, never charge a coordinator step predating the current turn/resume boundary.
  if (!bound && created < state.since) return { action: "reject", reason: "before-turn" }
  if (!run || runID !== run.id || (!bound && doc.sessionID !== sid)) return { action: "reject", reason: "pass-mismatch" }
  // The reporting tool can finish the pass before its step usage arrives.
  if (finalStep ? run.status === "stopped" || doc.status === "stopped" : doc.status !== "running") {
    return { action: "reject", reason: "inactive-pass" }
  }
  if (eventKey && (hasUsageKey(state, eventKey) || pendingKeys?.includes(eventKey))) {
    return { action: "dedup", doc }
  }
  const eventKeys = eventKey ? mergeUsageKeys(pendingKeys, [eventKey]) : pendingKeys
  return {
    action: "charge",
    runID: run.id,
    usage: {
      runID: run.id,
      sessionID: doc.sessionID,
      revision: doc.revision,
      tokens: state.tokens + tokens,
      cost: state.cost + cost,
      ...(eventKeys?.length ? { eventKeys } : {}),
    },
  }
}
