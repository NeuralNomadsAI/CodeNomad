import assert from "node:assert/strict"
import path from "node:path"
import test from "node:test"
import { locationKey } from "./native-scale-events.mjs"
import { activeRootCoverage, activeStageSummary, assertWebSearchSettings, assertWorktreeInventory, measurement, readPages, shellSucceeded } from "./native-scale-probes.mjs"

test("active stage p95 uses only the measured interval of each wave", () => {
  const step = ms => `route-trace active-page step=catalogue elapsed-ms=${ms}\n`
  const first = { before: step(3000), after: step(3000) + step(10) }
  const before = first.after + step(2000)
  const summary = activeStageSummary([first, { before, after: before + step(20) }])
  assert.deepEqual(summary.catalogue, { count: 2, p50: 10, p95: 20, max: 20 })
  assert.throws(() => activeStageSummary([{ before, after: step(20) }]), /truncated/)
})

test("slow warmups stay in the trace but never enter active workload percentiles", () => {
  const report = { samples: [] }
  const metrics = measurement(report)
  for (let wave = 0; wave < 2; wave++) {
    metrics.record("session/active", 200, 3000, "warmup", 20)
    for (const ms of [10, 20, 30, 40]) metrics.record("session/active", 200, ms, "workload", 20)
  }
  assert.equal(report.samples.length, 10)
  const group = metrics.summary()["session/active"][20]
  assert.equal(group.ms.p95, 40)
  assert.equal(group.okMs.p95, 40)
  assert.equal(group.statuses[200], 8)
})

function fixturePages(...pages) {
  const errors = [], routes = []
  return {
    errors, routes,
    async read(_name, route, { validate }) {
      routes.push(route)
      const page = pages.shift()
      assert(page, "Unexpected probe request")
      try { validate(page); return page }
      catch (error) { errors.push(error.message) }
    },
  }
}

test("an empty active response fails when every root is known busy", async () => {
  const fixture = fixturePages({ data: {}, paginated: true })
  const result = await readPages(fixture.read, "active", "/active", { paginated: 1 }, { expected: ["ses_a", "ses_b"] })
  assert.deepEqual(result.missing, ["ses_a", "ses_b"])
  assert.equal(result.complete, false)
  assert.equal(result.completePages, 1, "Track the raw page flag separately from ID coverage")
})

test("active membership is checked across continuations without unioning the peak", async () => {
  const fixture = fixturePages(
    { data: { ses_a: {} }, paginated: true, nextCursor: "continue" },
    { data: { ses_b: {} }, paginated: true },
  )
  const result = await readPages(fixture.read, "active", "/active", { paginated: 1 }, { expected: ["ses_a", "ses_b"] })
  assert.deepEqual(result, { peak: 1, completePages: 2, partialPages: 0, missing: [], complete: true, capped: false,
    verified: ["ses_a", "ses_b"] })
  assert.deepEqual(fixture.routes, ["/active?paginated=1", "/active?paginated=1&after=continue"])
})

test("per-sample active coverage distinguishes missing movers from correctly counted stationary roots", async () => {
  const fixture = fixturePages({ data: { ses_stationary: {}, ses_unexpected: {} }, paginated: true })
  const expected = ["ses_stationary", "ses_mover"]
  const result = await readPages(fixture.read, "active", "/active", { paginated: 1 }, { expected })
  assert.equal(result.peak, 2)
  assert.equal(result.complete, false)
  assert.deepEqual(activeRootCoverage(expected, result, new Set(["ses_mover"])), {
    stationary: { seen: ["ses_stationary"], missing: [] },
    movers: { seen: [], missing: ["ses_mover"] },
  })
})

test("an empty active response after the root settles contributes no busy coverage", async () => {
  const fixture = fixturePages({ data: {}, paginated: true })
  const result = await readPages(fixture.read, "active", "/active", { paginated: 1 }, {
    expected: ["ses_a"], stillExpected: () => false,
  })
  assert.equal(result.complete, true, "the response is a valid idle traversal")
  assert.deepEqual(result.verified, [], "there is no positive evidence of a busy root")
})

