import { isDeepStrictEqual } from "node:util"
import type { Goal } from "@opencode/schema/goal"
import type { Session } from "@opencode/schema/session"
import {
  activeRun, isTerminalMissionStatus,
  type Autonomy, type MissionDocV3, type MissionStatus,
} from "./schema"

/** Continuation driver presence across the document and live native Goal. */
export type ContinuationMode = "goal" | "autonomy" | "coexistence" | "none"

export type DeliveryOwner = Pick<MissionDocV3, "sessionID" | "adoptedMarkerID" | "nativeParentSessionID" | "parentID"> & {
  inherited?: string | null
}

export function deliveryOwner(doc: MissionDocV3): DeliveryOwner {
  const { sessionID, adoptedMarkerID, nativeParentSessionID, parentID } = doc
  return { sessionID, adoptedMarkerID, nativeParentSessionID, parentID }
}

/** First move pins the old parent's session, or null for a root. Only accept the witnessed pin. */
export function sameDeliveryOwner(doc: MissionDocV3, owner: DeliveryOwner): boolean {
  if (doc.sessionID !== owner.sessionID || doc.adoptedMarkerID !== owner.adoptedMarkerID) return false
  if (owner.nativeParentSessionID !== undefined) return doc.nativeParentSessionID === owner.nativeParentSessionID
  if (doc.nativeParentSessionID === undefined) return doc.parentID === owner.parentID
  return doc.nativeParentSessionID === (owner.parentID === null ? null : owner.inherited)
}

export function pendingText(doc: MissionDocV3): string | undefined {
  const state = doc.autonomy
  if (!doc.pendingInstruction && state?.since === 0 && state.turns === 0) return state.pendingPrompt
}

export function continuationMode(doc: MissionDocV3, liveGoal?: Goal.State | null): ContinuationMode {
  const hasAutonomy = Boolean(doc.autonomy)
  const hasGoal = Boolean(doc.goal) || liveGoal?.status === "active" || liveGoal?.status === "paused"
  if (hasAutonomy && hasGoal) return "coexistence"
  if (hasAutonomy) return "autonomy"
  if (hasGoal) return "goal"
  return "none"
}

/** True when the Mission is terminal, stopping, running a shell command, or all recorded runs have settled. */
export function hasSettledWork(doc: MissionDocV3): boolean {
  if (isTerminalMissionStatus(doc.status) || Boolean(doc.pendingStopSessionIDs)) return true
  const run = activeRun(doc)
  if (run?.shell) return true
  // Migrated V2 Goal-native running docs can have `runs: []`; once runs exist, no active run means settled.
  if (doc.runs.length > 0 && !run) return true
  return false
}

/** True when the Mission owns a live, non-terminal, non-shell autonomous pass. */
export function hasActiveAutonomyPass(doc: MissionDocV3): doc is MissionDocV3 & { autonomy: Autonomy; sessionID: string } {
  return Boolean(doc.autonomy && doc.sessionID && doc.status === "running" && !hasSettledWork(doc))
}

/** True when a Goal-native Mission may arm or resume a Goal on its active coordinator pass. */
export function canArmMissionGoal(doc: MissionDocV3): boolean {
  if (doc.autonomy || !doc.sessionID || hasSettledWork(doc)) return false
  if (doc.status === "running") return true
  return doc.status === "paused" && Boolean(activeRun(doc))
}

export type InstructionPassState = "missing" | "already-confirmed" | "active" | "invalid"

/** State read -> pass identity check before any opening delivery or confirmation. */
export function classifyInstructionPass(
  cur: MissionDocV3 | undefined,
  saved: NonNullable<MissionDocV3["pendingInstruction"]>,
  owner: DeliveryOwner,
): InstructionPassState {
  if (!cur) return "missing"
  const run = activeRun(cur)
  const samePass = cur.status === "running"
    && !cur.pendingStopSessionIDs
    && cur.sessionID === saved.sessionID
    && Boolean(run && !run.shell && run.id === saved.runID)
    && sameDeliveryOwner(cur, owner)
  if (!samePass) return "invalid"
  if (!cur.pendingInstruction) return "already-confirmed"
  return isDeepStrictEqual(cur.pendingInstruction, saved) ? "active" : "invalid"
}

