import { deliveredTurn, withPendingUsage } from "./autonomy"
import { goalSnapshot, issuedGoal, matchesOpening, openingBinding } from "./runtime-helpers"
import { commandActivation, holdOpeningBriefs, withMissionTreeControl } from "./runtime-locks"
import type { ScheduleTickContext } from "./runtime-schedule"
import { activeRun, type MissionDocV3 } from "./schema"
import { MissionStoreError, requireRevision } from "./store"

export interface TreeControlContext extends Pick<ScheduleTickContext, "store" | "native" | "emit" | "syncParentNode"> {
  disarm(id: string): void
}

// A settled ancestor may be skipped. Cancel only branches whose control
// has committed, before the next native read can release a pending send.
export function branchCancellation(native: TreeControlContext["native"], tree: MissionDocV3[]) {
  const children = new Map<string, string[]>()
  for (const { id, parentID } of tree) {
    if (!parentID) continue
    const ids = children.get(parentID) ?? []
    ids.push(id)
    children.set(parentID, ids)
  }
  return (id: string) => {
    const queue = [id]
    for (const member of queue) {
      native.cancelPrompts(member)
      for (const child of children.get(member) ?? []) queue.push(child)
      children.delete(member)
    }
  }
}

/** A missing goal at preflight can still activate while the parent pauses.
 * Bind any observed activation now, or keep the dispatch proof for Resume. */
function pausedGoal(project: string, doc: MissionDocV3, snapshot: MissionDocV3["goal"]) {
  const { goal, pendingInstruction: instruction } = doc
  const run = activeRun(doc)
  if (!instruction || instruction.goalID || instruction.sessionID !== doc.sessionID
    || !run || run.shell || instruction.runID !== run.id || !snapshot || snapshot.goalID
    || !goal?.armingObjective || goal.goalID || goal.armingAt === undefined
    || goal.armingAt !== goal.dispatchedAt || goal.armingAt < run.startedAt) return snapshot
  const active = commandActivation(project, doc.id)
  if (active && (issuedGoal(doc, active) || matchesOpening(doc, active))) {
    return { ...goalSnapshot(doc, active, snapshot.updatedAt), dispatchedAt: goal.dispatchedAt, activatedAt: active.updatedAt }
  }
  return { ...snapshot, dispatchedAt: goal.dispatchedAt, armingAt: goal.armingAt,
    armingObjective: goal.armingObjective, armingPreviousID: goal.armingPreviousID,
    armingID: goal.armingID, armingUntil: goal.armingUntil, observedID: goal.observedID, readback: goal.readback, openingOnly: goal.openingOnly }
}

