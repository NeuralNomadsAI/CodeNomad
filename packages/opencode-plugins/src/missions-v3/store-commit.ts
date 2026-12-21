import { isDeepStrictEqual } from "node:util"
import type { Schema } from "effect"
import {
  applyTerminalLink, missionDocKey, terminalPass, terminalSummaryDrift,
  type MissionDocV3, type MissionSubMissionNodeV3,
} from "./schema"
import { awaitingOpening, type MissionStorageAdapter } from "./store-graph"
import { invalidateWakePaths, reportOrder } from "./store-ownership"

export type MissionWrite = { before?: MissionDocV3; after: MissionDocV3 }

/** Under the project lock, repair a terminal Mission's polluted summary and/or
 * drifted open parent link atomically after revalidating revision and pass state.
 * Never fabricates `goal.childResult`; reports `wokeParent` only when an active
 * link on a running parent with an active child wait becomes terminal. */
export async function repairTerminalDocs(
  missionID: string,
  expectedRevision: number,
  repairLink: boolean,
  ops: {
    readonly get: (id: string) => Promise<MissionDocV3 | undefined>
    readonly prepare: (current: MissionDocV3, candidate: MissionDocV3, retired: Map<MissionDocV3, MissionDocV3>) => Promise<MissionDocV3>
    readonly commit: (retired: Map<MissionDocV3, MissionDocV3>, changes: MissionWrite[]) => Promise<void>
    readonly now: () => number
  },
): Promise<{ readonly mission?: MissionDocV3; readonly changed: MissionDocV3[]; readonly wokeParent?: MissionDocV3 }> {
  const current = await ops.get(missionID)
  const terminal = current && current.revision === expectedRevision ? terminalPass(current) : undefined
  if (!current || !terminal) return { mission: current, changed: [] }
  const retired = new Map<MissionDocV3, MissionDocV3>()
  const changes: MissionWrite[] = []
  const ts = ops.now()
  let mission = current
  const summary = terminalSummaryDrift(current)
  if (summary !== undefined) {
    mission = await ops.prepare(current, {
      ...current, summary, revision: current.revision + 1, updatedAt: Math.max(ts, current.updatedAt),
    }, retired)
    changes.push({ before: current, after: mission })
  }
  const parent = repairLink && mission.parentID ? await ops.get(mission.parentID) : undefined
  const link = parent?.nodes.find((n): n is MissionSubMissionNodeV3 => n.kind === "mission" && n.childMissionID === mission.id)
  const nextLink = link && applyTerminalLink(link, { ...terminal, summary: mission.autoReport ? terminal.summary : undefined })
  let wokeParent: MissionDocV3 | undefined
  if (parent && nextLink) {
    const nextParent = await ops.prepare(parent, {
      ...parent,
      nodes: parent.nodes.map(n => (n === link ? nextLink : n)),
      revision: parent.revision + 1,
      updatedAt: Math.max(ts, parent.updatedAt),
    }, retired)
    changes.push({ before: parent, after: nextParent })
    if (nextParent.status === "running" && (
      (nextParent.autonomy?.phase === "children" && nextParent.autonomy.waiting?.includes(mission.id))
      || (!nextParent.autonomy && Boolean(nextParent.goal?.childWait && !nextParent.goal.childWait.interrupted))
    )) {
      wokeParent = nextParent
    }
  }
  if (changes.length) await ops.commit(retired, changes)
  return { mission, changed: changes.map(c => c.after), ...(wokeParent ? { wokeParent } : {}) }
}

/** Under the project lock, publish revocations before their successors and
 * the primary document last. Only acknowledged effects may retry a write. */
