import assert from "node:assert/strict"
import path from "node:path"
import test from "node:test"
import { compareEvents, locationKey, observeRetry, sessionLocations, streamWindows } from "./native-scale-events.mjs"

const root = path.resolve("fixture-root")
const directory = locationKey({ directory: root })
const locations = new Set([directory])
const events = rows => new Map(rows.map(([id, seq, at, fields]) =>
  [id, { id, seq, at, created: at - 1, sessionID: "one", aggregate: "one", directory, ...fields }]))
const ids = rows => rows.map(row => row.id)

test("event loss needs a later delivery on the same lane during verified stream overlap", () => {
  const native = { stream: streamWindows(), events: events([
    ["before", 1, 21, { created: 19 }],
    ["skip", 2, 22],
    ["delivery", 3, 23],
    ["closed-tail", 4, 25],
    ["during-gap", 5, 37],
    ["late-delivery", 6, 43],
    ["new-delivery", 7, 45],
    ["open-tail", 8, 48],
    ["other-lane", 9, 52, { sessionID: "two" }],
    ["foreign", 10, 54, { directory: locationKey({ directory: path.join(root, "unowned") }) }],
    ["unknown-location", 11, 55, { directory: undefined }],
    ["after-cutoff", 12, 72],
  ]) }
  native.stream.start(10)
  native.stream.end(70, "native closed")
  const subscriber = { stream: streamWindows(), events: events([
    ["delivery", 3, 24, { times: [24, 26] }],
    ["late-delivery", 6, 63, { times: [63] }],
    ["new-delivery", 7, 50, { times: [50] }],
  ]) }
  subscriber.stream.start(20)
  subscriber.stream.end(30, "relay dropped")
  subscriber.stream.start(40)
  subscriber.stream.end(60, "relay dropped again")
  subscriber.stream.start(65)
  const result = compareEvents(native, subscriber, locations, 68, 70)
  assert.equal(result.compared, 3)
  assert.deepEqual(ids(result.missing), ["skip"])
  assert.deepEqual(ids(result.gaps).sort(), ["before", "closed-tail", "during-gap", "late-delivery", "open-tail", "other-lane"])
  assert.deepEqual(result.unresolved, [])
  assert.equal(result.ineligible, 2)
  assert.deepEqual(ids(result.duplicates), ["delivery"])
  assert.equal(result.streamGaps.length, 2)
  assert.equal(result.inconclusive, true)
})

test("an undrained lane is not a miss, and internal workspace selectors are excluded", () => {
  const native = { stream: streamWindows(), events: events([["tail", 1, 30]]) }
  const subscriber = { stream: streamWindows(), events: new Map() }
  native.stream.start(10)
  subscriber.stream.start(20)
  const result = compareEvents(native, subscriber, locations, 40, 100)
  assert.deepEqual(result.missing, [])
  assert.deepEqual(ids(result.unresolved), ["tail"])
  assert.equal(result.inconclusive, true)
  assert.equal(locationKey({ directory: root, workspaceID: "foreign" }), undefined)
})

test("setup deliveries cannot verify workload lanes, and each required lane needs a delivery", () => {
  const native = { stream: streamWindows(), events: events([
    ["setup", 1, 21, { sessionID: "two" }],
    ["work", 2, 31],
  ]) }
  const subscriber = { stream: streamWindows(), events: events([
    ["setup", 1, 22, { times: [22] }],
    ["work", 2, 32, { times: [32] }],
  ]) }
  native.stream.start(10)
  subscriber.stream.start(10)
  const result = compareEvents(native, subscriber, locations, 40, 100, { workloadStart: 25, sessions: ["one", "two"] })
  assert.equal(result.matched, 1)
  assert.deepEqual(result.unverifiedSessions, ["two"])
  assert.equal(result.inconclusive, true)
  assert.equal(compareEvents(native, subscriber, locations, 40, 100, {
    workloadStart: 25, sessions: ["one"],
  }).inconclusive, false)
})

test("native retries remain pending until execution resumes or terminates", () => {
  const retrying = new Set()
  const emit = (type, sessionID, finish) => observeRetry(retrying, { type, data: { sessionID, finish } })
  emit("session.retry.scheduled", "one")
  emit("session.retry.scheduled", "two")
  emit("session.step.ended", "one", "error")
  assert.deepEqual([...retrying], ["one", "two"])
  emit("session.step.first-token", "one")
  assert.deepEqual([...retrying], ["two"])
  emit("session.execution.interrupted", "two")
  assert.equal(retrying.size, 0)
})

test("locationless execution events use the known session placement without overriding foreign selectors", () => {
  const index = sessionLocations()
  const location = { directory: root }
  const linked = { directory: path.join(root, "linked") }
  index.remember("root", location)
  const active = { type: "session.execution.started", data: { sessionID: "root" } }
  assert.equal(index.eventDirectory(active), directory)
  assert.equal(index.eventDirectory({ ...active, location: { ...location, workspaceID: "foreign" } }), undefined)
  index.eventDirectory({ type: "session.moved", location, data: { sessionID: "root", location: linked } })
  const native = { stream: streamWindows(), events: events([
    ["terminal", 1, 21, { sessionID: "root", directory: index.eventDirectory({
      type: "session.execution.succeeded", data: { sessionID: "root" },
    }) }],
  ]) }
  const subscriber = { stream: streamWindows(), events: events([["terminal", 1, 22, { times: [22] }]]) }
  native.stream.start(10)
  subscriber.stream.start(10)
  const result = compareEvents(native, subscriber, new Set([locationKey(linked)]), 40, 100, { sessions: ["root"] })
  assert.equal(result.matched, 1)
  assert.equal(result.ineligible, 0)
  assert.equal(result.inconclusive, false)
})
