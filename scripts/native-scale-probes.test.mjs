import assert from "node:assert/strict"
import path from "node:path"
import test from "node:test"
import { locationKey } from "./native-scale-events.mjs"
import { readPages, shellSucceeded } from "./native-scale-probes.mjs"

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
  assert.match(fixture.errors[0], /omitted busy workload roots \(2\/2\)/)
})

test("active membership is checked across continuations without unioning the peak", async () => {
  const fixture = fixturePages(
    { data: { ses_a: {} }, paginated: true, nextCursor: "continue" },
    { data: { ses_b: {} }, paginated: true },
  )
  const result = await readPages(fixture.read, "active", "/active", { paginated: 1 }, { expected: ["ses_a", "ses_b"] })
  assert.deepEqual(result, { peak: 1, partialPages: 0, missing: [], complete: true, capped: false })
  assert.deepEqual(fixture.routes, ["/active?paginated=1", "/active?paginated=1&after=continue"])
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
