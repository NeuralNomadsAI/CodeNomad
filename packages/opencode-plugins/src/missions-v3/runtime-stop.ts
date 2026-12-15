import { isDeepStrictEqual } from "node:util"
import { withPendingUsage } from "./autonomy"
import { assertAvailable, assertNotPausing, withMissionTreeControl } from "./runtime-locks"
import { branchCancellation, type TreeControlContext } from "./runtime-pause"
import { isTerminalMissionStatus, type MissionDocV3 } from "./schema"
import { MissionStoreError, findOwnerInDocs, requireRevision } from "./store"

type LiveGoal = Awaited<ReturnType<TreeControlContext["native"]["readControlGoal"]>>
type OwnsSession = (doc: MissionDocV3, sid: string) => boolean

function runningWorkers(doc: MissionDocV3) {
  return new Set(doc.nodes.flatMap(n => n.kind === "task" && n.status === "running" && n.sessionID ? [n.sessionID] : []))
}

async function beginStop(ctx: TreeControlContext, doc: MissionDocV3, live: LiveGoal, ts: number) {
  const { native, store } = ctx
  const goal = await native.controlGoal(doc, live, { action: "stop" })
  // Capture the remaining assignments and revoke them together, merging reports received during goal control.
  const updated = await store.update(doc.id, undefined, cur => {
    const current = withPendingUsage(store.projectToken, cur)
    const sessions = runningWorkers(current)
    if (current.sessionID) sessions.add(current.sessionID)
    return {
      ...current, status: "paused", gracefulPause: undefined, goal, pendingStopSessionIDs: [...sessions],
      nodes: current.nodes.map(n => n.kind === "task" && n.status === "running"
        ? { ...n, status: "cancelled", updatedAt: Math.max(n.updatedAt, ts) } : n),
    }
  }).catch(async error => {
    if (error instanceof MissionStoreError) throw error
    const saved = await store.get(doc.id)
    if (!saved?.pendingStopSessionIDs) throw error
    return saved
  })
  ctx.disarm(doc.id)
  return updated
}

/** Retire only outstanding assignments, preserving the coordinator's final outcome and run. */
async function finishWorkers(ctx: TreeControlContext, doc: MissionDocV3, ts: number, owns: OwnsSession) {
  if (!runningWorkers(doc).size) return true
  const checkPass = (current: MissionDocV3) => {
    if (current.status !== doc.status || current.sessionID !== doc.sessionID || current.runs.at(-1)?.id !== doc.runs.at(-1)?.id) {
      throw new MissionStoreError("conflict", "Mission pass changed")
    }
  }
  const read = async () => {
    const current = requireRevision(doc.id, await ctx.store.get(doc.id, true))
    checkPass(current)
    return current
  }
  for (const sid of runningWorkers(await read())) {
    if (!owns(doc, sid)) continue
    const activity = await ctx.native.sessionActivity(sid, doc)
    // In a settled Mission the coordinator can still have its own unfinished task.
    const assignmentFor = (current: MissionDocV3) => sid === current.sessionID
      ? current.nodes.find(n => n.kind === "task" && n.sessionID === sid && n.status === "running")
      : findOwnerInDocs([current], sid)?.node
    const assignment = assignmentFor(doc)
    const latest = assignmentFor(await read())
    if (latest?.status !== "running" || latest.id !== assignment?.id || latest.key !== assignment.key) continue
    if (activity === "unavailable" || (activity.busy && !await ctx.native.interruptSession(sid))) continue
    const updated = await ctx.store.update(doc.id, undefined, cur => {
      checkPass(cur)
      const assigned = doc.nodes.filter(n => n.kind === "task" && n.sessionID === sid && n.status === "running")
      return {
        ...cur,
        nodes: cur.nodes.map(n => n.kind === "task" && n.sessionID === sid && n.status === "running"
          && assigned.some(a => a.id === n.id && a.key === n.key)
          ? { ...n, status: "cancelled", updatedAt: Math.max(n.updatedAt, ts) } : n),
      }
    }, "retry")
    ctx.emit(updated)
  }
  return runningWorkers(await read()).size === 0
}

