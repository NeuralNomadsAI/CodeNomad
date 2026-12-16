import { setImmediate } from "node:timers/promises"
import { isDeepStrictEqual } from "node:util"
import type { Goal } from "@opencode/schema/goal"
import { beforeArming, matchesArming, queueID } from "./goal-observation"
import { goalSnapshot, isRestartResumable, issuedGoal, type MissionNativeBridge } from "./runtime-helpers"
import { childWakeCheck, commandActivation, confirmGoalActivation, markGoalControl, replayPendingReports, withGoalControl } from "./runtime-locks"
import { activeRun, isCommandRun, type MissionDocV3, type MissionRunV3 } from "./schema"
import type { MissionStoreV3 } from "./store"

type Context = { readonly store: MissionStoreV3; readonly native: MissionNativeBridge }
type ChildWait = NonNullable<MissionDocV3["goal"]>["childWait"]
const userPause = "Paused by the user"

function passBound(doc: MissionDocV3, wait: NonNullable<ChildWait>) {
  const run = activeRun(doc)
  return doc.status === "running" && !doc.pendingStopSessionIDs && doc.sessionID === wait.sessionID
    && !!run && !run.shell && run.id === wait.runID
}

export function childWaitBoundToPass(doc: MissionDocV3) {
  const wait = doc.goal?.childWait
  return !!wait && passBound(doc, wait)
}

export function matchesChildWait(doc: MissionDocV3, live: Goal.State | null) {
  const wait = doc.goal?.childWait
  const window = wait?.pauseWindow
  return !!wait && live?.status === "paused" && live.reason === userPause && bound(doc, live)
    && (wait.pausedAt !== undefined ? live.updatedAt === wait.pausedAt
      : !!window && live.updatedAt >= window.from && live.updatedAt <= window.to)
}

export function pendingChildRepair(doc: MissionDocV3, live: Goal.State | null) {
  const wait = doc.goal?.childWait
  if (!wait || !passBound(doc, wait) || live?.status !== "active" || live.id !== doc.goal?.goalID) return false
  const window = wait.resumeWindow
  return window ? live.updatedAt >= window.from && live.updatedAt <= window.to : live.updatedAt === wait.resumeAt
}

/** A repair verifies delivery against the activation, independently of the
 * original pause. Only an unconfirmed pause reservation must wait. */
export function canCheckChildWake(wait: ChildWait) {
  return !!wait && !wait.interrupted && (wait.pausedAt !== undefined || !!wait.pauseWindow
    || wait.resumeAt !== undefined || !!wait.resumeWindow)
}

// An event can narrow the command window to its exact activation while a
// retry sleeps. Keep the remaining budget and every other receipt field.
export function sameChildWake(saved: ChildWait, current: ChildWait) {
  if (!saved?.resumeWindow || current?.resumeAt === undefined) return isDeepStrictEqual(saved, current)
  const { resumeWindow, ...before } = saved
  const { resumeAt, ...after } = current
  return resumeAt >= resumeWindow.from && resumeAt <= resumeWindow.to && isDeepStrictEqual(before, after)
}

/** A restart pause after the wake proves activation, including when a
 * refused command left the synthetic input pending repair. */
export function restartedChildWake(doc: MissionDocV3, live: Goal.State | null) {
  const saved = doc.goal
  const wait = saved?.childWait
  if (!wait || !live || !bound(doc, live) || !isRestartResumable(doc, live)) return false
  const retry = wait.resumeWindow?.restart
  if (retry && retry.boot === live.boot) return live.updatedAt === retry.pausedAt
  const since = wait.queuedIn ? saved.dispatchedAt : wait.resumeAt ?? wait.resumeWindow?.to
  if (since !== undefined) return wait.queuedIn !== queueID && live.updatedAt >= since
  const paused = wait.pausedAt ?? wait.pauseWindow?.to
  return !!saved.childResult && paused !== undefined && live.updatedAt > paused
}

/** Also recover a restart pause when all eligible children already left before any wake was sent. */
export async function canResumeRestartedWait(ctx: Context, doc: MissionDocV3, live: Goal.State | null) {
  if (restartedChildWake(doc, live)) return true
  const saved = doc.goal
  const wait = saved?.childWait
  if (!wait || !live || !bound(doc, live) || !isRestartResumable(doc, live)) return false
  if (wait.queuedIn || wait.resumeAt !== undefined || wait.resumeWindow) return false
  const paused = wait.pausedAt ?? wait.pauseWindow?.to
  if (paused === undefined || live.updatedAt <= paused) return false
  return !await hasReportingChild(ctx, doc)
}

