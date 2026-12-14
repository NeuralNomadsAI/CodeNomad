import assert from "node:assert/strict"
import { EventEmitter } from "node:events"
import test from "node:test"
import { setTimeout as delay } from "node:timers/promises"
import {
  assertRevisionConflict, finishMissionProbe, goalResumed, readGoal, startMissionDaemon, waitForResume,
} from "./native-mission-probes.mjs"

test("a stale write must fail with a declared Mission revision conflict", () => {
  const body = { _tag: "RpcError", type: "mission.error", message: "stale", data: { code: "conflict" } }
  assertRevisionConflict({ status: 400, body })
  for (const response of [
    { status: 400, body: { ...body, data: { code: "internal" } } },
    { status: 400, body: { ...body, type: "rpc.unavailable" } },
    { status: 500, body: { _tag: "RpcInternalError", type: "rpc.internal" } },
    { status: 200, body: { output: {} } },
  ]) assert.throws(() => assertRevisionConflict(response), assert.AssertionError)
})

test("resume requires the same goal active or complete on a new daemon boot", () => {
  const before = { id: "goal", status: "active", boot: "first" }
  const resumed = { ...before, boot: "second" }
  assert.ok(goalResumed(before, resumed))
  assert.ok(goalResumed(before, { ...resumed, status: "complete" }))
  for (const after of [
    { id: "goal", status: "paused" },
    { ...resumed, status: "paused" },
    { ...resumed, id: "replacement" },
    { ...resumed, boot: undefined },
    { ...resumed, boot: "" },
    before, null,
  ]) assert.equal(goalResumed(before, after), false, JSON.stringify(after))
  assert.equal(goalResumed({ ...before, boot: undefined }, resumed), false)
})

test("final shutdown failure fails a successful probe and preserves a prior failure", async () => {
  const shutdown = new Error("supervisor failed")
  const probe = new Error("probe failed")
  const daemon = { stop: async () => { throw shutdown } }
  await assert.rejects(finishMissionProbe(daemon), error => error === shutdown)
  await assert.rejects(finishMissionProbe(daemon, probe), error =>
    error instanceof AggregateError && error.errors[0] === probe && error.errors[1] === shutdown)
})

test("a goal RPC retry cannot turn a timed-out resume into success", async () => {
  let calls = 0
  const before = { id: "goal", status: "active", boot: "first" }
  const client = { rpc: { call: async () => {
    if (++calls === 1) throw { _tag: "RpcError", type: "rpc.unavailable" }
    return { output: { ...before, boot: "second" } }
  } } }
  const daemon = { getGoal: readGoal.bind(null, client, "fixture") }
  await assert.rejects(waitForResume(daemon, "session", before, 20), /resume/)
  assert.equal(calls, 1)
})

test("the resume deadline also cancels an in-flight goal read", async () => {
  let cancelled = false
  const client = { rpc: { call: async (_, { signal }) => {
    try { await delay(500, undefined, { signal }) }
    finally { cancelled = signal.aborted }
  } } }
  const daemon = { getGoal: readGoal.bind(null, client, "fixture") }
  await assert.rejects(waitForResume(daemon, "session", { id: "goal" }, 20), /resume/)
  assert.ok(cancelled)
})

for (const announced of [false, true]) {
  test(`startup waits for child shutdown on ${announced ? "registration" : "listening"} timeout`, async () => {
    let closed = false
    const child = Object.assign(new EventEmitter(), {
      pid: 123, exitCode: null, signalCode: null,
      stdout: { on: (_, receive) => { if (announced) receive("server listening on http://127.0.0.1:1234\n") } },
      stderr: new EventEmitter(),
      kill: () => setImmediate(() => { closed = true; child.emit("close") }),
    })
    await assert.rejects(startMissionDaemon({
      label: "probe", env: { XDG_STATE_HOME: "synthetic" }, spawn: () => child, timeoutMs: 0,
    }), announced ? /probe did not register/ : /probe failed/)
    assert.ok(closed, "the failed startup still owns the child until close")
  })
}
