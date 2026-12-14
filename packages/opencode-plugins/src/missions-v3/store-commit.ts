import { isDeepStrictEqual } from "node:util"
import type { Schema } from "effect"
import { missionDocKey, type MissionDocV3 } from "./schema"
import type { MissionStorageAdapter } from "./store"

export type MissionWrite = { before?: MissionDocV3; after: MissionDocV3 }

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
      await write(before)
    }
    throw error
  }
}