export type OpeningDispatchState = {
  readonly at?: number
  readonly monotonicAt?: number
  readonly confirmed?: boolean
  readonly refused?: boolean
  readonly idle?: boolean
  readonly created?: number
}

export type InstructionDeliveryDecision =
  | { readonly action: "unavailable" }
  | { readonly action: "confirm"; readonly message: { readonly created?: number }; readonly checkAdmission: boolean }
  | { readonly action: "block" }
  | { readonly action: "refused" }
  | { readonly action: "invalidate" }
  | { readonly action: "dispatch"; readonly driver: "autonomy" | "goal" }

/**
 * Pure opening redelivery decision: state read + observed facts -> authorized effect.
 * Never reads absent `doc.autonomy`; never authorizes redelivery after proof, dispatch, or pass end.
 */
export function decideInstructionDelivery(input: {
  readonly doc: MissionDocV3
  readonly mode: "recover" | "release" | "confirm"
  readonly message: "unavailable" | { readonly created?: number } | undefined
  readonly pending?: OpeningDispatchState
  readonly readIdleObserved?: number
  readonly aborted?: boolean
}): InstructionDeliveryDecision {
  const { doc, mode, message, pending, readIdleObserved, aborted } = input
  if (aborted || message === "unavailable") return { action: "unavailable" }
  if (!doc.pendingInstruction || doc.status !== "running" || hasSettledWork(doc)) return { action: "invalidate" }
  if (message) return { action: "confirm", message, checkAdmission: Boolean(doc.autonomy) }
  if (doc.autonomy) {
    if (doc.autonomy.phase === "children") return { action: "block" }
    if (doc.autonomy.phase !== "working") return { action: "invalidate" }
  }
  if (mode === "confirm" || pending) {
    const uncertain = readIdleObserved !== undefined
      && pending?.monotonicAt !== undefined
      && readIdleObserved >= pending.monotonicAt
    return pending?.refused && !pending.idle && !uncertain ? { action: "refused" } : { action: "block" }
  }
  return { action: "dispatch", driver: doc.autonomy ? "autonomy" : "goal" }
}

export function hasResumableAutonomousOpening(doc: MissionDocV3): boolean {
  if (!doc.autonomy || isTerminalMissionStatus(doc.status) || doc.pendingStopSessionIDs) return false
  const run = activeRun(doc)
  if (!run || run.shell) return false
  if (doc.status === "running") {
    return Boolean(doc.pendingInstruction) && (doc.autonomy.phase === "working" || doc.autonomy.phase === "children")
  }
  if (doc.status === "paused") return Boolean(doc.pendingInstruction) || pendingText(doc) !== undefined
  return false
}

/** Identifies ancestors/nodes whose autonomous opening must be confirmed before releasing descendants. */
export function collectResumeOpenings(tree: readonly MissionDocV3[]): Set<string> {
  const branch = new Set<string>()
  const openings = new Set<string>()
  for (let i = tree.length - 1; i >= 0; i--) {
    const doc = tree[i]!
    if (doc.status === "stopped" || doc.pendingStopSessionIDs) continue
    const terminal = isTerminalMissionStatus(doc.status)
    const waking = (!terminal && doc.status === "paused") || branch.has(doc.id)
    const hasOpening = hasResumableAutonomousOpening(doc)
    if (doc.parentID && (waking || hasOpening)) branch.add(doc.parentID)
    if (waking && hasOpening) openings.add(doc.id)
  }
  return openings
}

/** Pre-populates stopped and blocked guards so an early sibling failure still holds stopped branches. */
export function initResumeGuards(tree: readonly MissionDocV3[], openings: ReadonlySet<string>): {
  readonly stopped: Set<string>
  readonly blocked: Set<string>
} {
  const stopped = new Set(tree.filter(doc => doc.status === "stopped" || Boolean(doc.pendingStopSessionIDs)).map(doc => doc.id))
  const blocked = new Set(tree.filter(doc => doc.status === "paused" || openings.has(doc.id)).map(doc => doc.id))
  return { stopped, blocked }
}

/** Propagates stopped/blocked ancestors across a top-down tree snapshot. */
export function heldResumeNodes(
  tree: readonly MissionDocV3[],
  stopped: ReadonlySet<string>,
  blocked: ReadonlySet<string>,
): Set<string> {
  const held = new Set<string>([...stopped, ...blocked])
  for (const doc of tree) {
    if (doc.parentID && held.has(doc.parentID)) held.add(doc.id)
  }
  return held
}

