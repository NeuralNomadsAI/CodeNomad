import { forgeActivityPage, forgeActivityPath, type ForgeActivityCondition } from "../forge/activity"
import type { ForgeTransport } from "../forge/transport"
import type { MissionEventCheckpointV3 } from "./schema"

const MAX_PAGES = 4

/** Advance a bounded event cursor. Edits to old issues or pull requests are not new events. */
export async function readForgeEvents(
  transport: ForgeTransport, condition: ForgeActivityCondition,
  previous: MissionEventCheckpointV3 | undefined, signal: AbortSignal,
) {
  const data = previous?.data
  const old = data && typeof data === "object" && "at" in data && typeof data.at === "string"
    && "ids" in data && Array.isArray(data.ids) ? { at: data.at, ids: data.ids } : undefined
  if (previous && !old) throw new Error("Missing repository event cursor")

  const since = old ? new Date(Math.max(0, Date.parse(old.at) - 1000)).toISOString() : undefined
  const found = new Map<string, { at: string; matches: boolean }>()
  let at: string | undefined
  let last: string | undefined
  for (let page = 1; page <= MAX_PAGES; page++) {
    const response = await transport.request(forgeActivityPath(condition, page, since), signal)
    if (response.status !== 200) throw new Error(`Forge activity request failed (${response.status})`)
    at ??= new Date(Date.parse(response.headers.get("date") ?? "")).toISOString()
    if (old && at < old.at) throw new Error("Repository event clock moved backwards")

    const { rows, more, ordered } = forgeActivityPage(response, condition, found.size)
    for (const row of rows) {
      if (found.has(row.id) || ordered && last && row.orderAt > last) throw new Error("Repository event page changed")
      found.set(row.id, row)
      last = row.orderAt
    }
    if (!more || ordered && last && last < (old?.at ?? at)) break
    if (page === MAX_PAGES || rows.length === 0) throw new Error("Repository event window incomplete")
  }
  if (!at) throw new Error("Missing repository event clock")
  const ids = new Set(old?.at === at ? old.ids : [])
  let changed = 0
  for (const [id, row] of found) {
    if (!row.matches || row.at > at) continue
    if (old && (row.at > old.at || row.at === old.at && !old.ids.includes(id))) changed++
    if (row.at === at) ids.add(id)
  }
  return {
    fingerprint: at, data: { at, ids: [...ids] }, changed: changed > 0,
    summary: `${changed} new ${condition.event} events`,
  }
}
