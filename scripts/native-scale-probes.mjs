import assert from "node:assert/strict"
import { locationKey } from "./native-scale-events.mjs"

export function assertCursor(cursor) {
  assert(typeof cursor === "string" && cursor.length > 0, "Expected a continuation cursor")
}

export async function readPages(read, name, route, filters, { expected = [], linkedDirectory } = {}) {
  const active = filters.paginated === 1
  const remaining = new Set(expected)
  const seen = new Set()
  let params = filters, peak = 0, partialPages = 0, complete = false
  while (params) {
    let cursor
    const page = await read(seen.size ? `${name}/next` : name, `${route}?${new URLSearchParams(params)}`, {
      validate: page => {
        let ids
        if (active) {
          assert(page.data && typeof page.data === "object" && !Array.isArray(page.data), "Expected an active session map")
          assert.equal(page.paginated, true, "Expected paginated active sessions")
          ids = Object.keys(page.data)
          cursor = page.nextCursor
          partialPages += Number(page.incomplete === true)
        } else {
          assert(Array.isArray(page.data) && page.data.length <= filters.limit &&
            page.data.every(row => typeof row?.id === "string"), "Expected bounded session rows")
          if (linkedDirectory) {
            assert(page.data.every(row => row.parentID == null && locationKey(row.location) === linkedDirectory),
              "Linked session page must contain only roots at the requested Location")
          }
          assert(page.cursor && typeof page.cursor === "object" && !Array.isArray(page.cursor), "Expected a session list cursor envelope")
          ids = page.data.map(row => row.id)
          cursor = page.cursor.next
        }
        peak = Math.max(peak, ids.length)
        for (const id of ids) remaining.delete(id)
        if (cursor != null || (!active && !seen.size && expected.length > filters.limit)) {
          assertCursor(cursor)
          assert(!seen.has(cursor) && seen.size < 20, "Continuation repeated or exceeded 20 pages")
        } else {
          assert.equal(remaining.size, 0,
            `${active ? "Active traversal omitted busy workload roots" : "Session traversal omitted expected roots"} (${remaining.size}/${expected.length})`)
          complete = true
        }
      },
    })
    if (!page || !cursor) break
    seen.add(cursor)
    params = active ? { paginated: 1, after: cursor } : { limit: filters.limit, cursor }
  }
  return { peak, partialPages, missing: [...remaining], complete }
}