export type ResumeNodeDecision =
  | { readonly action: "skip-stopped" }
  | { readonly action: "skip" }
  | { readonly action: "confirm-running-opening" }
  | { readonly action: "fail-orphaned-shell" }
  | {
      readonly action: "resume"
      readonly nextStatus: MissionStatus
      readonly waking: boolean
      readonly driver: "autonomy" | "goal" | "none"
    }

export function decideResumeNode(
  doc: MissionDocV3,
  options: {
    readonly ancestorStopped: boolean
    readonly inOpenings: boolean
    readonly hasReplay: boolean
    readonly isRunningShell: boolean
    readonly lastOutcome?: "completed" | "failed"
  },
): ResumeNodeDecision {
  if (doc.status === "stopped" || doc.pendingStopSessionIDs || options.ancestorStopped) return { action: "skip-stopped" }
  if (isTerminalMissionStatus(doc.status)) return { action: "skip" }
  if (doc.status !== "paused") {
    return options.hasReplay && options.inOpenings && hasResumableAutonomousOpening(doc)
      ? { action: "confirm-running-opening" }
      : { action: "skip" }
  }
  const tail = doc.runs.at(-1)
  const shellPass = tail?.status === "running" && tail.shell === true
  if (shellPass && !options.isRunningShell) return { action: "fail-orphaned-shell" }
  const runningPass = activeRun(doc)
  const nextStatus: MissionStatus = runningPass
    ? "running"
    : doc.schedules.some(s => s.enabled) ? "idle" : options.lastOutcome ?? "draft"
  const waking = nextStatus === "running" && !shellPass && !runningPass?.shell
  const driver = !waking ? "none" : doc.autonomy ? "autonomy" : "goal"
  return { action: "resume", nextStatus, waking, driver }
}

export type AutonomyIdleDecision =
  | { readonly action: "noop" }
  | { readonly action: "suspend-blocked" }
  | { readonly action: "record-opening-background"; readonly background: boolean }
  | { readonly action: "record-background" }
  | { readonly action: "deliver-pending-text"; readonly text: string; readonly clearBackground: boolean }
  | { readonly action: "check-children"; readonly clearBackground: boolean }
  | { readonly action: "advance"; readonly clearBackground: boolean }

export function decideAutonomyIdle(input: {
  readonly doc: MissionDocV3
  readonly background: boolean
  readonly unavailable: boolean
  readonly hasQuotaTimer: boolean
  readonly now: number
}): AutonomyIdleDecision {
  const { doc, background, unavailable, hasQuotaTimer, now } = input
  if (!hasActiveAutonomyPass(doc)) return { action: "noop" }
  const state = doc.autonomy
  if (unavailable) return !doc.pendingInstruction && state.phase === "working" ? { action: "suspend-blocked" } : { action: "noop" }
  if (doc.pendingInstruction) {
    return background || state.backgroundAt !== undefined
      ? { action: "record-opening-background", background }
      : { action: "noop" }
  }
  const quotaSettled = state.phase === "quota" && !hasQuotaTimer && (state.retryAt ?? 0) <= now
  if (state.phase !== "working" && state.phase !== "children" && !quotaSettled) return { action: "noop" }
  if (background) return { action: "record-background" }
  const clearBackground = state.backgroundAt !== undefined
  const text = pendingText(doc)
  if (text !== undefined) return { action: "deliver-pending-text", text, clearBackground }
  if (state.phase === "children") return { action: "check-children", clearBackground }
  return { action: "advance", clearBackground }
}

export type WakeAdmission = "ready" | "blocked" | "changed" | "ended" | "failed" | "interrupted" | "refused" | "unavailable" | "manual-goal"

export type AutonomyWakeDecision =
  | { readonly action: "restore-and-replay" }
  | { readonly action: "restore-and-reconcile" }
  | { readonly action: "settle-outcome"; readonly outcome: "failed" | "interrupted" }
  | { readonly action: "fail-or-suspend"; readonly phase: "error" | "stalled" }
  | { readonly action: "quota-unavailable" }
  | { readonly action: "suspend-blocked" }
  | { readonly action: "record-renewed-background"; readonly at: number }
  | { readonly action: "send-synthetic" }