function bound(doc: MissionDocV3, live: Goal.State) {
  const wait = doc.goal?.childWait
  return !!wait && !wait.interrupted && passBound(doc, wait)
    && live.id === doc.goal?.goalID && live.rounds < live.maxRounds
}

function childCanAdvance(child: MissionDocV3, pass: MissionRunV3) {
  if (child.autonomy) return true
  const goal = child.goal
  if (!goal) return true
  if (goal.childWait && goal.childWait.runID === pass.id) return !goal.childWait.interrupted
  // A freshly started or reticked pass may not have armed or activated its Goal yet.
  if ((goal.dispatchedAt ?? -1) < pass.startedAt && (goal.activatedAt ?? -1) < pass.startedAt) return true
  return goal.status === "active" || goal.armingAt !== undefined || !!goal.restartPending || !!goal.blockedRestart
    || (goal.status === "paused" && !!goal.childResult)
}

/** Reserve the wait in the progress write. A child can report while /goal pause is in flight. */
export async function reserveChildWait(ctx: Context, doc: MissionDocV3) {
  const run = activeRun(doc)
  if (!doc.sessionID || !run || run.shell || doc.pendingStopSessionIDs
    || doc.goal?.status !== "active" || (doc.goal.dispatchedAt ?? -1) < run.startedAt
    || doc.nodes.some(n => n.kind === "task" && (n.status === "ready" || n.status === "running"))) return
  if (!await hasReportingChild(ctx, doc)) return
  await ctx.store.assertCoordinator(doc)
  return { sessionID: doc.sessionID, runID: run.id }
}

async function hasReportingChild(ctx: Context, doc: MissionDocV3) {
  for (const node of doc.nodes) {
    if (node.kind !== "mission" || node.status !== "running") continue
    const child = await ctx.store.get(node.childMissionID, true)
    const pass = child && activeRun(child)
    if (child?.parentID === doc.id && child.autoReport && child.status === "running" && child.sessionID
      && child.sessionID === node.sessionID && pass && !isCommandRun(child, pass) && childCanAdvance(child, pass)) return true
  }
  return false
}

/** Caller holds the coordinator lifecycle lock through command and receipt. */
export async function pauseForChildren(ctx: Context, doc: MissionDocV3, now: () => number) {
  const { result, mission } = await withGoalControl(ctx.store, doc, () => pauseAndConfirm(ctx, doc, now))
  // A child can report while the native pause awaits its return. Drain the
  // coordinator's own reports before deciding whether it still needs a wake.
  return mission ?? result
}

async function pauseAndConfirm(ctx: Context, doc: MissionDocV3, now: () => number) {
  const reservation = doc.goal!.childWait!
  const { sessionID } = reservation
  const { native, store } = ctx
  const live = await native.sessionActivity(sessionID, doc) === "unavailable" ? undefined : await native.readGoal(sessionID)
  let wait: typeof reservation | undefined
  if (live !== "unavailable" && live?.status === "active" && !beforeArming(doc, live)
    && issuedGoal(doc, live) && live.rounds < live.maxRounds) {
    const latest = await store.get(doc.id, true)
    if (latest && passBound(latest, reservation) && latest.goal?.childWait && !latest.goal.childWait.interrupted
      && !latest.goal.childResult && await hasReportingChild(ctx, latest)) {
      const from = now()
      const sent = await native.sendGoalCommand(sessionID, "pause")
      const to = now()
      let seen = await native.readGoal(sessionID)
      if (seen === "unavailable") seen = await native.readGoal(sessionID)
      // A lost acknowledgement can still leave the matching command's write.
      // Later user pauses must fall outside this interval.
      if (seen === "unavailable" && sent) wait = { ...reservation, pauseWindow: { from, to } }
      else if (seen !== "unavailable" && seen?.status === "paused" && seen.id === live.id
        && seen.reason === userPause && seen.updatedAt >= from && seen.updatedAt <= to
        && seen.rounds === live.rounds) wait = { ...reservation, pausedAt: seen.updatedAt }
    }
  }
  return store.update(doc.id, undefined, cur => {
    if (!cur.goal?.childWait || !passBound(cur, reservation)) return cur
    return {
      ...cur, goal: wait && live && live !== "unavailable" ? {
        ...goalSnapshot(cur, live, now()), status: "paused", dispatchedAt: cur.goal?.dispatchedAt, activatedAt: live.updatedAt,
        childWait: { ...wait, ...(cur.goal.childWait.interrupted ? { interrupted: true } : {}) },
        childResult: cur.goal?.childResult,
      } : { ...cur.goal, childWait: undefined },
    }
  }, "retry")
}

