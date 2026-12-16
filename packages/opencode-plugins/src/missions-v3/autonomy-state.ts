import { SessionMessage } from "@opencode/schema/session-message"
import { chargedState, matchesUsage, type UsageReceipt } from "./budget-attribution"
import { deliveryOwner, pendingText, sameDeliveryOwner, type DeliveryOwner } from "./delivery-decision"
import { hubSlot } from "./runtime-hub"
import { activeRun, type Autonomy, type MissionDocV3 } from "./schema"

export { activeRun, deliveryOwner, pendingText, sameDeliveryOwner, type DeliveryOwner }

export const STALLED_PASS_SUMMARY = "Stopped after five turns without task progress"
export const ERROR_PASS_SUMMARY = "Coordinator execution failed"
export const DELIVERY_PASS_SUMMARY = "The continuation could not be delivered to the coordinator conversation"
export const QUOTA_PASS_SUMMARY = "Provider quota retries exhausted"
export const INACTIVITY_PASS_SUMMARY = "Coordinator execution timed out for inactivity"

export type ExecutionEvent = "interrupt" | "inactivity" | "quota" | "error"

// The lifecycle lock serializes Locations, but a successful native enqueue
// can outlive both storage attempts and the Location that sent it.
export type TurnIdentity = DeliveryOwner & {
  runID?: string
  before: Pick<Autonomy, "phase" | "turns" | "since" | "retryAt" | "pendingPrompt">
}

export type DeliveryReceipt = TurnIdentity & {
  revision: number
  after: Pick<Autonomy, "turns" | "since" | "stalls" | "progress" | "sharedBusyAt">
}

export type Enqueue = (work: () => Promise<void>) => Promise<void>
export type IdleObservation = { busyAt?: number; hook?: boolean }

export type Terminal = Pick<Autonomy, "since" | "turns" | "phase" | "attempts"> & {
  event: ExecutionEvent
  message?: string
  retryAt?: number
}

export type Usage = UsageReceipt & { terminal?: Terminal }

export type PendingEvent = {
  project: string
  sessionID: string
  created: number
  done: Promise<void>
  accounts?: ReadonlyMap<string, string | undefined>
}

export const deliveries = hubSlot("autonomy.deliveries", () => new Map<string, DeliveryReceipt>())
export const pendingEvents = hubSlot("autonomy.pendingEvents", () => new Set<PendingEvent>())
export const pendingUsage = hubSlot("autonomy.pendingUsage", () => new Map<string, Usage>())

export function unconfirmedUsage(project: string, doc: MissionDocV3) {
  const usage = pendingUsage.get(`${project}:${doc.id}`)
  return usage && matchesUsage(doc, usage) ? usage : undefined
}

export function withPendingUsage(project: string, doc: MissionDocV3) {
  const usage = unconfirmedUsage(project, doc)
  return usage && doc.autonomy ? { ...doc, autonomy: chargedState(doc.autonomy, usage) } : doc
}

export function matchesTurn(doc: MissionDocV3, receipt: TurnIdentity) {
  const { before } = receipt
  const state = doc.autonomy
  return state && doc.status === "running" && sameDeliveryOwner(doc, receipt) && receipt.runID === activeRun(doc)?.id
    && before.phase === state.phase && before.retryAt === state.retryAt && before.since === state.since && before.turns === state.turns
    && before.pendingPrompt === state.pendingPrompt
}

// Use the accepted turn for ownership reads and fold it into the next
// write. Only publication of the saved document retires its receipt.
export function deliveredTurn(project: string, doc: MissionDocV3): MissionDocV3 | undefined {
  const receipt = deliveries.get(`${project}:${doc.id}`)
  if (!doc.autonomy || !receipt || doc.revision < receipt.revision || doc.pendingInstruction || !matchesTurn(doc, receipt)) return
  const { waiting, retryAt, backgroundAt, pendingPrompt, openingSince, ...working } = doc.autonomy
  return { ...doc, autonomy: { ...working, ...receipt.after, phase: "working" } }
}

export function newPass(now: number, tokenBudget?: number): Autonomy {
  return {
    phase: "working", turns: 0, stalls: 0, attempts: 0, tokens: 0, cost: 0, since: now,
    ...(tokenBudget === undefined ? {} : { tokenBudget }),
  }
}

// A finish identifies its wait by this stamp, even across Locations.
export function renewedBackgroundAt(state: Autonomy, now: number) {
  return state.backgroundAt === undefined ? now : Math.max(now, state.backgroundAt + 1)
}

// Give a text-only opening a stable native identity before resetting
// autonomy on Resume, or before a blocked admission suspends the branch.
export function openingInstruction(doc: MissionDocV3): MissionDocV3["pendingInstruction"] {
  const text = pendingText(doc)
  if (text === undefined || !doc.sessionID) return doc.pendingInstruction
  const run = activeRun(doc)
  if (!run || run.shell) return
  return { sessionID: doc.sessionID, runID: run.id, messageID: SessionMessage.ID.create(), text }
}

// A coordinator may already have requested a child wait when the native
// acknowledgement is lost. Settle that receipt without losing the wait.
export function canSettleOpening(doc: MissionDocV3): doc is MissionDocV3 & { autonomy: Autonomy } {
  return doc.autonomy?.phase === "working" || (!!doc.pendingInstruction && doc.autonomy?.phase === "children")
}

/** A running scheduled pass, by its record, even when its last schedule was disabled meanwhile. */
export function isScheduledPass(mission: MissionDocV3): boolean {
  const run = activeRun(mission)
  if (run?.shell) return false
  return mission.schedules.some(s => s.enabled) || !!run &&
    (mission.calendarPass === true || run.trigger === "schedule" || mission.launchLimit !== undefined || mission.launchEndsAt !== undefined)
}

// Neither a new timestamp nor a differently worded progress message proves progress.
export function progress(doc: MissionDocV3) {
  const resolved = doc.nodes.filter(n => n.status === "completed").length
  const started = doc.nodes.filter(n => n.status === "running" || n.status === "completed").length
  return { resolved, started }
}

export function hasTaskWork(doc: MissionDocV3) {
  return doc.nodes.some(n => n.kind === "task" && (n.status === "running" || n.status === "ready"))
}

export class MissionBudgetExhausted extends Error {}