export function decideAutonomyWakeOutcome(input: {
  readonly aborted: boolean
  readonly interrupted: boolean
  readonly deferred: boolean
  readonly admission: WakeAdmission
  readonly renewedWork: number | "unavailable" | "abort" | undefined
  readonly phase: Autonomy["phase"]
  readonly stalled: boolean
}): AutonomyWakeDecision {
  const { aborted, interrupted, deferred, admission, renewedWork, phase, stalled } = input
  if (aborted || interrupted || deferred || admission === "blocked" || admission === "changed" || renewedWork === "abort") {
    return { action: "restore-and-replay" }
  }
  if (admission === "ended") return { action: "restore-and-reconcile" }
  if (admission === "failed" || admission === "interrupted") return { action: "settle-outcome", outcome: admission }
  if (admission === "refused") return { action: "fail-or-suspend", phase: "error" }
  if ((admission === "unavailable" || renewedWork === "unavailable") && phase === "quota") {
    return { action: "quota-unavailable" }
  }
  if (admission !== "ready" || renewedWork === "unavailable") return { action: "suspend-blocked" }
  if (typeof renewedWork === "number") return { action: "record-renewed-background", at: renewedWork }
  if (stalled) return { action: "fail-or-suspend", phase: "stalled" }
  return { action: "send-synthetic" }
}

export type AutonomyReconcilePreDecision =
  | { readonly action: "noop" }
  | { readonly action: "schedule-quota"; readonly clearPendingInstruction: boolean }
  | { readonly action: "probe-activity" }

export function decideAutonomyReconcilePre(doc: MissionDocV3, boot: number): AutonomyReconcilePreDecision {
  if (!hasActiveAutonomyPass(doc)) return { action: "noop" }
  const state = doc.autonomy
  if (state.phase === "quota" && state.retryAt) {
    return { action: "schedule-quota", clearPendingInstruction: Boolean(doc.pendingInstruction) }
  }
  if (state.backgroundAt !== undefined && state.backgroundAt >= boot) return { action: "noop" }
  if (state.phase !== "working" && state.phase !== "children") return { action: "noop" }
  return { action: "probe-activity" }
}

export type AutonomyReconcileActivityDecision =
  | { readonly action: "noop" }
  | { readonly action: "unavailable" }
  | { readonly action: "idle-shared"; readonly busyAt: number }
  | { readonly action: "watch-busy"; readonly busyAt: number; readonly checkChildren: boolean }
  | { readonly action: "check-children" }
  | { readonly action: "idle" }
  | { readonly action: "settle-activity" }

export function decideAutonomyReconcileActivity(input: {
  readonly doc: MissionDocV3
  readonly activity: "unavailable" | { readonly busy: boolean; readonly busyAt?: number; readonly idleAt?: number; readonly outcome?: Session.Info["outcome"] }
  readonly observation?: { readonly busyAt?: number; readonly hook?: boolean }
  readonly start: number
  readonly boot: number
  readonly aborted: boolean
  readonly deferred: boolean
}): AutonomyReconcileActivityDecision {
  const { doc, activity, observation, start, boot, aborted, deferred } = input
  if (aborted || !hasActiveAutonomyPass(doc)) return { action: "noop" }
  if (activity === "unavailable") return { action: "unavailable" }
  if (observation && activity.busyAt !== observation.busyAt) return { action: "noop" }
  if (deferred) return { action: "noop" }
  const state = doc.autonomy
  const since = state.turns || state.sharedBusyAt !== undefined ? state.since : start
  if (activity.busy && (activity.busyAt ?? Infinity) >= boot) {
    if (activity.busyAt !== undefined && activity.busyAt >= start) {
      return observation?.hook
        ? { action: "idle-shared", busyAt: activity.busyAt }
        : { action: "watch-busy", busyAt: activity.busyAt, checkChildren: state.phase === "children" }
    }
    return state.phase === "children" ? { action: "check-children" } : { action: "noop" }
  }
  if (state.phase === "children") return { action: "settle-activity" }
  if (pendingText(doc) !== undefined) return { action: "idle" }
  if (since >= boot && ((activity.idleAt ?? 0) <= since || (activity.busyAt ?? start) < start)) return { action: "noop" }
  return { action: "settle-activity" }
}
