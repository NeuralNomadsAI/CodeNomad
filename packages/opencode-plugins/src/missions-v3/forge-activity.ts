import { forgeActivityPage, forgeActivityPath, type ForgeActivityCondition } from "../forge/activity"
import type { ForgeTransport } from "../forge/transport"
import { stableToken, type MissionEventCheckpointV3 } from "./schema"

const MAX_PAGES = 4
export const FORGE_PAGE_SIZE = 25

export interface ForgeFeed {
  readonly endpoint: string
  readonly author?: string
  readonly excludePullRequests?: boolean
}

function hasNextPage(headers: Map<string, string>, count: number, size: number) {
  const next = headers.get("x-next-page"), link = headers.get("link")
  if (next !== undefined) return !!next
  if (link !== undefined) return /rel="?next"?/.test(link)
  const total = headers.get("x-total") ?? headers.get("x-total-count")
  if (total === undefined) return size === FORGE_PAGE_SIZE
  if (!/^\d+$/.test(total) || !Number.isSafeInteger(Number(total))) throw new Error("Invalid forge activity total")
  return count < Number(total)
}

/** Fill a window of matches, not raw rows. The previous head bounds new work even in a long, sparse feed. */
async function readFeed(transport: ForgeTransport, feed: ForgeFeed, signal: AbortSignal, previousHead?: string) {
  const matches: { token: string; stamp: string; page: number; number?: number }[] = []
  const firstPagePulls: typeof matches = []
  let head = "", count = 0, covered = previousHead === undefined, incomplete = false
  for (let page = 1; page <= MAX_PAGES; page++) {
    signal.throwIfAborted()
    const response = await transport.request(`${feed.endpoint}&page=${page}`, signal)
    if (response.status !== 200) throw new Error(`Forge activity request failed (${response.status})`)
    const rows = JSON.parse(response.body)
    if (!Array.isArray(rows) || rows.length > FORGE_PAGE_SIZE) throw new Error("Invalid forge activity page")
    count += rows.length
    for (const row of rows) {
      if (!row || typeof row !== "object") continue
      const id = String(row.id ?? row.iid ?? row.number ?? row.tag_name ?? "")
      if (!id) continue
      const key = stableToken(id)
      head ||= key
      if (key === previousHead) covered = true
      const login = row.user?.login ?? row.author?.login ?? row.author?.username
      if (feed.author && String(login ?? "").toLowerCase() !== feed.author) continue
      const stamp = String(row.updated_at ?? row.created_at ?? row.published_at ?? "")
      const match = { token: `${id}@${stamp}`, stamp, page, number: row.number }
      if (feed.excludePullRequests && row.pull_request != null) {
        if (page === 1) firstPagePulls.push(match)
        continue
      }
      matches.push(match)
      if (matches.length === FORGE_PAGE_SIZE) break
    }
    if (matches.length === FORGE_PAGE_SIZE || !hasNextPage(response.headers, count, rows.length)) break
    if (!rows.length) throw new Error("Forge activity window incomplete")
    if (page === MAX_PAGES && !covered) incomplete = true
  }
  return { matches, head, firstPagePulls, incomplete }
}

function changedOnUpgrade(results: Awaited<ReturnType<typeof readFeed>>[], previous: MissionEventCheckpointV3) {
  // The repository fingerprint covered the mixed /issues page, before splitting out /pulls.
  const first = results[0]!.matches.filter(row => row.page === 1)
  const pulls = previous.kind === "repository-activity" ? results[0]!.firstPagePulls : []
  const original = [...first, ...pulls]
  const fingerprint = (rows: typeof first) => stableToken(JSON.stringify(rows.map(row => row.token).sort()), 64)
  const eligible = results.length > 1 ? original : first
  const samePage = fingerprint(original) === previous.fingerprint
  const onlyExcludedPullsAdded = results.length === 1 && pulls.length > 0 && fingerprint(first) === previous.fingerprint
  if (!samePage && !onlyExcludedPullsAdded) {
    // The fingerprint can distinguish events within the checkpoint second only on this page.
    const checkpointSecond = Math.floor(previous.updatedAt / 1000) * 1000
    if (eligible.some(row => {
      const stamp = Date.parse(row.stamp)
      return stamp > previous.updatedAt || stamp === checkpointSecond
    })) return true
  }

  // /issues and /pulls share PR numbers but use different database IDs.
  return results.some(({ matches }, index) => matches.some(row => {
    if (index === 0 && row.page === 1) return false
    if (samePage && index === 1 && row.number != null
      && pulls.some(pr => pr.number === row.number && pr.stamp === row.stamp)) return false
    return Date.parse(row.stamp) > previous.updatedAt
  }))
}

/** Unrelated rows can push matches off the page. Only a new or updated match wakes the schedule. */
export async function readForgeSnapshot(
  transport: ForgeTransport, feeds: ForgeFeed[], previous: MissionEventCheckpointV3 | undefined, signal: AbortSignal,
) {
  const old = previous?.data
  const snapshot = old && typeof old === "object" && "heads" in old && Array.isArray(old.heads)
    ? { heads: old.heads, versions: old.versions } : undefined
  const filtered = feeds.some(feed => feed.author || feed.excludePullRequests)
  const limit = feeds.length * FORGE_PAGE_SIZE
  const priorVersions = snapshot?.versions ?? old
  const seen = Array.isArray(priorVersions)
    ? priorVersions.slice(0, limit).filter((value): value is string => typeof value === "string" && value.length === 24)
    : undefined
  const tokens: string[] = [], heads: string[] = []
  const results = []
  for (const [index, feed] of feeds.entries()) {
    const prior = snapshot?.heads[index]
    const result = await readFeed(transport, feed, signal, typeof prior === "string" ? prior : undefined)
    heads.push(result.head)
    results.push(result)
    // Issues and merge requests can have identical IDs and timestamps on GitLab.
    const feedTokens = result.matches.map(({ token }) => feeds.length === 1 ? token : `${index}:${token}`)
    // A missed head leaves the feed unread unless this window proves a new match.
    if (result.incomplete && (!seen || feedTokens.every(token => seen.includes(stableToken(token))))) {
      throw new Error("Forge activity window incomplete")
    }
    tokens.push(...feedTokens)
  }
  tokens.sort()
  if (!filtered) return { tokens }
  const versions = tokens.map(token => stableToken(token))
  return {
    tokens,
    data: { heads, versions: [...new Set([...versions, ...(seen ?? [])])].slice(0, limit) },
    changed: snapshot && seen
      ? versions.some(version => !seen.includes(version))
      : !!previous && changedOnUpgrade(results, previous),
  }
}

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