test("active traversal stays incomplete after a partial page and stops at Rune's 16-page limit", async () => {
  const partial = fixturePages(
    { data: { ses_a: {} }, paginated: true, incomplete: true, nextCursor: "continue" },
    { data: { ses_b: {} }, paginated: true },
  )
  const incomplete = await readPages(partial.read, "active", "/active", { paginated: 1 }, { expected: ["ses_a", "ses_b"] })
  assert.equal(incomplete.complete, false)
  assert.equal(incomplete.partialPages, 1)
  assert.deepEqual(incomplete.missing, [])
  const long = fixturePages(...Array.from({ length: 17 }, (_, index) => ({
    data: { ses_a: {} }, paginated: true, nextCursor: `page-${index + 2}`,
  })))
  const capped = await readPages(long.read, "active", "/active", { paginated: 1 }, { expected: ["ses_a"] })
  assert.equal(long.routes.length, 16)
  assert.equal(capped.complete, false)
  assert.equal(capped.capped, true)
})

test("linked listing rejects a missing continuation and requires seeded roots on later pages", async () => {
  const location = { directory: path.resolve("linked") }
  const options = { expected: ["ses_canary", "ses_root"], linkedDirectory: locationKey(location) }
  const first = { data: [{ id: "ses_canary", location }], cursor: {} }
  const missingCursor = fixturePages(first)
  await readPages(missingCursor.read, "linked", "/sessions", { limit: 1 }, options)
  assert.match(missingCursor.errors[0], /continuation cursor/)
  const missingRoot = fixturePages(
    { ...first, cursor: { next: "next" } },
    { data: [], cursor: {} },
  )
  const result = await readPages(missingRoot.read, "linked", "/sessions", { limit: 1 }, options)
  assert.deepEqual(result.missing, ["ses_root"])
  assert.match(missingRoot.errors[0], /omitted expected roots/)
})

test("a capped session list exposes seeded roots it did not reach", async () => {
  const fixture = fixturePages(...Array.from({ length: 21 }, (_, index) => ({
    data: [{ id: `ses_other_${index}` }], cursor: { next: `page-${index + 2}` },
  })))
  const result = await readPages(fixture.read, "list", "/sessions", { limit: 1 }, { expected: ["ses_root"] })
  assert.equal(fixture.routes.length, 20)
  assert.equal(result.capped, true)
  assert.deepEqual(result.missing, ["ses_root"])
})

test("inventory and web search responses must contain the seeded checkouts and settings shape", () => {
  const directory = path.resolve("root")
  const linked = path.resolve("linked")
  const expected = new Map([
    ["main", locationKey({ directory })],
    ["load-a", locationKey({ directory: linked })],
  ])
  const root = { slug: "root", branch: "main", registeredDirectory: directory }
  const tree = { slug: "load-a", branch: "load-a", registeredDirectory: linked }
  assert.doesNotThrow(() => assertWorktreeInventory({ isGitRepo: true, worktrees: [root, tree] }, expected))
  assert.throws(() => assertWorktreeInventory({}, expected), /worktree inventory/)
  assert.throws(() => assertWorktreeInventory({ isGitRepo: true, worktrees: [root, root] }, expected), /seeded checkout/)
  assert.doesNotThrow(() => assertWebSearchSettings({ location: { directory }, scopes: [] }, directory))
  assert.throws(() => assertWebSearchSettings({}, directory), /Location/)
  assert.throws(() => assertWebSearchSettings({ location: { directory } }, directory), /settings scopes/)
})

test("a lost shell acknowledgement can be reconciled only from the exact successful command", () => {
  const attempt = { command: "echo scale-1-marker", token: "scale-1-marker", acknowledgementError: "fetch failed" }
  const shell = { command: attempt.command, status: "exited", exit: 0 }
  const output = { output: "scale-1-marker\r\n" }
  assert.equal(shellSucceeded(attempt, shell, output), true, "native terminal event")
  assert.equal(shellSucceeded(attempt, { ...shell, output }), true, "durable transcript")
  assert.equal(shellSucceeded(attempt, { ...shell, command: "echo scale-2-marker" }, output), false)
  assert.equal(shellSucceeded(attempt, { ...shell, exit: 1 }, output), false)
  assert.equal(shellSucceeded(attempt, shell, { output: "scale-1-marker-extra\n" }), false)
  assert.equal(shellSucceeded(attempt, undefined), false)
})
