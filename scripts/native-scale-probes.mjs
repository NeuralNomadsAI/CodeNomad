import assert from "node:assert/strict"
import { locationKey } from "./native-scale-events.mjs"

export function distribution(values) {
  const sorted = [...values].sort((a, b) => a - b)
  const at = p => sorted.length ? Math.round(sorted[Math.ceil(sorted.length * p) - 1] * 10) / 10 : null
  return { count: values.length, p50: at(0.5), p95: at(0.95), max: at(1) }
}

export function activeStageSummary(waves) {
  const rows = waves.flatMap(({ before, after }) => {
    assert(after.startsWith(before), "Active stage trace was truncated during measurement")
    return [...after.slice(before.length).matchAll(/active-page step=([\w-]+) elapsed-ms=(\d+)/g)]
  })
  const stages = Map.groupBy(rows, row => row[1])
  return Object.fromEntries([...stages].map(([stage, rows]) => [stage, distribution(rows.map(row => Number(row[2])))]))
}

export function measurement(report) {
  const started = performance.now()
  const routes = new Map()
  const elapsed = () => Math.round(performance.now() - started)
  const fail = (name, detail) => report.failures.push({ atMs: elapsed(), name, ...detail })
  return {
    elapsed, fail,
    record(name, status, ms, phase, inFlight) {
      report.samples.push({ name, phase, status, ms, inFlight })
      if (phase === "warmup") return
      if (!routes.has(name)) routes.set(name, new Map())
      const groups = routes.get(name)
      if (!groups.has(inFlight)) groups.set(inFlight, { statuses: {}, ms: [], okMs: [] })
      const row = groups.get(inFlight)
      row.statuses[status] = (row.statuses[status] ?? 0) + 1
      row.ms.push(ms)
      if (typeof status === "number" && status >= 200 && status < 300) row.okMs.push(ms)
    },
    summary: () => Object.fromEntries([...routes].sort().map(([name, groups]) =>
      [name, Object.fromEntries([...groups].map(([inFlight, row]) =>
        [inFlight, { statuses: row.statuses, ms: distribution(row.ms), okMs: distribution(row.okMs) }]))])),
  }
}

export function assertCursor(cursor) {
  assert(typeof cursor === "string" && cursor.length > 0, "Expected a continuation cursor")
}

export function shellSucceeded({ command, token }, shell, output = shell?.output) {
  return shell?.command === command && shell.status === "exited" && shell.exit === 0 &&
    typeof output?.output === "string" && output.output.trim() === token
}

export function assertWorktreeInventory(value, expected) {
  assert.equal(value?.isGitRepo, true, "Expected a Git worktree inventory")
  assert.equal(value.worktrees?.length, expected.size, "Expected the seeded worktree entries")
  assert(Array.isArray(value.worktrees) && value.worktrees.every(tree => typeof tree?.slug === "string" && tree.slug),
    "Expected valid worktree entries")
  assert.deepEqual(new Map(value.worktrees.map(tree => [tree.branch, locationKey({ directory: tree.registeredDirectory })])),
    expected, "Worktree inventory omitted a seeded checkout")
}

export function assertWebSearchSettings(value, directory) {
  assert.equal(locationKey(value?.location), locationKey({ directory }), "Unexpected web search settings Location")
  assert(Array.isArray(value.scopes) &&
    value.scopes.every(entry => ["global", "project"].includes(entry?.scope) && typeof entry.path === "string"),
    "Expected web search settings scopes")
}

export async function readPages(read, name, route, filters, { expected = [], linkedDirectory, stillExpected = () => true } = {}) {
  const active = filters.paginated === 1
  const pageLimit = active ? 16 : 20
  const remaining = new Set(expected)
  const seen = new Set()
  const verified = new Set()
  let params = filters, peak = 0, completePages = 0, partialPages = 0, complete = false, capped = false
  const missing = () => [...remaining].filter(stillExpected)
  while (params) {
    let cursor, pageVerified
    const page = await read(seen.size ? `${name}/next` : name, `${route}?${new URLSearchParams(params)}`, {
      validate: page => {
        let ids
        if (active) {
          assert(page.data && typeof page.data === "object" && !Array.isArray(page.data), "Expected an active session map")
          assert.equal(page.paginated, true, "Expected paginated active sessions")
          ids = Object.keys(page.data)
          cursor = page.nextCursor
          partialPages += Number(page.incomplete === true)
          completePages += Number(page.incomplete !== true)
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
        if (active) pageVerified = ids.filter(id => remaining.has(id) && stillExpected(id))
        for (const id of ids) remaining.delete(id)
        if (cursor != null || (!active && !seen.size && expected.filter(stillExpected).length > filters.limit)) {
          assertCursor(cursor)
          assert(!seen.has(cursor), "Continuation cursor repeated")
        } else {
          const absent = missing()
          if (!active) assert.equal(absent.length, 0,
            `Session traversal omitted expected roots (${absent.length}/${expected.length})`)
          complete = partialPages === 0 && absent.length === 0
        }
      },
    })
    if (!page) break
    for (const id of pageVerified ?? []) verified.add(id)
    if (!cursor) break
    seen.add(cursor)
    if (seen.size >= pageLimit) {
      capped = true
      break
    }
    params = active ? { paginated: 1, after: cursor } : { limit: filters.limit, cursor }
  }
  return { peak, completePages, partialPages, missing: missing(), complete, capped, verified: [...verified] }
}

export function activeRootCoverage(expected, result, movers) {
  const missing = new Set(result.missing)
  const verified = new Set(result.verified)
  const coverage = { stationary: { seen: [], missing: [] }, movers: { seen: [], missing: [] } }
  for (const id of expected) {
    const group = movers.has(id) ? coverage.movers : coverage.stationary
    if (missing.has(id)) group.missing.push(id)
    if (verified.has(id)) group.seen.push(id)
  }
  return coverage
}