type Wake = { mission: MissionDocV3; outcome: "skipped" | "unavailable" | "queued" | "active" | "restart"; live?: Goal.State }

/** Replayed reports can supersede the command's document even on refusal. */
export async function wakeForChildren(ctx: Context, doc: MissionDocV3, now: () => number): Promise<Wake> {
  const wait = doc.goal?.childWait
  if (!wait || wait.interrupted || wait.sessionID !== doc.sessionID) {
    return { mission: doc, outcome: "skipped" }
  }
  // A queued wake or a pending delivery repair already owns its activation.
  if (!doc.goal?.childResult && !wait.queuedIn && wait.resumeAt === undefined && !wait.resumeWindow
    && await hasReportingChild(ctx, doc)) return { mission: doc, outcome: "skipped" }
  const { result, mission } = await withGoalControl(ctx.store, doc, () => resumeAndConfirm(ctx, doc, now))
  return { mission: mission ?? result.mission, outcome: result.outcome, live: result.live }
}

// The write may have failed. Only retry against the very same receipt,
// sampling native state again after replay.
function replayBeforeWake(ctx: Context, doc: MissionDocV3, now: () => number): Promise<Wake> | undefined {
  return replayPendingReports(ctx.store, doc, "wake")?.then(({ latest, samePass }) => {
    if (!samePass || latest.goal?.goalID !== doc.goal?.goalID
      || !isDeepStrictEqual(latest.goal?.childWait, doc.goal?.childWait)) {
      return { mission: latest, outcome: "skipped" as const }
    }
    return resumeAndConfirm(ctx, latest, now)
  })
}

async function resumeAndConfirm(ctx: Context, doc: MissionDocV3, now: () => number): Promise<Wake> {
  const { native, store } = ctx
  const wait = doc.goal!.childWait!
  const { sessionID } = wait
  const finish = (outcome: Wake["outcome"], mission = doc): Wake => ({ mission, outcome })
  await store.assertCoordinator(doc, "activate")
  if (await native.sessionActivity(sessionID, doc) === "unavailable") return finish("unavailable")
  const initial = await native.readGoal(sessionID)
  if (initial === "unavailable") return finish(initial)
  if (!initial || !bound(doc, initial)) return finish("skipped")
  if (wait.queuedIn === queueID) {
    if (initial.status === "active" && !beforeArming(doc, initial)) {
      return finish("skipped", (await native.observeActivation(doc, initial)).mission)
    }
    return finish("skipped")
  }
  if (pendingChildRepair(doc, initial)) return confirmChildDelivery(ctx, doc, now, initial, wait.resumeWindow)
  if (!matchesChildWait(doc, initial) && await canResumeRestartedWait(ctx, doc, initial)) {
    return { mission: doc, outcome: "restart", live: initial }
  }
  if (wait.resumeAt !== undefined || !matchesChildWait(doc, initial)) return finish("skipped")
  // The command left the original pause intact. A new child can now satisfy the wait.
  if (wait.resumeWindow && !doc.goal?.childResult && await hasReportingChild(ctx, doc)) return finish("skipped")
  if (await native.applyExecution(sessionID, doc.profiles?.coordinator) === "unavailable") return finish("unavailable")
  const live = doc.goal?.childResult ? initial : await native.readGoal(sessionID)
  if (live === "unavailable") return finish(live)
  if (!matchesChildWait(doc, live) || live?.updatedAt !== initial.updatedAt) return finish("skipped")
  for (;;) {
    if (!doc.goal?.childResult) {
      const current = await store.get(doc.id, true)
      if (!current || !matchesChildWait(current, live)) return finish("skipped")
      if (current.revision !== doc.revision && !current.goal?.childResult && await hasReportingChild(ctx, current)) {
        return finish("skipped", current)
      }
      doc = current
    }
    const verified = await store.verifyWakePath(doc, async () => {
      const sample = await native.readGoal(sessionID)
      // The final native read can itself enqueue an interrupt.
      await setImmediate()
      return sample
    })
    if (verified === "unavailable") return finish(verified)
    if (!isDeepStrictEqual(verified, live)) return finish("skipped")
    const check = childWakeCheck(store.projectToken, doc)
    if (check === "interrupted") return finish("skipped")
    if (check === "current") break
  }
  const replay = replayBeforeWake(ctx, doc, now)
  if (replay) return replay
  const from = now()
  const pending = { armingAt: from, goalID: live.id }
  markGoalControl(store.projectToken, doc.id, "resume", pending)
  const sent = await native.sendGoalCommand(sessionID, "resume")
  const to = now()
  const observed = await native.readGoal(sessionID)
  // Keep the pause receipt until activation. Only a new daemon can retry
  // an acknowledged command against this exact pause.
  if (sent && (observed === "unavailable" || matchesChildWait(doc, observed))) {
    return finish("queued", await store.update(doc.id, undefined, cur => ({
      ...cur, goal: { ...cur.goal!, dispatchedAt: from, childWait: { ...wait, queuedIn: queueID, resumeWindow: undefined } },
    }), "retry"))
  }
  if (observed === "unavailable") return confirmChildDelivery(ctx, doc, now, undefined, { from, to })
  if (observed && !matchesArming(observed, pending)) return finish("skipped")
  if (observed?.status !== "active") {
    // The goal can finish before the command returns. A matching completion
    // identifies it directly; an anonymous clear needs the activation event.
    const activation = commandActivation(store.projectToken, doc.id)
    if (!activation && observed?.status !== "complete") return finish("skipped")
    return finish("active", await store.update(doc.id, undefined, cur => ({
      ...cur, goal: { ...goalSnapshot(cur, observed ?? activation!, now()), dispatchedAt: from, activatedAt: activation?.updatedAt },
    }), "retry"))
  }
  return sent ? publishActivation(ctx, doc, now, observed) : confirmChildDelivery(ctx, doc, now, observed, { from, to })
}