export function pauseMissionTree(
  ctx: TreeControlContext, missionID: string, expectedRevision: number | undefined, graceful: boolean, ts: number,
) {
  const { store, native } = ctx
  return withMissionTreeControl(store, missionID, expectedRevision, graceful ? "graceful" : "interrupt", async tree => {
    const active = tree.filter(d => d.status === "running" || d.status === "idle" || d.status === "paused")
    const pending = active.filter(d => d.status !== "paused" || (d.gracefulPause && !graceful))
    const goals = new Map<string, MissionDocV3["goal"]>()
    const prepared = []
    requireRevision(missionID, await store.get(missionID), expectedRevision)
    for (const doc of pending) prepared.push({ doc, live: await native.readControlGoal(doc) })
    // Validate the entire subtree before the first native effect. A task may have reported during the reads.
    for (const { doc } of prepared) {
      if (doc.id !== missionID) requireRevision(doc.id, await store.get(doc.id), doc.revision)
    }
    requireRevision(missionID, await store.get(missionID), expectedRevision)
    // Keep an observed goal's original opening through a refused pause.
    // Matching the adopted goal here grants no ownership of it.
    for (const { doc, live } of prepared) {
      if (doc.autonomy || (live?.status === "active" && (issuedGoal(doc, live) || openingBinding(doc, live)
        || (doc.goal?.status === "active" && doc.goal.goalID === live.id)))) {
        holdOpeningBriefs(store.projectToken, doc.id)
      } else native.cancelPrompts(doc.id, "pause")
    }
    const pauseRequests: { sessionID: string; goalID: string }[] = []
    try {
      for (const { doc, live } of prepared) {
        const goal = await native.controlGoal(doc, live, {
          action: "pause", onSent: (sessionID, goalID) => pauseRequests.push({ sessionID, goalID }),
        })
        goals.set(doc.id, goal)
      }
      if (!graceful) {
        await store.withControlSessions(pending, async owns => {
          let failed = false
          for (const doc of pending) {
            const current = requireRevision(doc.id, await store.get(doc.id))
            const sessions = new Set(current.nodes.flatMap(n =>
              n.kind === "task" && n.status === "running" && n.sessionID ? [n.sessionID] : []))
            if (current.sessionID) sessions.add(current.sessionID)
            for (const sid of sessions) {
              if (!owns(doc, sid) || !await native.interruptAssignedSession(sid, doc)) failed = true
            }
          }
          if (failed) throw new MissionStoreError("conflict", `Mission ${missionID} could not interrupt all sessions`)
        })
      }
      for (const doc of pending) native.cancelPrompts(doc.id, "pause")
    } catch (error) {
      // Only undo goals this request paused; a pre-existing graceful pause must stay in force.
      for (const { sessionID, goalID } of pauseRequests.reverse()) {
        const current = await native.readGoal(sessionID)
        if (current !== "unavailable" && current?.id === goalID && current.status === "paused") {
          await native.sendGoalCommand(sessionID, "resume")
        }
      }
      throw error
    }

    const errors: unknown[] = []
    for (const doc of active) {
      let updated = doc
      if (goals.has(doc.id)) {
        updated = await store.update(doc.id, undefined, cur => ({
          ...withPendingUsage(store.projectToken, deliveredTurn(store.projectToken, cur) ?? cur), status: "paused",
          goal: pausedGoal(store.projectToken, cur, goals.get(doc.id)), gracefulPause: graceful || undefined,
        })).catch(async error => {
          if (error instanceof MissionStoreError) throw error
          const saved = await store.get(doc.id)
          if (saved?.status !== "paused" || !!saved.gracefulPause !== graceful) throw error
          return saved
        })
        native.cancelPrompts(doc.id)
        ctx.disarm(doc.id)
      }
      try { updated = await native.syncAutomations(updated) } catch (error) { errors.push(error) }
      try { await ctx.syncParentNode(updated, ts) } catch (error) { errors.push(error) }
      if (updated.revision !== doc.revision) ctx.emit(updated)
    }
    if (errors.length) throw errors[0]
  })
}

export async function pauseAutonomousTree(
  ctx: TreeControlContext, paused: MissionDocV3, ts: () => number, isAborted: () => boolean,
) {
  const { store } = ctx
  const samePaused = (current: MissionDocV3 | undefined): current is MissionDocV3 =>
    !isAborted() && current?.status === "paused" && current.sessionID === paused.sessionID
    && activeRun(current)?.id === activeRun(paused)?.id
    && current.autonomy?.phase === paused.autonomy?.phase
    && current.autonomy?.since === paused.autonomy?.since
    && current.autonomy?.turns === paused.autonomy?.turns
    && current.coordinatorReportID === paused.coordinatorReportID
  let current = await store.get(paused.id, true)
  while (samePaused(current)) {
    const revision = current.revision
    try {
      await pauseMissionTree({
        ...ctx,
        syncParentNode: (doc, at) => doc.id === paused.id ? Promise.resolve() : ctx.syncParentNode(doc, at),
      }, paused.id, revision, false, ts())
      return
    } catch (error) {
      if (!(error instanceof MissionStoreError) || error.code !== "conflict") throw error
      const latest = await store.get(paused.id, true)
      if (!samePaused(latest)) return
      if (latest.revision === revision) throw error
      current = latest
    }
  }
}

export async function pauseBudgetMission(
  ctx: TreeControlContext, exhausted: MissionDocV3, ts: () => number, isAborted: () => boolean,
) {
  const { store } = ctx
  const stillExhausted = (current: MissionDocV3 | undefined): current is MissionDocV3 =>
    !isAborted() && current?.status === "running" && current.sessionID === exhausted.sessionID
    && activeRun(current)?.id === activeRun(exhausted)?.id
    && withPendingUsage(store.projectToken, current).autonomy?.phase === "budget"
  try {
    let current = await store.get(exhausted.id, true)
    while (stillExhausted(current)) {
      const revision = current.revision
      try {
        await pauseMissionTree(ctx, exhausted.id, revision, false, ts())
        return
      } catch (error) {
        if (!(error instanceof MissionStoreError) || error.code !== "conflict") throw error
        const latest = await store.get(exhausted.id, true)
        if (!stillExhausted(latest)) return
        if (latest.revision === revision) throw error
        current = latest
      }
    }
  } catch (error) {
    console.warn("Mission budget pause failed", error)
  }
}
