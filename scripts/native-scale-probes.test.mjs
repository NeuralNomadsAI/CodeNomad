import assert from "node:assert/strict"
import path from "node:path"
import test from "node:test"
import { locationKey } from "./native-scale-events.mjs"
import { readPages } from "./native-scale-probes.mjs"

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
  assert.deepEqual(result, { peak: 1, partialPages: 0, missing: [], complete: true })
  assert.deepEqual(fixture.routes, ["/active?paginated=1", "/active?paginated=1&after=continue"])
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