/** Save proof before reading context. If restart readback was lost, retain
 * the original pause as well: the command may have had no effect at all. */
export async function confirmChildDelivery(
  ctx: Context, doc: MissionDocV3, now: () => number, active: Goal.State | undefined,
  attempt?: { from: number; to: number; restart?: { boot: string; pausedAt: number } },
): Promise<Wake> {
  if (attempt) {
    const { from, restart } = attempt
    doc = await ctx.store.update(doc.id, undefined, cur => {
      const goal = cur.goal!
      const wait = restart ? { sessionID: cur.sessionID!, runID: activeRun(cur)!.id } : goal.childWait!
      const snapshot = restart && active ? {
        ...goalSnapshot(cur, active, now()), dispatchedAt: from, activatedAt: active.updatedAt,
        restartResumes: goal.restartResumes + 1, lastResumedBoot: restart.boot,
      } : restart ? { ...goal, status: "paused" as const, updatedAt: now() } : goal
      return { ...cur, goal: {
        ...snapshot, childResult: goal.childResult,
        childWait: { ...wait, queuedIn: undefined, resumeAt: active?.updatedAt, resumeWindow: active ? undefined : attempt },
      } }
    }, "retry")
  }
  if (!active) return { mission: doc, outcome: "unavailable" }
  const delivery = await ctx.store.verifyWakePath(doc, async () => {
    const sample = await ctx.native.checkChildWake(doc, active)
    // Keep the path watched until interruptions from the final read are visible.
    await setImmediate()
    return sample
  })
  const replay = replayBeforeWake(ctx, doc, now)
  if (replay) return replay
  if (delivery === "unavailable") return { mission: doc, outcome: delivery }
  if (delivery === "changed" || delivery === "blocked" || childWakeCheck(ctx.store.projectToken, doc) === "interrupted"
    || (delivery === "missing" && !await ctx.native.repairChildWake(doc, active))) {
    return { mission: doc, outcome: "skipped" }
  }
  return publishActivation(ctx, doc, now, active)
}

async function publishActivation({ store }: Context, doc: MissionDocV3, now: () => number, active: Goal.State): Promise<Wake> {
  confirmGoalActivation(store.projectToken, doc, active)
  const mission = await store.update(doc.id, undefined, cur => ({
    ...cur, goal: { ...goalSnapshot(cur, active, now()), dispatchedAt: active.updatedAt, activatedAt: active.updatedAt,
      childResult: cur.goal?.childResult },
  }), "retry")
  return { mission, outcome: "active" }
}
