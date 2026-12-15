import { isDeepStrictEqual } from "node:util"
import type { Schema } from "effect"
import {
  applyTerminalLink, missionDocKey, terminalPass, terminalSummaryDrift,
  type MissionDocV3, type MissionSubMissionNodeV3,
} from "./schema"
import type { MissionStorageAdapter } from "./store"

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
) {
  const key = (doc: MissionDocV3) => missionDocKey(projectToken, doc.id)
  const write = (doc: MissionDocV3) => storage.set(key(doc), doc as unknown as Schema.Json)
  const read = (doc: MissionDocV3) => storage.get(key(doc)).catch(() => storage.get(key(doc)))
  let index = 0
  try {
    for (; index < writes.length; index++) {
      const { before, after } = writes[index]!
      try {
        await write(after)
      } catch (error) {
        if (!policy) throw error
        const saved = await read(after)
        if (isDeepStrictEqual(saved, after) && (policy === "retry" || index === writes.length - 1)) continue
        if (policy !== "retry" || !isDeepStrictEqual(saved, before)) throw error
        await write(after).catch(async retryError => {
          if (!isDeepStrictEqual(await read(after), after)) throw retryError
        })
      }
    }
  } catch (error) {
    if (writes.length === 1) throw error
    // A rejected set may have landed. Never revive former authority unless
    // the successor's publication has been ruled out or rolled back.
    for (; index >= 0; index--) {
      const { before, after } = writes[index]!
      const saved = await read(after)
      if (isDeepStrictEqual(saved, before)) continue
      if (!before || !isDeepStrictEqual(saved, after)) break
      await write(before).catch(async rollbackError => {
        if (!isDeepStrictEqual(await read(before), before)) throw rollbackError
      })
    }
    throw error
  }
}