/** Save each confirmation before calling another session. Retry only the write if its acknowledgement was lost. */
async function saveStop(
  ctx: TreeControlContext, doc: MissionDocV3, remaining: readonly string[], waitingForChild: boolean, ts: number,
) {
  const done = !remaining.length && !waitingForChild
  const write = () => ctx.store.update(doc.id, undefined, cur => ({
    ...cur, pendingStopSessionIDs: done ? undefined : remaining,
    status: done ? "stopped" : "paused",
    runs: done ? cur.runs.map(r => r.status === "running" ? { ...r, status: "stopped", endedAt: ts } : r) : cur.runs,
  }))
  return write().catch(async error => {
    if (error instanceof MissionStoreError) throw error
    const saved = await ctx.store.get(doc.id)
    if (!saved) throw error
    if (done ? saved.status === "stopped" : isDeepStrictEqual(saved.pendingStopSessionIDs, remaining)) return saved
    return write()
  })
}

export async function stopMissionTree(ctx: TreeControlContext, missionID: string, expectedRevision: number | undefined, ts: number) {
  const { store, native } = ctx
  // Until the last revision check, reports can still settle work and notify its owner.
  let rootGoal: LiveGoal
  if (expectedRevision !== undefined) {
    assertAvailable(store.projectToken, missionID)
    assertNotPausing(store.projectToken, missionID)
    const root = requireRevision(missionID, await store.get(missionID), expectedRevision)
    if (!root.pendingStopSessionIDs && !isTerminalMissionStatus(root.status)) rootGoal = await native.readControlGoal(root)
  }
  return withMissionTreeControl(store, missionID, expectedRevision, "stop", docs => store.withControlSessions(docs, async (owns, tree) => {
    const errors: unknown[] = []
    const waiting = new Set<string>()
    const cancelBranch = branchCancellation(native, tree)
    const prepared: MissionDocV3[] = []
    for (const doc of tree) {
      let next = doc
      if (doc.pendingGoalClear || (!doc.pendingStopSessionIDs && !isTerminalMissionStatus(doc.status))) {
        try {
          if (doc.sessionID && !owns(doc, doc.sessionID)) throw new MissionStoreError("conflict", "Mission coordinator changed")
          if (!isTerminalMissionStatus(doc.status) && [...runningWorkers(doc)].some(sid => !owns(doc, sid))) {
            throw new MissionStoreError("conflict", "Mission worker changed")
          }
          next = await native.finishGoalClear(doc)
          if (!isTerminalMissionStatus(next.status) && !next.pendingStopSessionIDs) {
            // The root's preflight predates the tree reservation. Never retarget its clear.
            const live = await native.readControlGoal(next)
            const replaced = doc.id === missionID && rootGoal && rootGoal.id !== live?.id
            next = await beginStop(ctx, next, replaced ? null : live, ts)
          }
        } catch (error) {
          if (doc.id === missionID) throw error
          // A refused child goal must not strand the other coordinators after clearing their goals.
          waiting.add(doc.id)
          errors.push(error)
        }
      }
      if (next.pendingStopSessionIDs || next.status === "stopped") cancelBranch(doc.id)
      prepared.push(next)
    }

    // Settle children first: an ancestor cannot confirm Stop while a descendant still needs repair.
    for (let doc of prepared.reverse()) {
      const { id, parentID, pendingStopSessionIDs: pending } = doc
      if (isTerminalMissionStatus(doc.status) && !await finishWorkers(ctx, doc, ts, owns)) waiting.add(id)
      if (pending || doc.status === "stopped") {
        const before = doc
        try { doc = await native.syncAutomations(doc) } catch (error) { errors.push(error) }
        if (pending) {
          const waitingForChild = waiting.has(id)
          let remaining = pending
          for (const sid of pending) {
            if (!owns(doc, sid) || !await native.interruptAssignedSession(sid, doc)) continue
            remaining = remaining.filter(s => s !== sid)
            doc = await saveStop(ctx, doc, remaining, waitingForChild, ts)
          }
          if (remaining.length) waiting.add(id)
          if (!pending.length && !waitingForChild) doc = await saveStop(ctx, doc, [], false, ts)
        }
        try { await ctx.syncParentNode(doc, ts) } catch (error) { errors.push(error) }
        if (pending || doc.revision !== before.revision) ctx.emit(doc)
      }
      if (waiting.has(id) && parentID) waiting.add(parentID)
    }
    if (waiting.size) throw new MissionStoreError("conflict", `Mission ${missionID} could not interrupt all sessions`)
    if (errors.length) throw errors[0]
  }))
}