export async function commitMissionWrites(
  storage: MissionStorageAdapter, projectToken: string, writes: MissionWrite[], policy?: "confirm" | "retry",
  onUncertain?: () => Promise<void>,
) {
  const key = (doc: MissionDocV3) => missionDocKey(projectToken, doc.id)
  const write = (doc: MissionDocV3) => storage.set(key(doc), doc as unknown as Schema.Json)
  const read = (doc: MissionDocV3) => storage.get(key(doc)).catch(() => storage.get(key(doc)))
  let index = 0
  let confirmedUnchanged = false
  try {
    for (; index < writes.length; index++) {
      const { before, after } = writes[index]!
      try {
        await write(after)
      } catch (error) {
        if (!policy) throw error
        const saved = await read(after)
        if (isDeepStrictEqual(saved, after) && (policy === "retry" || index === writes.length - 1)) continue
        if (policy !== "retry" || !isDeepStrictEqual(saved, before)) {
          confirmedUnchanged = isDeepStrictEqual(saved, before)
          throw error
        }
        await write(after).catch(async retryError => {
          const retried = await read(after)
          if (!isDeepStrictEqual(retried, after)) {
            confirmedUnchanged = isDeepStrictEqual(retried, before)
            throw retryError
          }
        })
      }
    }
  } catch (error) {
    if (writes.length === 1) {
      if (!confirmedUnchanged) await onUncertain?.()
      throw error
    }
    // A rejected set may have landed. Never revive former authority unless
    // the successor's publication has been ruled out or rolled back.
    let restored = true
    let rolledBack = false
    try {
      for (; index >= 0; index--) {
        const { before, after } = writes[index]!
        const saved = await read(after)
        if (isDeepStrictEqual(saved, before)) continue
        if (!before || !isDeepStrictEqual(saved, after)) {
          restored = false
          break
        }
        rolledBack = true
        await write(before).catch(async rollbackError => {
          if (!isDeepStrictEqual(await read(before), before)) throw rollbackError
        })
      }
    } catch (rollbackError) {
      await onUncertain?.()
      throw rollbackError
    }
    if (!restored || rolledBack) await onUncertain?.()
    throw error
  }
}

export function commitPreparedWrites(params: {
  storage: MissionStorageAdapter
  projectToken: string
  retired: Map<MissionDocV3, MissionDocV3>
  changes: MissionWrite[]
  sampleExact: (key: string) => Promise<Schema.Json | undefined>
  policy?: "confirm" | "retry"
  onUncertain?: () => Promise<void>
}) {
  const { storage, projectToken, retired, changes, sampleExact, policy, onUncertain } = params
  const writes: MissionWrite[] = []
  for (const [before, after] of retired) {
    writes.push({ before, after })
    // The former owner may itself be moved or have its tree links edited.
    const edit = changes.find(change => change.after.id === before.id)
    if (!edit) continue
    const workerOrder = { ...edit.after.workerOrder }
    for (const [id, order] of Object.entries(after.workerOrder ?? {})) {
      if (typeof order === "object" && order !== before.workerOrder?.[id] && typeof reportOrder(before, id) === "number") workerOrder[id] = order
    }
    edit.before = after
    edit.after = { ...edit.after, workerOrder }
  }
  for (const { before, after } of changes) {
    if (before && (before.parentID !== after.parentID || (!awaitingOpening(before) && awaitingOpening(after)) || (before.status !== after.status
      && (after.status === "paused" || after.status === "stopped")))) invalidateWakePaths(projectToken, after.id)
  }
  const batch = [...writes, ...changes]
  const commit = commitMissionWrites(storage, projectToken, batch, policy ?? (retired.size ? "confirm" : undefined), onUncertain)
  // The opening gate may already have been lifted despite losing the
  // write reply and both verification reads. Confirm only the entire
  // proposed revision under the project lock, before publishing its wakes.
  const [change] = batch
  if (!policy || batch.length !== 1 || !change?.before || awaitingOpening(change.after)) return commit
  const opening = awaitingOpening(change.before)
  if (!opening || (policy === "confirm" && change.after.reportedRunID !== opening.runID)) return commit
  return commit.catch(async error => {
    const stored = await sampleExact(missionDocKey(projectToken, change.after.id)).catch(() => undefined)
    if (!isDeepStrictEqual(stored, change.after)) throw error
  })
}
