import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { Automation } from "@opencode/schema/automation"
import type { Goal } from "@opencode/schema/goal"
import { ProjectID } from "@opencode/schema/project-id"
import { Session } from "@opencode/schema/session"
import { DateTime, Effect, type Schema } from "effect"
import { evaluateConditions, type EventEvaluatorDeps } from "./events"
import { migrateLegacyMissionsV2ToV3 } from "./migrate"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import { MissionNativeBridge } from "./runtime-helpers"
import {
  MISSION_MAX_NODES, MISSION_MAX_RUNS, missionMigratedKey, projectTokenFor, stableToken,
  type MissionDocV3, type MissionScheduleV3,
} from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, waitUntil, type MockHarness, type MockHarnessOptions } from "./test-harness"

const daily: MissionScheduleV3 = {
  id: "sch_daily", name: "Daily", kind: "mission", enabled: true,
  trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" },
}
const project = "prj_demo", directory = "/repo/demo", token = projectTokenFor(project, directory)
const id = "msn_saved", sid = "ses_saved"
const docKey = `codenomad-missions/documents-v1/project/${token}/missions/${id}`
const input = { title: "Check", objective: "Check", schedules: [daily] }

function storage(h: MockHarness) {
  const kv = h.ctx.storage
  return {
    get: (key: string) => Effect.runPromise(kv.get(key)),
    set: (key: string, value: Schema.Json) => Effect.runPromise(kv.set(key, value)),
    remove: (key: string) => Effect.runPromise(kv.remove(key)),
    scan: (options: { prefix: string; after?: string; limit?: number }) => Effect.runPromise(kv.scan(options)),
  }
}

async function fixture(options: MockHarnessOptions = {}) {
  const h = await createMockPluginHarness({ skipStartupReconcile: true, ...options })
  const store = new MissionStoreV3(storage(h), project, directory)
  const restart = () => new MissionRuntimeV3(h.ctx, store, { now: options.now }).reconcileStartup({ retryDelayMs: 0 })
  const tick = (m: MissionDocV3, scheduleID = daily.id, automationID?: string) =>
    h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID }, m.sessionID!, automationID)
  const finish = (m: MissionDocV3) => h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID!)
  return { h, store, restart, tick, finish }
}

describe("goal release in adopted conversations", () => {
  const manual = { id: "personal", objective: "My goal", status: "active", rounds: 1, maxRounds: 20, boot: "test", updatedAt: 1 } as const
  const adopt = (h: MockHarness, scheduled = false) => {
    h.sessions.set(sid, { id: sid, title: "Existing", projectID: project })
    return h.callRpc("create", { ...input, sessionID: sid, start: true, schedules: scheduled ? [daily] : [] })
  }

  for (const owner of ["pre-existing", "same text replacement", "Mission"]) {
    for (const action of ["report", "deferred report", "legacy receipt", "delete", "stop", "idle", "calendar restart"]) {
      it(`${action} releases only the issued goal (${owner})`, async () => {
        let unavailable = false, submit: (() => Promise<void>) | undefined
        const { h, store, restart, finish } = await fixture({
          failGoalRead: () => unavailable, beforeGoalRead: async () => { await submit?.() },
        })
        try {
          if (owner === "pre-existing") h.goals.set(sid, manual)
          const m = await adopt(h, action === "idle" || action === "calendar restart")
          const live = h.goals.get(sid)!
          assert.equal(live.id === manual.id, owner === "pre-existing")
          if (owner === "same text replacement") h.goals.set(sid, { ...live, id: manual.id })
          if (action === "idle") h.goals.set(sid, { ...h.goals.get(sid)!, status: "paused", reason: "refused", updatedAt: live.updatedAt + 100 })
          const before = structuredClone(h.goals.get(sid))
          if (action === "delete") {
            await h.callRpc("delete", { missionID: m.id, deleteSessions: false })
            assert.ok(h.sessions.has(sid))
          } else if (action === "stop") {
            await h.callRpc("control", { missionID: m.id, action })
          } else if (action === "idle") {
            await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
          } else if (action === "deferred report") {
            let during: string | undefined
            submit = async () => {
              submit = undefined
              await finish(m)
              during = (await store.get(m.id))?.status
            }
            await restart()
            assert.equal(during, "running")
          } else {
            unavailable = action !== "report"
            await finish(m)
            if (unavailable) {
              assert.deepEqual(h.goals.get(sid), before)
              unavailable = false
              if (action === "legacy receipt") await store.update(m.id, undefined, cur => ({
                ...cur, pendingGoalClear: { sessionID: sid, goalID: live.id },
              }))
              await restart()
            }
          }
          const saved = await store.get(m.id)
          assert.equal(saved?.pendingGoalClear, undefined)
          assert.equal(saved?.status, action === "delete" ? undefined : action === "stop" ? "stopped"
            : action === "idle" || action === "calendar restart" ? "idle" : "completed")
          assert.deepEqual(h.interruptedSessions, action === "stop" || action === "delete" ? [sid] : [])
          assert.equal(h.commands.filter(c => c.text === "clear").length, owner === "Mission" ? 1 : 0)
          assert.deepEqual(h.goals.get(sid), owner === "Mission" ? null : before)
        } finally { await h.dispose() }
      })
    }
  }

  for (const action of ["stop", "calendar restart"]) {
    it(`rechecks the goal after ${action} verifies the coordinator`, async () => {
      let replace: (() => void) | undefined
      const { h, store, restart, finish } = await fixture({ failStorageScan: () => { replace?.(); return false } })
      try {
        const m = await adopt(h, true)
        if (action === "stop") {
          replace = () => { replace = undefined; h.goals.set(sid, manual) }
          await h.callRpc("control", { missionID: m.id, action, expectedRevision: m.revision })
          assert.equal((await store.get(m.id))?.status, "stopped")
        } else {
          const goal = h.goals.get(sid)!
          h.goals.set(sid, null)
          await finish(m)
          h.goals.set(sid, goal)
          const check = store.assertCoordinator.bind(store)
          store.assertCoordinator = async (...args) => {
            const result = await check(...args)
            h.goals.set(sid, manual)
            return result
          }
          await restart()
        }
        assert.deepEqual(h.goals.get(sid), manual)
        assert.ok(!h.commands.some(c => c.text === "clear"))
      } finally { await h.dispose() }
    })
  }

  for (const proof of ["valid", "previous ID", "before dispatch", "missing dispatch", "missing digest"]) {
    it(`checks the unconfirmed goal dispatch at closure (${proof})`, async () => {
      let reads = 0
      const { h, store, finish } = await fixture({ failGoalRead: () => ++reads === 2 })
      try {
        h.goals.set(sid, { ...manual, status: "complete" })
        const m = await adopt(h)
        assert.ok(m.goal.armingAt && !m.goal.goalID)
        const goal = h.goals.get(sid)!
        if (proof === "previous ID") h.goals.set(sid, { ...goal, id: manual.id })
        if (proof === "before dispatch") h.goals.set(sid, { ...goal, updatedAt: m.goal.armingAt - 1 })
        if (proof.startsWith("missing")) await store.update(m.id, undefined, cur => ({
          ...cur, goal: { ...cur.goal!, [proof === "missing dispatch" ? "dispatchedAt" : "armingObjective"]: undefined },
        }))
        const before = h.goals.get(sid)
        await finish(m)
        assert.deepEqual(h.goals.get(sid), proof === "valid" ? null : before)
      } finally { await h.dispose() }
    })
  }

  for (const signal of ["read unavailable", "both reads unavailable", "late replacement event", "activation", "two activations"]) {
    it(`preserves a same-text replacement before closure (${signal})`, async () => {
      let reads = 0, launching = true, clock = 1_760_000_000_000
      const { h, store, finish } = await fixture({
        now: () => ++clock,
        failGoalRead: () => launching && !signal.includes("activation") && ++reads > 1 && (signal !== "read unavailable" || reads === 2),
      })
      try {
        const { command } = h.ctx.session
        if (signal.includes("activation")) Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
            : command(i).pipe(Effect.tap(() => Effect.promise(async () => {
              const issued = h.goals.get(sid)!
              await h.emitGoalChanged(sid, issued)
              const other = { ...issued, id: manual.id, updatedAt: issued.updatedAt + 1 }
              if (signal === "two activations") await h.emitGoalChanged(sid, other)
              else h.goals.set(sid, other)
            }))),
        })
        const m = await adopt(h)
        launching = false
        const live = h.goals.get(sid)!
        const other = { ...live, id: manual.id }
        if (signal === "late replacement event") {
          other.updatedAt = ++clock
          await h.emitGoalChanged(sid, other)
        } else h.goals.set(sid, other)
        await finish(m)
        const saved = (await store.get(m.id))!
        assert.equal(saved.status, "completed")
        assert.ok(other.updatedAt >= saved.runs.at(-1)!.startedAt && other.updatedAt <= saved.runs.at(-1)!.endedAt!)
        assert.deepEqual(h.goals.get(sid), other)
        assert.ok(!h.commands.some(c => c.text === "clear"))
        assert.ok(!(saved.goal?.goalID === other.id && saved.goal.issued))
      } finally { await h.dispose() }
    })
  }

  const fifoEvidence = ["original", "creation", "during observation", "during cleanup", "after pause", "before dispatch", "different text", "previous ID", "progress", "other boot"]
  for (const source of ["first", "retry", "restart", "idle", "lost reply"]) for (const first of fifoEvidence) {
    if (first === "during observation" && (source === "first" || source === "retry")) continue
    it(`checks delayed FIFO evidence against the first goal read (${first}, ${source})`, async () => {
      let clock = 1_760_000_000_000, reads = 0, release!: () => void
      const gate = new Promise<void>(resolve => { release = resolve })
      const received: string[] = []
      const drain = async () => {
        release()
        await waitUntil(() => received.length === (first === "original" ? 1 : 2))
        await setImmediate()
      }
      let drainOnRead = false
      const failures = source === "first" ? 0 : source === "retry" ? 1 : 2
      const { h, store, finish, restart } = await fixture({
        now: () => ++clock, failGoalRead: () => ++reads > 1 && reads <= failures + 1,
        beforeGoalEvent: async goal => { await gate; if (goal) received.push(goal.id) },
        beforeGoalRead: async () => { if (drainOnRead) { drainOnRead = false; await drain() } },
      })
      try {
        if (first === "previous ID") h.goals.set(sid, { ...manual, status: "complete" })
        const replaced = ["creation", "during observation", "during cleanup", "after pause"].includes(first)
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
            : command(i).pipe(Effect.tap(() => Effect.promise(async () => {
              const issued = h.goals.get(sid)!
              if (first === "original") return h.emitGoalChanged(sid, issued)
              const earlier = replaced ? issued : { ...issued, id: manual.id,
                updatedAt: first === "before dispatch" ? 1 : issued.updatedAt,
                objective: first === "different text" ? manual.objective : issued.objective,
                boot: first === "other boot" ? "another" : issued.boot,
                rounds: first === "progress" ? 1 : 0 }
              await h.emitGoalChanged(sid, earlier)
              await h.emitGoalChanged(sid, { ...issued, id: replaced ? manual.id : issued.id, updatedAt: ++clock })
            })), Effect.andThen(source === "lost reply" ? Effect.fail(new Error("lost reply")) : Effect.void)),
        })
        const m = await adopt(h, source === "idle")
        Object.assign(h.ctx.session, { command })
        assert.deepEqual(received, [])
        drainOnRead = first === "during observation"
        if (source === "idle") await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        else if (failures === 2) await restart()
        if (failures === 2) assert.ok(!(await store.get(m.id))?.goal?.issued)
        if (first === "after pause") await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
        const live = h.goals.get(sid)!
        if (first === "during cleanup") drainOnRead = true
        else await drain()
        if (first === "creation" || first === "during observation") await new MissionRuntimeV3(h.ctx, store).handleGoalChanged(sid, live)
        if (first === "after pause") await h.callRpc("control", { missionID: m.id, action: "resume" })
        const before = h.goals.get(sid)!
        await finish(m)
        assert.equal(received.length, first === "original" ? 1 : 2)
        if (first !== "original") assert.notEqual(received[0], live.id)
        assert.equal(received.at(-1), live.id)
        assert.deepEqual(h.goals.get(sid), replaced ? before : null)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(!replaced))
        const closed = (await store.get(m.id))!
        assert.equal(closed.runs.at(-1)?.status, "completed")
        if (replaced) assert.ok(!closed.goal?.issued && !closed.goal?.creation && !closed.pendingGoalClear)
      } finally { release(); await h.dispose() }
    })
  }

  for (const source of ["event", "restart"]) {
    it(`never claims a same-text goal from an unbounded legacy dispatch (${source})`, async () => {
      let reads = 0
      const { h, store, finish, restart } = await fixture({ failGoalRead: () => ++reads === 2 })
      try {
        const m = await adopt(h)
        const other = { ...h.goals.get(sid)!, id: manual.id }
        await store.update(m.id, undefined, cur => ({
          ...cur, goal: { ...cur.goal!, armingID: undefined, armingUntil: undefined },
        }))
        if (source === "event") await h.emitGoalChanged(sid, other)
        else {
          h.goals.set(sid, other)
          await restart()
        }
        await finish(m)
        assert.deepEqual(h.goals.get(sid), other)
        assert.ok(!h.commands.some(c => c.text === "clear"))
        assert.ok(!(await store.get(m.id))?.goal?.issued)
      } finally { await h.dispose() }
    })
  }

  for (const source of ["restart", "idle"]) for (const change of ["original", "replacement", "replacement event", "no event"]) {
    it(`preserves the dispatch through a passive ${source} observation (${change})`, async () => {
      let reads = 0
      const { h, store, finish, restart } = await fixture({ failGoalRead: () => [2, 3].includes(++reads) })
      try {
        const m = await adopt(h, source === "idle")
        const issued = h.goals.get(sid)!
        if (source === "restart") await restart()
        else await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        assert.ok(!(await store.get(m.id))?.goal?.issued)
        const other = { ...issued, id: manual.id }
        if (change.startsWith("replacement")) h.goals.set(sid, other)
        if (change !== "no event") await new MissionRuntimeV3(h.ctx, store).handleGoalChanged(sid,
          change === "replacement event" ? other : issued)
        await finish(m)
        assert.deepEqual(h.goals.get(sid), change === "original" ? null : change === "no event" ? issued : other)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(change === "original"))
      } finally { await h.dispose() }
    })
  }

  for (const source of ["restart", "idle"]) for (const timing of ["first", "repeated", "reentrant", "no event", "replacement"]) {
    it(`keeps an unconfirmed dispatch through later ${source} samples (${timing})`, async () => {
      let reads = 0, clock = 1_760_000_000_000, inject: (() => Promise<void>) | undefined
      const { h, store, finish, restart } = await fixture({
        now: () => ++clock, failGoalRead: () => [2, 3].includes(++reads), beforeGoalRead: async () => { await inject?.() },
      })
      try {
        const m = await adopt(h, source === "idle")
        const issued = h.goals.get(sid)!
        const observe = () => source === "restart" ? restart() : Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        if (timing !== "first") await observe()
        const advanced = { ...issued, rounds: 1, updatedAt: ++clock }
        h.goals.set(sid, advanced)
        await observe()
        assert.ok(!(await store.get(m.id))?.goal?.issued)
        const other = { ...advanced, id: manual.id }
        if (timing === "replacement") h.goals.set(sid, other)
        const notify = () => new MissionRuntimeV3(h.ctx, store).handleGoalChanged(sid, issued)
        if (timing === "reentrant") {
          inject = async () => { inject = undefined; await notify() }
          await observe()
        } else if (timing !== "no event") await notify()
        await finish(m)
        const retained = timing === "replacement" ? other : timing === "no event" ? advanced : null
        assert.deepEqual(h.goals.get(sid), retained)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(!retained))
      } finally { await h.dispose() }
    })
  }

  for (const timing of ["preflight", "paused", "resume preflight", "resumed", "passive pause"]) for (const proof of ["original", "replacement", "none"]) {
    it(`checks delayed activation across ${timing} after two lost reads (${proof})`, async () => {
      let reads = 0, clock = 1_760_000_000_000, inject: (() => Promise<void>) | undefined
      const { h, store, finish, restart } = await fixture({
        now: () => ++clock, failGoalRead: () => [2, 3].includes(++reads), beforeGoalRead: async () => { await inject?.() },
      })
      try {
        const m = await adopt(h)
        const issued = h.goals.get(sid)!
        const peer = new MissionRuntimeV3(h.ctx, store)
        const notify = async () => {
          inject = undefined
          if (proof !== "none") await peer.handleGoalChanged(sid, issued)
        }
        if (timing === "passive pause") {
          h.goals.set(sid, { ...issued, status: "paused", reason: "No progress", updatedAt: ++clock })
          await restart()
          await notify()
        } else {
          if (timing === "preflight") inject = notify
          await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
          if (timing === "paused") await notify()
          assert.equal((await store.get(m.id))?.goal?.status, "paused")
          if (timing === "resume preflight") inject = notify
          await h.callRpc("control", { missionID: m.id, action: "resume" })
          if (timing === "resumed") await notify()
        }
        if (proof === "replacement") h.goals.set(sid, { ...h.goals.get(sid)!, id: manual.id })
        const before = h.goals.get(sid)
        await finish(m)
        assert.deepEqual(h.goals.get(sid), proof === "original" ? null : before)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(proof === "original"))
      } finally { await h.dispose() }
    })
  }

  it("keeps creation but discards a preflight idle when resume is queued", async () => {
    let reads = 0, inject: (() => Promise<void>) | undefined
    const { h, store, finish } = await fixture({
      failGoalRead: () => [2, 3].includes(++reads), beforeGoalRead: async () => { await inject?.() },
    })
    try {
      const m = await adopt(h, true)
      const issued = h.goals.get(sid)!
      const peer = new MissionRuntimeV3(h.ctx, store)
      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      const paused = h.goals.get(sid)!
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i),
      })
      inject = async () => {
        inject = undefined
        await peer.handleGoalChanged(sid, issued)
        await peer.handleSessionIdle(sid, 0)
      }
      await h.callRpc("control", { missionID: m.id, action: "resume" })
      const resumed = (await store.get(m.id))!
      assert.equal(resumed.status, "running")
      assert.equal(resumed.runs.at(-1)?.id, m.runs.at(-1).id)
      assert.ok(resumed.goal?.armingAt)
      assert.deepEqual(h.goals.get(sid), paused)
      await finish(m)
      assert.equal(h.goals.get(sid), null)
    } finally { await h.dispose() }
  })

  for (const changed of [false, true]) {
    it(`keeps the activation when its idle replay read fails (replacement: ${changed})`, async () => {
      let reads = 0, inject: (() => Promise<void>) | undefined
      const { h, store, finish } = await fixture({
        failGoalRead: () => [2, 3, 5].includes(++reads), beforeGoalRead: async () => { await inject?.() },
      })
      try {
        const m = await adopt(h, true)
        const issued = h.goals.get(sid)!
        const peer = new MissionRuntimeV3(h.ctx, store)
        inject = async () => { inject = undefined; await peer.handleGoalChanged(sid, issued) }
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        assert.equal(reads, 5)
        const other = { ...issued, id: manual.id }
        if (changed) h.goals.set(sid, other)
        await finish(m)
        assert.deepEqual(h.goals.get(sid), changed ? other : null)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(!changed))
      } finally { await h.dispose() }
    })
  }

  for (const signal of ["idle", "clear", "activation"]) {
    it(`preserves the source of a reentrant ${signal} during scheduled idle`, async () => {
      let reads = 0, inject: (() => Promise<void>) | undefined
      const { h, store, finish } = await fixture({
        failGoalRead: () => [2, 3].includes(++reads), beforeGoalRead: async () => { await inject?.() },
      })
      try {
        const m = await adopt(h, true)
        const issued = h.goals.get(sid)!
        const live = signal === "activation" ? issued : { ...issued, id: manual.id }
        h.goals.set(sid, live)
        const peer = new MissionRuntimeV3(h.ctx, store)
        inject = async () => {
          inject = undefined
          if (signal === "idle") await peer.handleSessionIdle(sid, 0)
          else await peer.handleGoalChanged(sid, signal === "activation" ? issued : null)
        }
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        assert.equal(inject, undefined)
        await finish(m)
        assert.deepEqual(h.goals.get(sid), signal === "activation" ? null : live)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(signal === "activation"))
      } finally { await h.dispose() }
    })
  }

  for (const change of ["absent", "personal goal", "new pass", "new receipt"]) {
    it(`single clear: ${change === "absent" ? "clears the snapshot after a transient read failure" : `ignores a stale observation when the retry finds a ${change}`}`, async () => {
      let inject: (() => Promise<void>) | undefined, reads = 0
      const { h, store } = await fixture({
        beforeGoalRead: async () => { if (inject && ++reads === 2) await inject() },
        failGoalRead: () => reads === 1,
      })
      try {
        const m = await adopt(h, true)
        const issued = h.goals.get(sid)!
        inject = async () => {
          if (change === "absent") return
          if (change === "personal goal") h.goals.set(sid, manual)
          else await store.update(m.id, undefined, cur => change === "new pass"
            ? { ...cur, runs: cur.runs.map(run => ({ ...run, id: "run_next" })) }
            : { ...cur, goal: { ...cur.goal!, issued: false } })
        }
        await h.emitGoalChanged(sid, null)
        const saved = (await store.get(m.id))!
        assert.equal(saved.runs[0]!.id, change === "new pass" ? "run_next" : m.runs[0].id)
        assert.equal(saved.goal?.goalID, change === "absent" ? undefined : issued.id)
        assert.equal(!!saved.goal?.issued, change === "personal goal" || change === "new pass")
        assert.equal(saved.runs[0]!.status, "running")
        assert.deepEqual(h.goals.get(sid), change === "personal goal" ? manual : null)
        assert.equal(h.commands.length, 1)
      } finally { await h.dispose() }
    })
  }

  for (const status of [null, "complete", "paused", "active"] as const) for (const state of ["still active", "unavailable", "replacement", "cleared"]) {
    it(`verifies a delayed ${status} notification against the live goal (${state})`, async () => {
      let offline = false
      const { h, store, finish } = await fixture({ failGoalRead: () => offline })
      try {
        const m = await adopt(h)
        const issued = h.goals.get(sid)!
        const other = { ...issued, id: manual.id }
        const peer = new MissionRuntimeV3(h.ctx, store)
        if (state === "cleared") h.goals.set(sid, null)
        if (state === "replacement") h.goals.set(sid, other)
        offline = state === "unavailable"
        // A distinct creation at the same millisecond is contradictory;
        // a delayed status update alone is not a second creation.
        const delayed = status && { ...other, status, updatedAt: issued.updatedAt }
        await peer.handleGoalChanged(sid, delayed)
        offline = false
        if (state === "cleared") {
          if (!status) assert.equal((await store.get(m.id))?.goal?.goalID, undefined)
        } else await peer.handleGoalChanged(sid, issued)
        await finish(m)
        const clear = status !== "active" && (state === "still active" || state === "unavailable")
        assert.deepEqual(h.goals.get(sid), state === "replacement" ? other : state === "cleared" || clear ? null : issued)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(clear))
      } finally { await h.dispose() }
    })
  }

  for (const replaced of [false, true]) {
    it(`releases a confirmed recreation after an unseen command is lost (replacement: ${replaced})`, async () => {
      let clock = 1_760_000_000_000
      const { h, store, restart, finish } = await fixture({ now: () => ++clock })
      try {
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, { command: () => Effect.void })
        const m = await adopt(h)
        assert.equal(h.goals.has(sid), false)
        Object.assign(h.ctx.session, { command })
        clock += 60_000
        await restart()
        const created = h.goals.get(sid)!
        assert.equal(created.status, "active")
        assert.equal((await store.get(m.id))?.goal?.goalID, created.id)
        const other = { ...created, id: manual.id, updatedAt: ++clock }
        if (replaced) h.goals.set(sid, other)
        await finish(m)
        assert.deepEqual(h.goals.get(sid), replaced ? other : null)
        assert.deepEqual(h.commands.map(c => c.text), replaced ? [created.objective] : [created.objective, "clear"])
      } finally { await h.dispose() }
    })
  }

  for (const source of ["restart", "resume"]) for (const read of ["progress", "offline"]) {
    for (const proof of ["original", "after report", "replacement", "none", "late"]) {
      it(`checks a recreated goal after a lost reply (${source}, ${read}, ${proof})`, async () => {
        let clock = 1_760_000_000_000, reads = 0
        let created: Goal.State | undefined
        const { h, store, restart, finish } = await fixture({
          now: () => ++clock,
          beforeGoalRead: async () => {
            if (created && ++reads === 1 && read === "progress") {
              h.goals.set(sid, { ...created, rounds: 1, updatedAt: ++clock })
            }
          },
          failGoalRead: () => read === "offline" && reads > 0 && reads <= 2,
        })
        try {
          const { command } = h.ctx.session
          Object.assign(h.ctx.session, { command: () => Effect.void })
          const m = await adopt(h)
          const resume = () => h.callRpc("control", { missionID: m.id, action: "resume" })
          if (source === "resume") await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
          Object.assign(h.ctx.session, {
            command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
              : command(i).pipe(Effect.tap(() => Effect.sync(() => { created = h.goals.get(sid)! })),
                Effect.andThen(Effect.fail(new Error("lost acknowledgement")))),
          })
          clock += 60_000
          if (source === "restart") await restart()
          else {
            await assert.rejects(resume(), /could not resume/)
            assert.equal((await store.get(m.id))?.status, "paused")
            await resume()
          }
          const original = created
          assert.ok(original && reads >= (read === "offline" ? 2 : 1))
          assert.equal((await store.get(m.id))?.status, "running")
          assert.ok(!(await store.get(m.id))?.goal?.issued)
          if (proof === "replacement") h.goals.set(sid, { ...original, id: manual.id, updatedAt: ++clock })
          const before = h.goals.get(sid)
          const runtime = new MissionRuntimeV3(h.ctx, store, { now: () => ++clock })
          if (proof === "after report") await finish(m)
          if (proof !== "none") await runtime.handleGoalChanged(sid,
            proof === "late" ? { ...original, rounds: 1, updatedAt: ++clock } : original)
          if (proof !== "after report") await finish(m)
          const release = proof === "original" || proof === "after report"
          assert.deepEqual(h.goals.get(sid), release ? null : before)
          assert.deepEqual(h.commands.map(c => c.text), release ? [original.objective, "clear"] : [original.objective])
          assert.equal(h.prompts.length, 1)
        } finally { await h.dispose() }
      })
    }
  }

  it("retries an unapplied recreation after two unavailable reads at startup", async () => {
    let attempts = 0, misses = 0, clock = 1_760_000_000_000
    const { h, restart, finish } = await fixture({ now: () => ++clock, failGoalRead: () => attempts === 1 && misses++ < 2 })
    try {
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, { command: () => Effect.void })
      const m = await adopt(h)
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text !== "clear" && ++attempts === 1
          ? Effect.fail(new Error("refused")) : command(i),
      })
      await restart()
      assert.equal(attempts, 2)
      assert.equal(h.goals.get(sid)?.status, "active")
      await finish(m)
      assert.equal(h.goals.get(sid), null)
    } finally { await h.dispose() }
  })

  for (const reason of ["No progress", MISSION_GOAL_RESTART_REASON]) {
    it(`keeps a paused replacement out of successive scheduled passes (${reason})`, async () => {
      let reads = 0, clock = 1_760_000_000_000
      const { h, store, finish, tick } = await fixture({ now: () => ++clock, failGoalRead: () => ++reads === 2 })
      try {
        const m = await adopt(h, true)
        const original = h.goals.get(sid)!
        assert.equal((await store.get(m.id))?.goal?.armingID, original.id)
        const other = { ...manual, status: "paused" as const, reason, updatedAt: ++clock }
        h.goals.set(sid, other)
        const before = h.commands.length
        await finish(m)
        for (let pass = 2; pass <= 3; pass++) {
          clock += 86_400_000
          const prompts = h.prompts.length
          assert.equal((await tick(m, daily.id, m.schedules[0].automationID)).outcome, "fired")
          assert.equal(h.prompts.length, prompts + 1)
          if (pass === 3) {
            h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(++clock) }
            await new MissionRuntimeV3(h.ctx, store, { now: () => ++clock }).handleGoalChanged(sid, other)
            assert.equal((await store.get(m.id))?.status, "running")
          }
          h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++clock) }
          await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
          const saved = (await store.get(m.id))!
          assert.equal(saved.runs.length, pass)
          assert.equal(saved.status, "idle")
          assert.equal(saved.runs.at(-1)?.status, "failed")
          assert.deepEqual(h.commands.slice(before), [])
          assert.deepEqual(h.goals.get(sid), other)
        }
      } finally { await h.dispose() }
    })
  }

  for (const end of ["report", "idle", "interrupted"]) for (const fault of ["read", "refusal"]) for (const changed of [false, true]) {
    it(`retires the pinned goal before the next tick (${end}, ${fault}, replacement: ${changed})`, async () => {
      let reads = 0, offline = false, clock = 1_760_000_000_000
      const interrupted = end === "interrupted"
      const { h, store, finish, tick } = await fixture({
        now: () => ++clock, failGoalRead: () => ++reads === 2 && !interrupted
          || (offline && fault === "read" && (end === "report" || reads > (interrupted ? 3 : 4))),
        failGoalCommand: () => offline && fault === "refusal",
      })
      try {
        const m = await adopt(h, true)
        const original = h.goals.get(sid)!
        const bound = (await store.get(m.id))?.goal
        if (interrupted) assert.ok(bound?.issued && bound.goalID === original.id)
        else assert.equal(bound?.armingID, original.id)
        offline = true
        if (end === "report") await finish(m)
        else {
          h.goals.set(sid, { ...original, status: "paused", reason: interrupted ? "Stopped by the user" : "No progress", updatedAt: ++clock })
          if (interrupted) {
            h.sessions.get(sid)!.outcome = "interrupted"
            h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++clock) }
          }
          await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        }
        assert.equal((await store.get(m.id))?.status, "idle")
        assert.equal(h.goals.get(sid)?.id, original.id)
        offline = false
        const other = { ...h.goals.get(sid)!, id: manual.id, updatedAt: ++clock }
        if (changed) h.goals.set(sid, other)
        clock += 86_400_000
        const before = h.commands.length
        assert.equal((await tick(m, daily.id, m.schedules[0].automationID)).outcome, "fired")
        const next = h.goals.get(sid)
        const saved = (await store.get(m.id))!
        assert.equal(saved.runs.length, 2)
        await finish(m)
        assert.deepEqual(h.goals.get(sid), changed ? other : null)
        assert.deepEqual(h.commands.slice(before).map(c => c.text), changed ? [] : ["clear", original.objective, "clear"])
        assert.notEqual(next?.id, original.id)
        assert.equal(saved.pendingGoalClear, undefined)
      } finally { await h.dispose() }
    })
  }

  for (const previous of ["absent", "complete"]) {
    it(`resumes a confirmed new goal after a lost reply (${previous})`, async () => {
      const { h, store, finish } = await fixture()
      try {
        const m = await adopt(h)
        const original = h.goals.get(sid)!
        h.goals.set(sid, previous === "absent" ? null : { ...original, status: "complete" })
        await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
            : command(i).pipe(Effect.tap(() => Effect.promise(() => h.emitGoalChanged(sid, h.goals.get(sid)!))),
              Effect.andThen(Effect.fail(new Error("lost acknowledgement")))),
        })
        await h.callRpc("control", { missionID: m.id, action: "resume" })
        const resumed = (await store.get(m.id))!
        assert.equal(resumed.status, "running")
        assert.equal(resumed.runs.at(-1)?.id, m.runs.at(-1).id)
        assert.notEqual(h.goals.get(sid)?.id, original.id)
        assert.equal(h.goals.get(sid)?.status, "active")
        assert.equal(h.prompts.length, 1)
        await finish(m)
        assert.equal(h.goals.get(sid), null)
      } finally { await h.dispose() }
    })
  }

  for (const readback of ["offline", "progress"]) for (const previous of [false, true]) {
    for (const order of ["activation", "activation first", "progress first", "progress alone", "replacement"]) {
      it(`retains creation during launch report replay (${readback}, ${order}, previous: ${previous})`, async () => {
        let clock = 1_760_000_000_000, reads = 0, replayed = false
        let initial: Goal.State | undefined
        const cleanup = readback === "offline" ? 4 : 3
        const { h, store } = await fixture({
          now: () => ++clock,
          failGoalRead: () => readback === "offline" && (reads === 2 || reads === 3),
          beforeGoalRead: async () => {
            if (++reads === 2) {
              initial = h.goals.get(sid)!
              if (readback === "progress") h.goals.set(sid, { ...initial, rounds: 1, updatedAt: ++clock })
              await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sid)
            } else if (reads === cleanup && initial) {
              const doc = (await store.findOwnerBySessionID(sid))?.mission
              replayed = doc?.status === "completed" && !!doc.pendingGoalClear
              const peer = new MissionRuntimeV3(h.ctx, store, { now: () => ++clock })
              const progress = { ...initial, rounds: 2, updatedAt: ++clock }
              if (order !== "progress first" && order !== "progress alone") await peer.handleGoalChanged(sid, initial)
              if (order !== "activation") {
                h.goals.set(sid, order === "replacement" ? { ...progress, id: manual.id } : progress)
                await peer.handleGoalChanged(sid, progress)
              }
              if (order === "progress first") await peer.handleGoalChanged(sid, initial)
            }
          },
        })
        try {
          if (previous) h.goals.set(sid, { ...manual, status: "complete" })
          const m = await adopt(h)
          const saved = (await store.get(m.id))!
          assert.ok(replayed)
          assert.equal(saved.status, "completed")
          assert.equal(saved.reports.length, 1)
          assert.equal(saved.pendingGoalClear, undefined)
          assert.equal(h.prompts.length, 0)
          const release = order !== "progress alone" && order !== "replacement"
          assert.equal(h.commands.filter(c => c.text === "clear").length, Number(release))
          if (release) assert.equal(h.goals.get(sid), null)
          else assert.equal(h.goals.get(sid)?.id, order === "replacement" ? manual.id : initial?.id)
        } finally { await h.dispose() }
      })
    }
  }

  for (const delivery of ["direct", "deferred"]) for (const readback of [
    "offline", "available", "replacement", "refused", "during cleanup", "progress during cleanup",
    "replacement during cleanup", "progress before activation during cleanup",
  ]) {
    it(`binds a delayed activation to the ${delivery} clear receipt (${readback})`, async () => {
      let reads = 0, offline = true, refusals = 0, submit: (() => Promise<void>) | undefined
      const { h, store, finish, restart } = await fixture({
        failGoalRead: () => offline && ++reads > 1, beforeGoalRead: async () => { await submit?.() },
        failGoalCommand: () => readback === "refused" && !offline && ++refusals === 1,
      })
      try {
        const m = await adopt(h)
        const issued = h.goals.get(sid)!
        const other = { ...issued, id: manual.id, updatedAt: issued.updatedAt + 100 }
        const peer = new MissionRuntimeV3(h.ctx, store)
        const activate = () => peer.handleGoalChanged(sid, issued)
        const during = readback.endsWith("during cleanup")
        const replaced = readback.startsWith("replacement")
        if (readback === "replacement") h.goals.set(sid, other)
        offline = readback === "offline"
        const report = async () => {
          submit = during ? async () => {
            submit = undefined
            const late = readback === "progress before activation during cleanup"
            if (!late) await activate()
            if (readback === "during cleanup") return
            const progress = { ...issued, rounds: 1, updatedAt: issued.updatedAt + 100 }
            h.goals.set(sid, replaced ? other : progress)
            await peer.handleGoalChanged(sid, progress)
            if (late) await activate()
          } : undefined
          await finish(m)
        }
        if (delivery === "direct") await report()
        else {
          submit = report
          await restart()
        }
        const closed = (await store.get(m.id))!
        assert.equal(closed.status, "completed")
        if (offline) assert.ok(closed.pendingGoalClear && "armingAt" in closed.pendingGoalClear)
        // The event describes the original write, even if a different goal is now live.
        if (!during) {
          assert.ok(!h.commands.some(c => c.text === "clear"))
          await activate()
        }
        const bound = (await store.get(m.id))!
        if (offline || readback === "refused") {
          assert.equal(bound.goal?.issued, true)
          assert.deepEqual(bound.pendingGoalClear, { sessionID: sid, goalID: issued.id })
          await activate()
          assert.equal(refusals, offline ? 0 : 1)
          assert.deepEqual(h.goals.get(sid), issued)
        } else {
          assert.deepEqual(h.goals.get(sid), replaced ? other : null)
          assert.equal(bound.pendingGoalClear, undefined)
        }
        offline = false
        await restart()
        assert.equal((await store.get(m.id))!.pendingGoalClear, undefined)
        assert.deepEqual(h.goals.get(sid), replaced ? other : null)
        assert.equal(h.commands.filter(c => c.text === "clear").length, replaced ? 0 : 1)
      } finally { await h.dispose() }
    })
  }

  const delayedProofs = ["original", "after report", "none", "progress", "replacement", "other ID"]
  for (const status of ["active", "paused"] as const) for (const retry of [false, true]) for (const proof of delayedProofs) {
    it(`checks a progressed goal after a lost reply (${status}, ${proof}, retry: ${retry})`, async () => {
      let clock = 1_760_000_000_000, reads = 0
      let initial: Goal.State | undefined
      const { h, store, finish } = await fixture({
        now: () => ++clock,
        beforeGoalRead: async () => {
          if (++reads !== 2) return
          initial = h.goals.get(sid)!
          h.goals.set(sid, { ...initial, status, rounds: 1, updatedAt: ++clock,
            ...(status === "paused" ? { reason: "No progress" } : {}) })
        },
        failGoalRead: () => retry && reads === 2,
      })
      try {
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
            : command(i).pipe(Effect.andThen(Effect.fail(new Error("lost acknowledgement")))),
        })
        const m = await adopt(h)
        const progressed = h.goals.get(sid)!
        assert.ok(initial && progressed.updatedAt > initial.updatedAt && progressed.id === initial.id)
        assert.equal(h.prompts.length, 1)
        assert.ok(!(await store.get(m.id))?.goal?.issued)
        const peer = new MissionRuntimeV3(h.ctx, store, { now: () => ++clock })
        const other = { ...progressed, id: manual.id }
        if (proof === "replacement" || proof === "other ID") h.goals.set(sid, other)
        const before = h.goals.get(sid)
        if (proof === "after report") await finish(m)
        if (proof !== "none") await peer.handleGoalChanged(sid, proof === "progress" ? progressed
          : proof === "other ID" ? { ...initial, id: manual.id } : initial)
        const observed = (await store.get(m.id))?.goal?.status
        if (proof !== "after report") await finish(m)
        const released = proof === "original" || proof === "after report"
        assert.deepEqual(h.goals.get(sid), released ? null : before)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(released))
        if (proof === "original") assert.equal(observed, status)
        assert.ok(!h.commands.some(c => c.text === "resume"))
      } finally { await h.dispose() }
    })
  }

  for (const proof of ["original", "replacement", "none", "late", "opening refused"]) {
    it(`checks the lost command reply after two lost reads (${proof})`, async () => {
      let reads = 0, clock = 1_760_000_000_000
      const { h, store, finish } = await fixture({
        now: () => ++clock, failGoalRead: () => [2, 3].includes(++reads), failPrompt: () => proof === "opening refused",
      })
      try {
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
            : command(i).pipe(Effect.andThen(Effect.fail(new Error("lost acknowledgement")))),
        })
        const m = await adopt(h)
        const issued = h.goals.get(sid)!
        assert.equal(m.status, proof === "opening refused" ? "failed" : "running")
        assert.equal(h.prompts.length, proof === "opening refused" ? 0 : 1)
        if (proof === "replacement") h.goals.set(sid, { ...issued, id: manual.id })
        const before = h.goals.get(sid)
        if (proof !== "none") await new MissionRuntimeV3(h.ctx, store).handleGoalChanged(sid,
          proof === "late" ? { ...issued, updatedAt: ++clock } : issued)
        if (proof !== "opening refused") await finish(m)
        assert.deepEqual(h.goals.get(sid), proof === "original" ? null : before)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(proof === "original"))
      } finally { await h.dispose() }
    })
  }

  for (const retry of [false, true]) for (const changed of [false, true]) {
    it(`retains proof of an applied command after a lost reply and delivered opening (retry: ${retry}, replacement: ${changed})`, async () => {
      let reads = 0
      const { h, finish } = await fixture({ failGoalRead: () => retry && ++reads === 2 })
      try {
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
            : command(i).pipe(Effect.andThen(Effect.fail(new Error("lost acknowledgement")))),
        })
        const m = await adopt(h)
        assert.equal(m.status, "running")
        assert.equal(h.prompts.length, 1)
        const other = { ...h.goals.get(sid)!, id: manual.id }
        if (changed) h.goals.set(sid, other)
        await finish(m)
        assert.deepEqual(h.goals.get(sid), changed ? other : null)
        assert.equal(h.commands.filter(c => c.text === "clear").length, changed ? 0 : 1)
      } finally { await h.dispose() }
    })
  }

  for (const source of ["manual", "manual with event", "lost reply", "lost reply with event", "earlier write", "acknowledged"]) {
    it(`checks the failed command's exact timestamp (${source})`, async () => {
      const now = 1_760_000_000_000
      let clock = now, reads = 0, objective = ""
      const state = () => ({ id: "goal_1", objective, updatedAt: now, status: "active" as const, boot: "boot_1", rounds: 0, maxRounds: 20 })
      const { h, finish } = await fixture({
        now: () => clock,
        beforeGoalRead: async () => {
          if (++reads !== 2) return
          if (source === "manual") h.goals.set(sid, state())
          if (source === "manual with event") await h.emitGoalChanged(sid, state())
        },
      })
      try {
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => {
            if (i.text === "clear") return command(i)
            objective = i.text
            const failed = Effect.fail(new Error("command failed"))
            if (source.startsWith("manual")) return failed
            if (source === "acknowledged") return command(i)
            return command(i).pipe(Effect.tap(() => Effect.promise(async () => {
              if (source === "lost reply with event") await h.emitGoalChanged(sid, h.goals.get(sid)!)
              if (source === "earlier write") clock++
            })), Effect.andThen(failed))
          },
        })
        const m = await adopt(h)
        const before = h.goals.get(sid)!
        assert.deepEqual(before, state())
        await finish(m)
        const proven = ["acknowledged", "earlier write", "lost reply with event"].includes(source)
        assert.deepEqual(h.goals.get(sid), proven ? null : before)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(proven))
      } finally { await h.dispose() }
    })
  }

  for (const refused of [false, true]) for (const event of [false, true]) {
    it(`rejects a substitution during the first readback (refused: ${refused}, event: ${event})`, async () => {
      let clock = 1_760_000_000_000, reads = 0, objective = ""
      const { h, store, finish } = await fixture({
        now: () => ++clock,
        beforeGoalRead: async () => {
          if (++reads !== 2) return
          const other = { ...manual, objective, updatedAt: ++clock }
          if (event) await h.emitGoalChanged(sid, other)
          else h.goals.set(sid, other)
        },
      })
      try {
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => {
            if (i.text === "clear") return command(i)
            objective = i.text
            return refused ? Effect.fail(new Error("refused")) : command(i)
          },
        })
        const m = await adopt(h)
        const other = h.goals.get(sid)!
        assert.ok(objective && other.id === manual.id && other.objective === objective)
        await finish(m)
        assert.deepEqual(h.goals.get(sid), other)
        assert.ok(!h.commands.some(c => c.text === "clear"))
        assert.ok(!(await store.get(m.id))?.goal?.issued)
      } finally { await h.dispose() }
    })
  }

  for (const source of ["idle", "restart", "event", "tick"]) for (const changed of [false, true]) {
    it(`settles only a foreign restart pause after retry (${source}, replacement: ${changed})`, async () => {
      let reads = 0, clock = 1_760_000_000_000
      const { h, store, tick, restart } = await fixture({ now: () => ++clock, failGoalRead: () => ++reads === 2 })
      try {
        const m = await adopt(h, true)
        const original = h.goals.get(sid)!
        const paused = { ...original, id: changed ? manual.id : original.id, status: "paused" as const,
          reason: MISSION_GOAL_RESTART_REASON, updatedAt: ++clock }
        h.goals.set(sid, paused)
        const before = h.commands.length
        if (source === "idle") await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        if (source === "restart") await restart()
        if (source === "event") await new MissionRuntimeV3(h.ctx, store, { now: () => ++clock }).handleGoalChanged(sid, paused)
        if (source === "tick") {
          clock += 86_400_000
          assert.equal((await tick(m, daily.id, m.schedules[0].automationID)).outcome, changed ? "fired" : "skipped")
        }
        const saved = (await store.get(m.id))!
        assert.equal(saved.runs[0]!.status, changed ? "failed" : "running")
        if (changed) {
          assert.deepEqual(h.commands.slice(before), [])
          assert.deepEqual(h.goals.get(sid), paused)
          assert.equal(saved.status, source === "tick" ? "running" : "idle")
        } else if (source === "restart" || source === "event") {
          assert.deepEqual(h.commands.slice(before).map(c => c.text), ["resume"])
        }
      } finally { await h.dispose() }
    })
  }

  for (const changed of [false, true]) {
    it(`restores a missing calendar rule while repairing a final clear (replacement: ${changed})`, async () => {
      let offline = false
      const { h, store, finish, restart } = await fixture({ failGoalRead: () => offline })
      try {
        const m = await adopt(h, true)
        const original = h.goals.get(sid)!
        const other = { ...original, id: manual.id }
        offline = true
        await finish(m)
        offline = false
        if (changed) h.goals.set(sid, other)
        h.automations.clear()
        await restart()
        const saved = (await store.get(m.id))!
        assert.equal(saved.status, "idle")
        assert.equal(saved.pendingGoalClear, undefined)
        assert.equal(h.automations.size, 1)
        assert.ok(h.automations.has(saved.schedules[0]!.automationID!))
        assert.deepEqual(h.goals.get(sid), changed ? other : null)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(!changed))
      } finally { await h.dispose() }
    })
  }

  for (const timing of ["after idle", "during idle", "interrupted", "explicit pause", "stop"]) for (const changed of [false, true]) {
    it(`honours delayed ownership ${timing} (replacement: ${changed})`, async () => {
      let reads = 0, clock = 1_760_000_000_000, inject: (() => Promise<void>) | undefined
      const { h, store, tick } = await fixture({
        now: () => ++clock, failGoalRead: () => [2, 3].includes(++reads), beforeGoalRead: async () => { await inject?.() },
      })
      try {
        const m = await adopt(h, true)
        const issued = h.goals.get(sid)!
        const peer = new MissionRuntimeV3(h.ctx, store, { now: () => ++clock })
        const notify = () => peer.handleGoalChanged(sid, issued)
        const implicit = timing.endsWith("idle")
        const interrupted = timing === "interrupted"
        if (implicit || interrupted) {
          h.goals.set(sid, { ...issued, status: "paused", reason: "No progress", updatedAt: ++clock })
          if (interrupted) {
            h.sessions.get(sid)!.outcome = "interrupted"
            h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++clock) }
          }
          if (timing === "during idle") inject = async () => { inject = undefined; await notify() }
        } else await h.callRpc("control", { missionID: m.id, action: timing === "stop" ? "stop" : "pause" })
        if (changed) h.goals.set(sid, { ...h.goals.get(sid)!, id: manual.id })
        const before = h.goals.get(sid)
        if (implicit || interrupted) await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        if (timing !== "during idle") await notify()
        const saved = (await store.get(m.id))!
        assert.equal(saved.status, implicit || interrupted ? "idle" : timing === "stop" ? "stopped" : "paused")
        assert.equal(saved.runs[0]!.status, implicit || interrupted ? "failed" : timing === "stop" ? "stopped" : "running")
        assert.deepEqual(h.goals.get(sid), implicit && !changed ? null : before)
        assert.equal(h.commands.filter(c => c.text === "clear").length, Number(implicit && !changed))
        if (interrupted) {
          await peer.reconcileStartup({ retryDelayMs: 0 })
          assert.deepEqual(h.goals.get(sid), before)
          assert.ok(!(await store.get(m.id))?.goal?.issued)
        }
        if (implicit && !changed) {
          clock += 86_400_000
          assert.equal((await tick(m, daily.id, m.schedules[0].automationID)).outcome, "fired")
          assert.notEqual(h.goals.get(sid)?.id, issued.id)
        }
      } finally { await h.dispose() }
    })
  }

  const idleStates = ["busy", "old idle", "stale goal", "idle"]
  for (const proof of ["retry", "offline", "progress"]) for (const source of ["idle", "tick", "restart"]) for (const state of idleStates) {
    it(`checks a different objective after launch (${proof}, ${source}, ${state})`, async () => {
      let clock = 1_760_000_000_000, reads = 0
      const { h, store, tick, restart } = await fixture({
        now: () => ++clock,
        beforeGoalRead: async () => {
          if (++reads === 2 && proof === "progress") h.goals.set(sid, { ...h.goals.get(sid)!, rounds: 1, updatedAt: ++clock })
        },
        failGoalRead: () => proof === "offline" ? reads === 2 || reads === 3 : proof === "retry" && reads === 2,
      })
      try {
        const { command } = h.ctx.session
        if (proof !== "progress") Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.andThen(Effect.fail(new Error("lost reply")))),
        })
        const m = await adopt(h, true)
        Object.assign(h.ctx.session, { command })
        assert.equal(h.prompts.length, 1)
        const before = h.commands.length
        const other = { ...manual, status: "paused" as const, reason: "No progress",
          updatedAt: state === "stale goal" ? m.runs[0].startedAt - 1 : ++clock }
        h.goals.set(sid, other)
        h.sessions.get(sid)!.time = state === "busy" ? { busy: DateTime.makeUnsafe(++clock) }
          : { idle: DateTime.makeUnsafe(state === "old idle" ? m.runs[0].startedAt - 1 : ++clock) }
        const settled = state === "idle"
        if (source === "idle") await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        if (source === "restart") await restart()
        const next = async () => {
          clock += 86_400_000
          return (await tick(m, daily.id, m.schedules[0].automationID)).outcome
        }
        if (source === "tick") assert.equal(await next(), settled ? "fired" : "skipped")
        const saved = (await store.get(m.id))!
        assert.equal(saved.runs[0]!.status, settled ? "failed" : "running")
        assert.equal(saved.status, settled && source !== "tick" ? "idle" : "running")
        if (settled) {
          assert.equal(saved.runs[0]!.summary, other.reason)
          if (source !== "tick") assert.equal(await next(), "fired")
          assert.equal(h.prompts.length, 2)
        }
        assert.deepEqual(h.commands.slice(before), [])
        assert.deepEqual(h.goals.get(sid), other)
      } finally { await h.dispose() }
    })
  }

  for (const source of ["idle", "tick", "restart"]) for (const status of ["paused", "complete"] as const) {
    it(`settles a scheduled pass on a ${status} replacement after retry (${source})`, async () => {
      let reads = 0, clock = 1_760_000_000_000
      const { h, store, tick, restart } = await fixture({ now: () => ++clock, failGoalRead: () => ++reads === 2 })
      try {
        const m = await adopt(h, true)
        const original = h.goals.get(sid)!
        assert.ok(m.goal.armingAt && !m.goal.goalID)
        const other = { ...original, id: manual.id, status, reason: "No progress", updatedAt: ++clock }
        h.goals.set(sid, other)
        if (source === "idle") await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        else {
          h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++clock) }
          clock += 86_400_000
          if (source === "restart") await restart()
          else assert.equal((await tick(m, daily.id, m.schedules[0].automationID)).outcome, "fired")
        }
        const saved = (await store.get(m.id))!
        assert.equal(saved.runs[0]!.status, status === "paused" ? "failed" : "completed")
        assert.equal(saved.status, source === "tick" ? "running" : "idle")
        assert.ok(!h.commands.some(c => c.text === "clear"))
        if (source !== "tick") assert.deepEqual(h.goals.get(sid), other)
      } finally { await h.dispose() }
    })
  }

  for (const failures of [0, 1, 2]) for (const status of ["paused", "complete"] as const) {
    it(`settles a delayed calendar goal after ${failures} lost readbacks (${status})`, async () => {
      let clock = 1_760_000_000_000, reads = 0
      const { h, store } = await fixture({
        now: () => ++clock, deferGoalCommand: true, failGoalRead: () => ++reads > 1 && reads <= failures + 1,
      })
      try {
        const m = await adopt(h, true)
        const active = { ...manual, objective: h.commands[0]!.text, updatedAt: ++clock }
        await h.emitGoalChanged(sid, active)
        const ended = { ...active, status, reason: "No progress", updatedAt: ++clock }
        await h.emitGoalChanged(sid, ended)
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        const doc = (await store.get(m.id))!
        assert.equal(doc.status, "idle")
        assert.equal(doc.runs.at(-1)?.status, status === "paused" ? "failed" : "completed")
        assert.ok(!doc.goal?.issued)
        assert.ok(!h.commands.some(c => c.text === "clear"))
        assert.deepEqual(h.goals.get(sid), ended)
      } finally { await h.dispose() }
    })
  }

  for (const retry of [false, true]) for (const fault of ["read", "refusal"]) for (const changed of [false, true]) {
    it(`recovers a direct report after a cleanup ${fault} failure (replacement: ${changed}, retry: ${retry})`, async () => {
      let offline = false, reads = 0
      const { h, store, finish, restart } = await fixture({
        failGoalRead: () => (retry && ++reads === 2) || (offline && fault === "read"), failGoalCommand: () => offline && fault === "refusal",
      })
      try {
        const m = await adopt(h)
        const issued = h.goals.get(sid)!
        if (retry) assert.equal((await store.get(m.id))?.goal?.armingID, issued.id)
        offline = true
        await finish(m)
        assert.equal((await store.get(m.id))!.status, "completed")
        assert.deepEqual((await store.get(m.id))!.pendingGoalClear, { sessionID: sid, goalID: issued.id })
        assert.deepEqual(h.goals.get(sid), issued)
        const other = { ...issued, id: manual.id }
        if (changed) h.goals.set(sid, other)
        offline = false
        await restart()
        assert.deepEqual(h.goals.get(sid), changed ? other : null)
        assert.equal((await store.get(m.id))!.pendingGoalClear, undefined)
        assert.equal(h.commands.filter(c => c.text === "clear").length, changed ? 0 : 1)
      } finally { await h.dispose() }
    })
  }

  for (const changed of [false, true]) {
    it(`rechecks a pinned retry ID after a restart pause beyond closure (replacement: ${changed})`, async () => {
      let reads = 0, offline = false
      const { h, store, finish, restart } = await fixture({ failGoalRead: () => ++reads === 2 || offline })
      try {
        const m = await adopt(h)
        const issued = h.goals.get(sid)!
        offline = true
        await finish(m)
        const saved = (await store.get(m.id))!
        assert.deepEqual(saved.pendingGoalClear, { sessionID: sid, goalID: issued.id })
        const paused = { ...issued, id: changed ? manual.id : issued.id, status: "paused" as const,
          reason: MISSION_GOAL_RESTART_REASON, updatedAt: saved.runs.at(-1)!.endedAt! + 1 }
        h.goals.set(sid, paused)
        offline = false
        await restart()
        assert.deepEqual(h.goals.get(sid), changed ? paused : null)
        assert.equal((await store.get(m.id))!.pendingGoalClear, undefined)
        assert.equal(h.commands.filter(c => c.text === "clear").length, changed ? 0 : 1)
      } finally { await h.dispose() }
    })
  }

  for (const replacement of ["after closure", "after ID binding"]) {
    it(`never rebinds an unconfirmed dispatch to the same text ${replacement}`, async () => {
      let reads = 0, offline = true
      const { h, store, finish, restart } = await fixture({ failGoalRead: () => offline && ++reads > 1 })
      try {
        const m = await adopt(h, true)
        const original = h.goals.get(sid)!
        assert.ok(m.goal.armingAt && !m.goal.goalID)
        await finish(m)
        offline = false
        const saved = (await store.get(m.id))!
        const other = { ...original, id: "replacement", updatedAt: saved.runs.at(-1)!.endedAt! + 1 }
        if (replacement === "after ID binding") {
          // A historical retry can have pinned the ID in the receipt alone.
          other.updatedAt = original.updatedAt
          await store.update(m.id, undefined, cur => ({ ...cur, pendingGoalClear: { sessionID: sid, goalID: original.id } }))
        }
        h.goals.set(sid, other)
        await restart()
        await restart()
        assert.deepEqual(h.goals.get(sid), other)
        assert.ok(!h.commands.some(c => c.text === "clear"))
      } finally { await h.dispose() }
    })
  }
})

describe("continuity between launches", () => {
  for (const siblingFirst of [true, false]) for (const nativeDate of [true, false]) {
    it(`keeps a countdown confirmed during removal (sibling first: ${siblingFirst}, native date: ${nativeDate})`, async () => {
      let now = Date.UTC(2026, 11, 12, 14)
      const due = now + 120_000 + (nativeDate ? 1234 : 0)
      const { h, store, tick } = await fixture({ now: () => now })
      let entered!: () => void, release!: () => void
      const started = new Promise<void>(resolve => { entered = resolve })
      const wait = new Promise<void>(resolve => { release = resolve })
      try {
        const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
        const rule: MissionScheduleV3 = { ...daily, trigger: { type: "at", at: new Date(now + 60_000).toISOString() } }
        const later: MissionScheduleV3 = { ...daily, id: "later", trigger: { type: "at", at: "in 2 minutes" } }
        const schedules = siblingFirst ? [later, rule] : [rule, later]
        const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules })
        h.sessions.get(child.sessionID!)!.parentID = parent.sessionID
        h.automations.clear()
        const pending = await store.update(child.id, undefined, cur => ({ ...cur, schedules }))
        const api = h.ctx.experimental.automation, { create, delete: remove } = api
        let last = "", calls = 0
        Object.assign(api, { create: (args: Parameters<typeof create>[0]) => create(args).pipe(Effect.flatMap(row => {
          if (++calls !== 2) return Effect.succeed(row)
          Object.assign(api, { create })
          last = row.id
          entered()
          return Effect.promise(() => wait).pipe(Effect.andThen(siblingFirst ? Effect.fail(new Error("Lost receipt")) : Effect.succeed(row)))
        })) })
        const batch = new MissionNativeBridge(h.ctx, store, () => now).syncAutomations(pending, [])
        await started
        const ids = [...h.automations.keys()]
        if (nativeDate) Object.assign(h.automations.get(ids[siblingFirst ? 0 : 1]!)!, { nextDueAt: DateTime.makeUnsafe(due) })
        Object.assign(api, { delete: (args: Parameters<typeof remove>[0]) => remove(args).pipe(Effect.tap(() =>
          args.automationID === last ? Effect.promise(async () => { release(); await batch }) : Effect.void)) })
        now += 60_000
        assert.equal((await tick(child, rule.id, ids[siblingFirst ? 1 : 0])).outcome, "fired")
        const moved = (await store.get(child.id))!
        const sibling = moved.schedules.find(s => s.id === later.id)!
        assert.equal(sibling.oneShotDueAt, due)
        assert.deepEqual([...h.automations.values()].map(r => [r.id, r.sessionID, r.trigger]),
          [[sibling.automationID, moved.sessionID, { type: "at", at: new Date(due).toISOString() }]])
        assert.deepEqual(h.prompts.map(p => p.sessionID), [moved.sessionID])
      } finally { release(); await h.dispose() }
    })
  }

  for (const early of [false, true]) for (const lost of [false, true])
  it(`preserves the child during a late registration (during removal: ${early}, lost: ${lost})`, async () => {
    let now = Date.UTC(2026, 11, 12, 14)
    const { h, store, tick } = await fixture({ now: () => now })
    let entered!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { entered = resolve })
    const wait = new Promise<void>(resolve => { release = resolve })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
      const rule: MissionScheduleV3 = { ...daily, trigger: { type: "at", at: new Date(now + 60_000).toISOString() } }
      const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [rule] })
      h.sessions.get(child.sessionID!)!.parentID = parent.sessionID
      h.automations.clear()
      const pending = await store.update(child.id, undefined, cur => ({ ...cur, schedules: [rule] }))
      const api = h.ctx.experimental.automation, create = api.create
      Object.assign(api, { create: (args: Parameters<typeof create>[0]) => create(args).pipe(
        Effect.tap(() => Effect.promise(() => { entered(); return wait })),
        Effect.flatMap(row => lost ? Effect.fail(new Error("Lost receipt")) : Effect.succeed(row)),
      ) })
      const peer = new MissionNativeBridge(h.ctx, store, () => now)
      const registration = peer.syncAutomations(pending, [])
      await started
      let duringRemoval: MissionDocV3 | undefined
      if (early) {
        const remove = api.delete
        Object.assign(api, { delete: (args: Parameters<typeof remove>[0]) => remove(args).pipe(
          Effect.tap(() => Effect.promise(async () => {
            release()
            duringRemoval = await registration
          })),
        ) })
      }
      now += 60_000
      assert.equal((await tick(child, rule.id, [...h.automations.keys()][0])).outcome, "fired")
      release()
      const confirmed = await registration
      if (early) {
        assert.equal(duringRemoval?.status, "idle")
        assert.equal(duringRemoval.schedules[0]?.lastOutcome, undefined)
      } else {
        assert.equal(confirmed.status, "running")
        assert.deepEqual(confirmed, await store.get(child.id))
      }
      const saved = (await store.get(child.id))!
      assert.equal(saved.status, "running")
      assert.deepEqual(h.prompts.map(p => p.sessionID), [saved.sessionID])
      assert.equal(h.automations.size, 0)
      assert.equal((await store.get(parent.id))?.nodes[0]?.status, "running")
    } finally { release(); await h.dispose() }
  })

  for (const change of ["move", "edit", "failed inventory"]) {
    it(`discards an initial calendar inventory overtaken by a concurrent change (${change})`, async () => {
      const { h, store } = await fixture()
      try {
        const m: MissionDocV3 = await h.callRpc("create", input)
        const later: MissionScheduleV3 = { ...daily, id: "later", trigger: { type: "at", at: "in 2 minutes" } }
        const pending = await store.update(m.id, undefined, cur => ({ ...cur, schedules: [...cur.schedules, later] }))
        const api = h.ctx.experimental.automation, { list, create } = api
        let creates = 0
        Object.assign(api, {
          create: (args: Parameters<typeof create>[0]) => { creates++; return create(args) },
          list: () => list().pipe(Effect.tap(() => Effect.promise(async () => {
            await store.update(m.id, undefined, cur => ({
              ...cur, ...(change === "move" ? { sessionID: "ses_new" } : { schedules: [] }),
            }))
          })), Effect.flatMap(rows => change === "failed inventory" ? Effect.fail(new Error("Unavailable")) : Effect.succeed(rows))),
        })
        const peer = new MissionNativeBridge(h.ctx, store, Date.now)
        const result = await peer.reconcileAutomations(pending, m)
        assert.equal(creates, 0)
        assert.deepEqual(result, await store.get(m.id))
        if (change !== "move") assert.deepEqual(result.schedules, [])
      } finally { await h.dispose() }
    })
  }

  for (const mode of ["saved", "lost", "restart"]) it(`recovers a normalized countdown (${mode})`, async () => {
    let now = Date.UTC(2026, 11, 12, 14)
    const due = now + 120_000
    const { h, store, tick, restart } = await fixture({ now: () => now })
    try {
      const rule: MissionScheduleV3 = { ...daily, trigger: { type: "at", at: "in 2 minutes" } }
      const api = h.ctx.experimental.automation, create = api.create
      Object.assign(api, { create: (args: Parameters<typeof create>[0]) => create(args).pipe(Effect.flatMap(row => {
        Object.assign(row, {
          time: { created: DateTime.makeUnsafe(now) }, nextDueAt: DateTime.makeUnsafe(due),
          trigger: { type: "at", at: new Date(due).toISOString() },
        })
        return mode === "lost" ? Effect.fail(new Error("Lost creation receipt")) : Effect.succeed(row)
      })) })
      const m: MissionDocV3 = await h.callRpc("create", { ...input, schedules: [rule] })
      const id = [...h.automations.keys()][0]!
      if (mode === "restart") await store.update(m.id, undefined, cur => ({ ...cur, schedules: [rule] }))
      now = due - 1
      await restart()
      const saved = (await store.get(m.id))!
      assert.equal(saved.status, "idle")
      assert.equal(saved.schedules[0]?.automationID, id)
      assert.equal(saved.schedules[0]?.oneShotDueAt, due)
      assert.equal((await tick(saved, rule.id, id)).outcome, "skipped")
      now = due
      assert.equal((await tick(saved, rule.id, id)).outcome, "fired")
      assert.deepEqual([...h.automations.keys()], [id])
    } finally { await h.dispose() }
  })

  const transfers = [
    "immediate", "delayed", "lost create", "refused delete", "lost delete", "lost create and refused delete",
    "normalized lost create", "normalized lost create and refused delete", "ordinary refused delete",
    "ordinary lost delete", "ordinary refused delete and lost delete",
  ]
  for (const fault of transfers) it(`carries a creation in flight during the coordinator write (${fault})`, async () => {
    let now = Date.UTC(2026, 11, 12, 14)
    const { h, store, tick } = await fixture({ now: () => now })
    let entered!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { entered = resolve })
    const gate = new Promise<void>(resolve => { release = resolve })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
      const first: MissionScheduleV3 = { ...daily, trigger: { type: "at", at: new Date(now + 60_000).toISOString() } }
      const later: MissionScheduleV3 = { ...daily, id: "later", trigger: { type: "at", at: "in 2 minutes" } }
      const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [first, later] })
      h.sessions.get(child.sessionID!)!.parentID = parent.sessionID
      h.automations.clear()
      const pending = await store.update(child.id, undefined, cur => ({ ...cur, schedules: [first, later] }))
      const api = h.ctx.experimental.automation, create = api.create, remove = api.delete
      const due = now + 181_234
      let lateID = "", attempts = 0
      Object.assign(api, { create: (args: Parameters<typeof create>[0]) => create(args).pipe(Effect.tap(row => {
        if (row.sessionID !== child.sessionID) return Effect.void
        if (row.trigger.type === "at" && row.trigger.at === "in 2 minutes") {
          lateID = row.id
          Object.assign(row, { nextDueAt: DateTime.makeUnsafe(due) })
          if (fault.startsWith("normalized")) Object.assign(row, {
            trigger: { type: "at", at: new Date(due).toISOString() }, time: { created: DateTime.makeUnsafe(due - 120_000) },
          })
          const entry = h.automations.get(lateID)!
          h.automations.set("foreign", { ...entry, id: "foreign", sessionID: "ses_other" })
          h.automations.set("unrelated", { ...entry, id: "unrelated", action: { type: "code", code: "return {}" } })
          if (fault.includes("lost create")) return Effect.fail(new Error("Lost creation receipt"))
          return fault === "delayed" ? Effect.promise(() => setImmediate()) : Effect.void
        }
        entered()
        return Effect.promise(() => gate)
      })) })
      const peer = new MissionNativeBridge(h.ctx, store, () => now)
      const batch = peer.syncAutomations(pending, [])
      await started
      const old = [...h.automations.keys()][0]!
      Object.assign(api, { delete: (args: Parameters<typeof remove>[0]) => {
        if (args.automationID !== (fault.startsWith("ordinary") ? old : lateID)) return remove(args)
        attempts++
        if (fault.includes("refused delete") && attempts === 1) return Effect.fail(new Error("Removal refused"))
        if (fault.includes("lost delete")) return remove(args).pipe(Effect.andThen(Effect.fail(new Error("Lost removal receipt"))))
        return remove(args)
      } })
      const kv = h.ctx.storage, scan = kv.scan
      let injected = false
      Object.assign(kv, { scan: (args: Parameters<typeof scan>[0]) => scan(args).pipe(Effect.tap(() => {
        if (injected || !h.deletedAutomations.includes(old)) return Effect.void
        injected = true
        release()
        return Effect.promise(async () => { await setImmediate(); now += 1000 })
      })) })
      now += 60_000
      const result = await tick(child, first.id, old)
      release()
      const confirmed = await batch
      assert.ok(injected)
      assert.equal(result.outcome, "fired")
      const saved = (await store.get(child.id))!
      assert.notEqual(saved.sessionID, child.sessionID)
      assert.equal(confirmed.sessionID, saved.sessionID)
      assert.deepEqual(h.prompts.map(p => p.sessionID), [saved.sessionID])
      assert.equal(saved.schedules[1]?.oneShotDueAt, due)
      const id = saved.schedules[1]!.automationID!
      assert.deepEqual(new Set(h.automations.keys()), new Set(["foreign", "unrelated", id]))
      assert.equal(h.automations.get(id)?.sessionID, saved.sessionID)
      assert.deepEqual(h.automations.get(id)?.trigger, { type: "at", at: new Date(due).toISOString() })
      assert.equal(attempts, fault.includes("refused delete") ? 2 : 1)
    } finally { release(); await h.dispose() }
  })

  const changes = [
    "confirmation", "batch", "batch during removal", "batch after snapshot", "batch unverified after snapshot",
    "replacement", "replacement during removal", "new identity",
  ]
  for (const change of changes) for (const native of [true, false]) {
    it(`rechecks a concurrent ${change} when moving a coordinator (native: ${native})`, async () => {
      let now = Date.UTC(2026, 11, 12, 14)
      const { h, store, tick } = await fixture({ now: () => now })
      try {
        const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
        const rule: MissionScheduleV3 = { ...daily, trigger: { type: "at", at: new Date(now + 60_000).toISOString() } }
        const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [rule] })
        h.sessions.get(child.sessionID!)!.parentID = parent.sessionID
        const old = child.schedules[0]!.automationID!
        const active = h.automations.get(old)!
        const batch = change.startsWith("batch")
        const later: MissionScheduleV3 = { ...rule, id: "later", trigger: { type: "at", at: "in 2 minutes" } }
        await store.update(child.id, undefined, cur => ({ ...cur, schedules: batch ? [rule, later] : [rule] }))
        const due = now + 181_234
        const publish = async () => {
          const replacement = !batch && change !== "confirmation"
          const automationID = replacement ? "aut_user" : old
          const schedule = change.startsWith("replacement") ? daily : rule
          if (change === "new identity") h.automations.delete(old)
          if (replacement) h.automations.set(automationID, { ...active, id: automationID, trigger: schedule.trigger })
          const schedules = [{ ...schedule, automationID }]
          if (batch) {
            const action = active.action as { args: Record<string, string> }
            const registration = {
              ...active, id: "aut_later", trigger: later.trigger, nextDueAt: DateTime.makeUnsafe(due),
              action: { ...action, args: { ...action.args, scheduleID: later.id } },
            }
            if (change !== "batch unverified after snapshot") h.automations.set(registration.id, registration)
            schedules.push({ ...later, automationID: registration.id, oneShotDueAt: due })
          }
          await store.update(child.id, undefined, cur => ({ ...cur, schedules }))
        }
        if (change.endsWith("after snapshot")) {
          const api = h.ctx.experimental.automation, list = api.list
          Object.assign(api, { list: () => list().pipe(Effect.tap(rows => {
            if (rows.length || !h.deletedAutomations.includes(old)) return Effect.void
            Object.assign(api, { list })
            return Effect.promise(publish)
          })) })
        } else if (change.endsWith("during removal")) {
          const api = h.ctx.experimental.automation, remove = api.delete
          Object.assign(api, { delete: (args: Parameters<typeof remove>[0]) => {
            Object.assign(api, { delete: remove })
            return Effect.promise(publish).pipe(Effect.andThen(remove(args)))
          } })
        } else {
          const create = h.ctx.session.create
          Object.assign(h.ctx.session, { create: (args: Parameters<typeof create>[0]) =>
            create(args).pipe(Effect.tap(() => Effect.promise(publish))) })
        }
        now += 60_000
        const result = await tick(child, rule.id, native ? old : undefined)
        const saved = (await store.get(child.id))!
        if (change === "batch unverified after snapshot") {
          assert.equal(result.outcome, "skipped")
          assert.equal(saved.sessionID, child.sessionID)
          assert.equal(saved.schedules[1]?.automationID, "aut_later")
          assert.deepEqual(h.deletedAutomations, [old])
          assert.equal(h.prompts.length, 0)
        } else if (change === "confirmation" || batch) {
          assert.equal(result.outcome, "fired")
          assert.notEqual(saved.sessionID, child.sessionID)
          assert.deepEqual(h.prompts.map(p => p.sessionID), [saved.sessionID])
          if (batch) {
            assert.deepEqual(h.deletedAutomations, [old, "aut_later"])
            assert.equal(saved.schedules[1]?.oneShotDueAt, due)
            assert.deepEqual([...h.automations.keys()], [saved.schedules[1]?.automationID])
            const live = h.automations.get(saved.schedules[1]!.automationID!)!
            assert.equal(live.sessionID, saved.sessionID)
            assert.deepEqual(live.trigger, { type: "at", at: new Date(due).toISOString() })
          }
        } else {
          assert.equal(result.outcome, "skipped")
          assert.equal(saved.sessionID, child.sessionID)
          assert.equal(saved.schedules[0]?.automationID, "aut_user")
          assert.ok(h.automations.has("aut_user"))
          assert.equal(h.prompts.length, 0)
        }
      } finally { await h.dispose() }
    })
  }

  for (const missing of [false, true]) it(`moves a sibling countdown at its exact deadline across restart (missing: ${missing})`, async () => {
    let now = Date.UTC(2026, 11, 12, 14)
    const due = now + 121_234
    const { h, store, tick, finish, restart } = await fixture({ now: () => now })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
      const first = { ...daily, trigger: { type: "at", at: "in 1 minute" } }
      const later = { ...daily, id: "later", trigger: { type: "at", at: "in 2 minutes", tz: "UTC" } }
      const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [first, later] })
      h.sessions.get(child.sessionID!)!.parentID = parent.sessionID
      Object.assign(h.automations.get(child.schedules[1]!.automationID!)!, { nextDueAt: DateTime.makeUnsafe(due) })
      now += 60_000
      assert.equal((await tick(child, first.id, child.schedules[0]!.automationID)).outcome, "fired")
      const moved = (await store.get(child.id))!
      const id = moved.schedules[1]!.automationID!
      assert.deepEqual(h.automations.get(id)?.trigger, { ...later.trigger, at: new Date(due).toISOString() })
      assert.deepEqual(moved.schedules[1]?.trigger, later.trigger)
      await finish(moved)
      if (missing) h.automations.delete(id)
      now = due - 1
      await restart()
      const restored = (await store.get(child.id))!
      const current = restored.schedules[1]!.automationID!
      assert.equal(current === id, !missing)
      assert.deepEqual(h.automations.get(current)?.trigger, { ...later.trigger, at: new Date(due).toISOString() })
      assert.equal(restored.schedules[1]?.oneShotDueAt, due)
      assert.equal((await tick(restored, later.id, current)).outcome, "skipped")
      now = due
      if (missing) assert.equal((await tick(restored, later.id, id)).outcome, "skipped")
      assert.equal((await tick(restored, later.id, current)).outcome, "fired")
      assert.equal((await tick(restored, later.id, current)).outcome, "skipped")
    } finally { await h.dispose() }
  })

  for (const autonomous of [true, false]) {
    it(`availability: retries the migrated coordinator's parent read before its only launch (autonomous: ${autonomous})`, async () => {
      let now = Date.UTC(2026, 11, 12, 14), parentKey = "", session = "", observed = false, fault = false
      const { h, store, tick } = await fixture({ autonomous, now: () => now,
        failSessionGet: id => { if (id === session) observed = true; return false },
        failStorageGet: key => {
          if (!observed || fault || !key.endsWith(parentKey)) return false
          fault = true
          return true
        } })
      try {
        const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
        const rule = { ...daily, trigger: { type: "at", at: "in 1 minute" } }
        const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [rule] })
        assert.equal((await store.get(child.id))!.nativeParentSessionID, undefined)
        const count = h.sessions.size, origin = child.schedules[0]!.automationID!
        h.sessions.get(child.sessionID!)!.parentID = parent.sessionID
        assert.ok(h.automations.delete(origin))
        now += 60_000
        parentKey = `/${parent.id}`
        session = child.sessionID!
        const result = await tick(child, rule.id, origin)
        assert.ok(fault)
        assert.equal(result.outcome, "fired", result.reason)
        const moved = (await store.get(child.id))!
        assert.notEqual(moved.sessionID, session)
        assert.equal(h.sessions.size, count + 1)
        assert.equal((await store.get(parent.id))!.nodes[0]!.sessionID, moved.sessionID)
        assert.equal((await tick(moved, rule.id, origin)).outcome, "skipped")
        assert.deepEqual([moved.launches, moved.runs[0]?.id, moved.schedules[0]?.lastTickAt], [1, result.runID, now])
        assert.deepEqual(h.prompts.map(p => p.sessionID), [moved.sessionID])
        assert.equal(h.commands.length, Number(!autonomous))
        assert.equal(h.automations.size, 0)
      } finally { await h.dispose() }
    })
  }

  for (const date of ["absolute", "relative"]) for (const receipt of [true, false]) {
    it(`keeps a migrated coordinator reachable until its ${date} one-shot fires after startup (receipt: ${receipt})`, async () => {
      let now = Date.UTC(2026, 11, 12, 14)
      const due = now + 60_000
      const { h, store, restart, tick } = await fixture({ now: () => now })
      try {
        const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
        const at = date === "absolute" ? new Date(due).toISOString() : "in 1 minute"
        const rule: MissionScheduleV3 = { ...daily, trigger: { type: "at", at } }
        const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [rule] })
        h.sessions.get(child.sessionID!)!.parentID = parent.sessionID
        const origin = child.schedules[0]!.automationID!
        if (!receipt) {
          Object.assign(h.automations.get(origin)!, { time: { created: DateTime.makeUnsafe(now) } })
          await store.update(child.id, undefined, cur => ({ ...cur, schedules: [rule] }))
        }
        now = due - 1
        await restart()
        const waiting = (await store.get(child.id))!
        assert.equal(waiting.sessionID, child.sessionID)
        assert.equal(waiting.schedules[0]?.automationID, origin)
        assert.equal((await tick(child, rule.id, origin)).outcome, "skipped")
        now = due
        const sent = h.prompts.length
        assert.equal((await tick(child, rule.id, origin)).outcome, "fired")
        const moved = (await store.get(child.id))!
        assert.notEqual(moved.sessionID, child.sessionID)
        assert.equal(moved.schedules[0]?.lastTickAt, due)
        assert.equal((await tick(moved, rule.id, origin)).outcome, "skipped")
        assert.deepEqual(h.prompts.slice(sent).map(p => p.sessionID), [moved.sessionID])
        assert.equal(h.automations.size, 0)
      } finally { await h.dispose() }
    })
  }

  for (const mode of ["replaced", "duplicate", "before receipt", "one-shot", "relative before receipt"]) {
    it(`admits only the calling automation bound to the schedule (${mode})`, async () => {
      let now = Date.UTC(2026, 11, 12, 14)
      const { h, store, tick } = await fixture({ now: () => now })
      try {
        const old = { ...daily, trigger: { type: "every", every: "2 hours" } }
        const root: MissionDocV3 = await h.callRpc("create", { ...input, schedules: [old] })
        const prior = root.schedules[0]!.automationID!
        const obsolete = h.automations.get(prior)!
        const once = mode === "one-shot" || mode === "relative before receipt"
        const rule: MissionScheduleV3 = once ? { ...daily, trigger: { type: "at", at: "in 10 minutes" } } : daily
        const updated: MissionDocV3 = await h.callRpc("update", { missionID: root.id, schedules: [rule] })
        const active = updated.schedules[0]!.automationID!
        assert.notEqual(active, prior)
        if (mode === "duplicate") h.automations.set(prior, obsolete)
        if (mode.endsWith("before receipt")) {
          Object.assign(h.automations.get(active)!, { time: { created: DateTime.makeUnsafe(now) } })
          await store.update(root.id, undefined, cur => ({ ...cur, schedules: [rule] }))
        }
        if (once) now += 600_000
        if (mode === "one-shot") h.automations.delete(active)
        assert.equal((await tick(root, daily.id, prior)).outcome, "skipped")
        assert.equal((await store.get(root.id))?.schedules[0]?.lastTickAt, undefined)
        assert.equal(h.prompts.length, 0)
        if (!once) now = Date.UTC(2026, 11, 13, 9)
        assert.equal((await tick(root, daily.id, active)).outcome, "fired")
        if (once) assert.equal((await tick(root, daily.id, active)).outcome, "skipped")
        assert.equal(h.prompts.length, 1)
      } finally { await h.dispose() }
    })
  }

  for (const bound of [true, false]) it(`rechecks the calling automation after a slow condition (bound: ${bound})`, async () => {
    let entered!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { entered = resolve })
    const wait = new Promise<void>(resolve => { release = resolve })
    const { h, store, tick } = await fixture({
      runGit: async () => { entered(); await wait; return "a".repeat(40) },
    })
    try {
      const rule = { ...daily, conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] }
      const root: MissionDocV3 = await h.callRpc("create", { ...input, schedules: [rule] })
      const old = root.schedules[0]!.automationID!
      if (!bound) await store.update(root.id, undefined, cur => ({
        ...cur, schedules: [{ ...cur.schedules[0]!, automationID: undefined }],
      }))
      const pending = tick(root, daily.id, old)
      await started
      const active = "aut_next"
      h.automations.set(active, { ...h.automations.get(old)!, id: active })
      h.automations.delete(old)
      if (bound) await store.update(root.id, undefined, cur => ({
        ...cur, schedules: [{ ...cur.schedules[0]!, automationID: active }],
      }))
      release()
      assert.equal((await pending).outcome, "skipped")
      assert.equal((await store.get(root.id))?.schedules[0]?.checkpoints, undefined)
      assert.equal((await tick(root, daily.id, active)).outcome, "waiting")
    } finally { release(); await h.dispose() }
  })

  it("admits ticks in receipt order even if the second cadence check finishes first", async () => {
    let entered!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { entered = resolve })
    const wait = new Promise<void>(resolve => { release = resolve })
    const { h, tick } = await fixture()
    try {
      const other = { ...daily, id: "sch_other" }
      const root: MissionDocV3 = await h.callRpc("create", { ...input, schedules: [daily, other] })
      const api = h.ctx.experimental.automation, list = api.list
      Object.assign(api, { list: () => {
        Object.assign(api, { list })
        entered()
        return Effect.promise(() => wait).pipe(Effect.andThen(list()))
      } })
      const first = tick(root)
      await started
      const second = tick(root, other.id)
      await setImmediate()
      release()
      assert.equal((await first).outcome, "fired")
      assert.equal((await second).reason, "already-running")
      assert.equal(h.prompts.length, 1)
    } finally { release(); await h.dispose() }
  })

  for (const change of ["conflict", "slow inventory", "early date", "early countdown", "replacement", "re-registration"]) {
    it(`rejects a queued tick after a ${change} while a shell finishes`, async () => {
      let now = Date.UTC(2026, 11, 12, 14)
      let entered!: () => void, release!: () => void
      const started = new Promise<void>(resolve => { entered = resolve })
      const wait = new Promise<void>(resolve => { release = resolve })
      let resume!: () => void
      const delayed = new Promise<void>(resolve => { resume = resolve })
      const { h, store, tick } = await fixture({
        now: () => now, runShell: async () => { entered(); await wait; return { exitCode: 0, output: "done" } },
      })
      try {
        const shell = { ...daily, id: "sch_shell", kind: "shell", command: "fake", trigger: { type: "every", every: "2 hours" } }
        const once = change.startsWith("early")
        const at = change === "early date" ? new Date(now + 15_000).toISOString() : "in 15 seconds"
        const rule = once ? { ...daily, trigger: { type: "at", at } } : daily
        const root: MissionDocV3 = await h.callRpc("create", { ...input, schedules: [rule, shell] })
        const good = root.schedules[0]!.automationID!
        const first = tick(root, shell.id)
        await started
        if (change === "conflict" || change === "slow inventory" || once) h.automations.set("aut_stale", {
          ...h.automations.get(good)!, id: "aut_stale", trigger: shell.trigger,
        })
        if (change === "slow inventory") {
          const api = h.ctx.experimental.automation, list = api.list
          Object.assign(api, { list: () => {
            Object.assign(api, { list })
            return Effect.promise(() => delayed).pipe(Effect.andThen(list()))
          } })
        }
        const queued = tick(root)
        await setImmediate()
        if (change === "replacement") await h.callRpc("update", {
          missionID: root.id, schedules: [{ ...daily, kind: "prompt", prompt: "New" }, shell],
        })
        if (change === "re-registration") h.automations.delete(good)
        now += 30_000
        const due = once ? tick(root) : undefined
        release()
        assert.equal((await first).outcome, "fired")
        resume()
        assert.equal((await queued).outcome, "skipped")
        if (due) {
          assert.equal((await due).outcome, "fired")
          assert.equal((await tick(root)).outcome, "skipped")
          assert.equal(h.prompts.length, 1)
          return
        }
        assert.equal((await store.get(root.id))?.launches, 1)
        assert.equal(h.prompts.length, 0)
        const saved = (await store.get(root.id))!.schedules
        assert.equal(saved[0]!.automationID === good, change !== "re-registration")
        assert.deepEqual(new Set(h.automations.keys()), new Set(saved.map(s => s.automationID)))
        now = Date.UTC(2026, 11, 13, 9)
        assert.equal((await tick(root)).outcome, "fired")
        assert.equal(h.prompts.length, 1)
      } finally { release(); resume(); await h.dispose() }
    })
  }

  it("uses the time before the owning session read for a one-shot tick", async () => {
    let now = Date.UTC(2026, 11, 12, 14)
    const { h, tick } = await fixture({ now: () => now })
    try {
      const once = { ...daily, trigger: { type: "at", at: new Date(now + 15_000).toISOString() } }
      const root: MissionDocV3 = await h.callRpc("create", { ...input, schedules: [once] })
      const { get } = h.ctx.storage
      Object.assign(h.ctx.storage, { get: (key: string) => {
        Object.assign(h.ctx.storage, { get })
        now += 30_000
        return get(key)
      } })
      assert.equal((await tick(root)).outcome, "skipped")
      assert.equal((await tick(root)).outcome, "fired")
      assert.equal(h.prompts.length, 1)
    } finally { await h.dispose() }
  })

  it("discards a recurring observation when another runtime retires its conflicting rule before admission", async () => {
    let entered!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { entered = resolve })
    const wait = new Promise<void>(resolve => { release = resolve })
    const { h, tick, restart, store } = await fixture({
      runGit: async () => { entered(); await wait; return "a".repeat(40) },
    })
    try {
      const rule = { ...daily, conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] }
      const root: MissionDocV3 = await h.callRpc("create", { ...input, schedules: [rule] })
      const pending = tick(root)
      await started
      const good = root.schedules[0]!.automationID!
      h.automations.set("aut_stale", {
        ...h.automations.get(good)!, id: "aut_stale", trigger: { type: "every", every: "2 hours" },
      })
      await restart()
      assert.deepEqual([...h.automations.keys()], [good])
      release()
      assert.equal((await pending).outcome, "skipped")
      assert.equal((await store.get(root.id))?.schedules[0]?.checkpoints, undefined)
      assert.equal((await tick(root)).outcome, "waiting")
    } finally { release(); await h.dispose() }
  })

  for (const shell of [false, true]) {
    it(`rejects a stale tick even when closing a missed ${shell ? "shell" : "coordinator"} pass removes its rule`, async () => {
      let now = Date.UTC(2026, 11, 12, 9), calls = 0
      const { h, store, tick } = await fixture({
        now: () => now, runShell: async () => ({ exitCode: 0, output: `result ${++calls}` }),
      })
      try {
        const schedule = shell ? { ...daily, kind: "shell", command: "fake" } : daily
        const root: MissionDocV3 = await h.callRpc("create", { ...input, schedules: [schedule] })
        if (shell) {
          const { set } = h.ctx.storage
          Object.assign(h.ctx.storage, {
            set: (...args: Parameters<typeof set>) => calls ? Effect.fail(new Error("lost result")) : set(...args),
          })
          await assert.rejects(tick(root), /lost result/)
          Object.assign(h.ctx.storage, { set })
        } else {
          assert.equal((await tick(root)).outcome, "fired")
          h.goals.set(root.sessionID!, { ...h.goals.get(root.sessionID!)!, status: "paused", reason: "Not making progress" })
          h.sessions.get(root.sessionID!)!.time = { idle: DateTime.makeUnsafe(now + 60_000) }
        }
        now = Date.UTC(2026, 11, 12, 14)
        const good = root.schedules[0]!.automationID!
        h.automations.set("aut_stale", {
          ...h.automations.get(good)!, id: "aut_stale", trigger: { type: "every", every: "2 hours" },
        })
        assert.equal((await tick(root)).outcome, "skipped")
        assert.deepEqual([...h.automations.keys()], [good])
        assert.deepEqual((await store.get(root.id))?.runs.map(r => r.status), ["failed"])
        assert.equal(calls + h.prompts.length, 1)
        now = Date.UTC(2026, 11, 13, 9)
        assert.equal((await tick(root)).outcome, "fired")
        assert.equal(calls + h.prompts.length, 2)
      } finally { await h.dispose() }
    })
  }

  for (const refusal of ["transient", "persistent", "no receipt", "stale receipt"]) {
    it(`never adopts a stale cadence after a removal refusal (${refusal})`, async () => {
      let now = Date.UTC(2026, 11, 12, 14)
      const { h, store, restart, tick } = await fixture({ now: () => now })
      try {
        const root: MissionDocV3 = await h.callRpc("create", input)
        const good = root.schedules[0]!.automationID!
        const stale = {
          ...h.automations.get(good)!, id: "aut_stale", time: { created: DateTime.makeUnsafe(1) },
          trigger: { type: "every", every: "2 hours" },
        }
        h.automations.set(stale.id, stale)
        const compatible = refusal === "transient" || refusal === "persistent"
        if (!compatible) {
          h.automations.delete(good)
          const automationID = refusal === "stale receipt" ? stale.id : undefined
          await store.update(root.id, undefined, cur => ({ ...cur, schedules: [{ ...daily, automationID }] }))
        }
        const api = h.ctx.experimental.automation, remove = api.delete
        let refused = false
        Object.assign(api, { delete: (args: Parameters<typeof remove>[0]) => {
          if (args.automationID !== stale.id || (refused && refusal === "transient")) return remove(args)
          refused = true
          return Effect.fail(new Error("Removal refused"))
        } })
        await restart()
        assert.ok(refused)
        assert.equal((await store.get(root.id))?.schedules[0]?.automationID, compatible ? good : undefined)
        assert.equal(h.automations.has(good), compatible)
        assert.equal(h.automations.has(stale.id), refusal !== "transient")
        assert.equal(h.automations.size, refusal === "persistent" ? 2 : 1)
        if (refusal !== "transient") {
          const before = await store.get(root.id)
          assert.equal((await tick(root)).outcome, "skipped")
          assert.deepEqual(await store.get(root.id), before)
          assert.equal(h.prompts.length, 0)
        }
        if (refusal === "persistent") {
          h.automations.delete(stale.id)
          h.automations.set("foreign", { ...stale, id: "foreign", sessionID: "ses_other" })
          now = Date.UTC(2026, 11, 13, 9)
          assert.equal((await tick(root)).outcome, "fired")
          assert.equal(h.prompts.length, 1)
          assert.deepEqual([...h.automations.keys()], [good, "foreign"])
        }
      } finally { await h.dispose() }
    })
  }

  for (const race of [
    "concurrent", "reversed", "lost receipt", "transient list", "transient delete", "lost delete",
    "edited", "relative", "prompt", "relative prompt", "relative lost receipt", "relative transient delete",
    "relative lost receipt transient delete", "relative lost delete",
  ]) {
    it(`converges registrations created across resume and startup (${race})`, async () => {
      const now = 1_800_000_000_000
      const { h, store, restart } = await fixture({ now: () => now })
      try {
        const relative = race.startsWith("relative"), prompt = race.endsWith("prompt")
        const normalize = (row: Automation.Info, created: number) => Object.assign(row, {
          time: { created: DateTime.makeUnsafe(created) },
          // Model a peer returning a native duration with its own creation
          // time even when Resume submitted the saved instant as ISO.
          ...(relative && (race === "relative" || prompt) && { trigger: schedule.trigger }),
          ...(race.startsWith("relative ") && !prompt && {
            trigger: { type: "at", at: new Date(created + 600_000).toISOString() },
            nextDueAt: DateTime.makeUnsafe(created + 600_000),
          }),
        })
        const schedule: MissionScheduleV3 = relative ? { ...daily, trigger: { type: "at", at: "in 10 minutes" } } : daily
        const root = await h.callRpc("create", { ...input, schedules: [schedule] })
        const child = await h.callRpc("create", { ...input, parentID: root.id })
        const control = (action: string) => h.callRpc("control", { missionID: root.id, action })
        await control("pause")
        const api = h.ctx.experimental.automation
        const { create, list, delete: remove } = api
        let attempts = 0, peer = "", local = "", failList = false, deletes = 0
        const replacement = { ...daily, trigger: { type: "every" as const, every: "2 hours" } }
        Object.assign(api, {
          create: (args: Parameters<typeof create>[0]) => {
            if (args.sessionID !== root.sessionID) return create(args)
            attempts++
            return Effect.promise(async () => {
              const prior = await Effect.runPromise(create(race === "edited" ? { ...args, trigger: replacement.trigger } : args))
              peer = prior.id
              normalize(prior, now - 1000)
              if (race === "edited" || relative || prompt) {
                await store.update(root.id, undefined, cur => ({
                  ...cur, schedules: [race === "edited" ? { ...replacement, automationID: peer }
                    : { ...schedule, automationID: peer, ...(prompt && { kind: "prompt", prompt: "Check" }),
                      ...(relative && { oneShotDueAt: now + 599_000 }) }],
                }))
              }
              h.automations.set("unrelated", { ...h.automations.get(peer)!, id: "unrelated", sessionID: "ses_other" })
              failList = race === "transient list"
            }).pipe(Effect.andThen(create(args)), Effect.flatMap(rule => {
              normalize(rule, race === "relative prompt" ? now - 2000 : now)
              if (race.includes("lost receipt")) return Effect.fail(new Error("Lost receipt"))
              local = rule.id
              return Effect.succeed(rule)
            }))
          },
          list: () => {
            if (failList) {
              failList = false
              return Effect.fail(new Error("Unavailable"))
            }
            return list().pipe(Effect.map(rules => race === "reversed" ? [...rules].reverse() : rules))
          },
          delete: (args: Parameters<typeof remove>[0]) => {
            deletes++
            if (race.endsWith("transient delete") && deletes === 1) return Effect.fail(new Error("Unavailable"))
            if (race.endsWith("lost delete")) return remove(args).pipe(Effect.andThen(Effect.fail(new Error("Lost receipt"))))
            return remove(args)
          },
        })
        await control("resume")
        const saved = (await store.get(root.id))!
        const linked = (await store.get(child.id))!
        assert.equal(saved.status, "idle")
        const winner = race === "relative prompt" ? local : peer
        assert.equal(saved.schedules[0]?.automationID, winner)
        if (race === "edited") assert.deepEqual(saved.schedules[0]?.trigger, replacement.trigger)
        if (prompt) assert.equal(saved.schedules[0]?.prompt, "Check")
        if (relative) assert.equal(saved.schedules[0]?.oneShotDueAt, now + (prompt ? 598_000 : 599_000))
        assert.deepEqual(new Set(h.automations.keys()), new Set([winner, "unrelated", linked.schedules[0]?.automationID]))
        assert.equal(deletes, race.endsWith("transient delete") ? 2 : 1)
        await restart()
        assert.equal(attempts, 1)
        assert.deepEqual((await store.get(root.id))?.schedules, saved.schedules)
      } finally { await h.dispose() }
    })
  }

  it("does not acknowledge an active schedule when the native service refused its creation", async () => {
    const { h, store } = await fixture()
    try {
      let attempts = 0
      const create = h.ctx.experimental.automation.create
      Object.assign(h.ctx.experimental.automation, {
        create: () => { attempts++; return Effect.fail(new Error("creation refused")) },
      })
      const doc: MissionDocV3 = await h.callRpc("create", input)
      assert.ok(attempts > 0)
      assert.equal(h.automations.size, 0)
      assert.equal(doc.status, "paused")
      assert.equal((await store.get(doc.id))?.schedules[0]?.lastOutcome, "failed")
      Object.assign(h.ctx.experimental.automation, { create })
      const { mission } = await h.callRpc("control", { missionID: doc.id, action: "resume" })
      assert.equal(mission.status, "idle")
      assert.deepEqual([...h.automations.keys()], [mission.schedules[0].automationID])
    } finally { await h.dispose() }
  })

  it("does not submit a consumed one-time trigger again when a sibling recurring rule resumes", async () => {
    const due = Date.UTC(2026, 11, 24, 9, 30)
    let now = due - 600_000
    const { h, tick, finish, restart } = await fixture({ now: () => now })
    try {
      // OpenCode's relative `at` is measured from creation, so registering it again sets a new future date.
      const once = { ...daily, id: "sch_once", name: "Once", trigger: { type: "at", at: "in 10 minutes", tz: "UTC" } }
      const m: MissionDocV3 = await h.callRpc("create", { ...input, schedules: [once, daily] })
      now = due
      assert.equal((await tick(m, once.id)).outcome, "fired")
      await finish(m)
      now += 60_000
      await h.callRpc("control", { missionID: m.id, action: "pause" })
      const created: string[] = []
      const api = h.ctx.experimental.automation, create = api.create
      Object.assign(api, { create: (args: Parameters<typeof create>[0]) => {
        created.push(args.trigger.type)
        return create(args)
      } })
      await h.callRpc("control", { missionID: m.id, action: "resume" })
      await restart()
      assert.deepEqual(created, ["cron"])
      assert.equal(h.automations.size, 1)
      await h.callRpc("update", {
        missionID: m.id, schedules: [{ ...once, trigger: { ...once.trigger, at: "in 20 minutes" } }, daily],
      })
      assert.deepEqual(created, ["cron", "at"])
    } finally { await h.dispose() }
  })

  it("keeps the most recent 30 runs in order after the 31st launch and restart", async () => {
    const { h, tick, finish, restart, store } = await fixture()
    try {
      const m: MissionDocV3 = await h.callRpc("create", input)
      const admitted: string[] = []
      for (let i = 0; i <= MISSION_MAX_RUNS; i++) {
        const run = await tick(m)
        assert.equal(run.outcome, "fired")
        admitted.push(run.runID)
        await finish(m)
      }
      await restart()
      assert.equal(new Set(admitted).size, MISSION_MAX_RUNS + 1)
      assert.deepEqual((await store.get(m.id))?.runs.map(r => r.id), admitted.slice(1))
    } finally { await h.dispose() }
  })

  it("lets a new passage declare the same task after its predecessor completed", async () => {
    const { h, tick, finish, store } = await fixture()
    try {
      const m: MissionDocV3 = await h.callRpc("create", input)
      const scan = (sessionID: string) => h.callTool("mission_task", { action: "create", key: "scan", sessionID }, m.sessionID!)
      const first = await tick(m)
      const previous = (await scan("ses_old")).mission.nodes[0]
      const { report } = await h.callTool("mission_report", {
        taskKey: "scan", outcome: "completed", summary: "Previous result", evidence: ["log"], artifact: { count: 1 },
      }, "ses_old")
      await finish(m)
      assert.equal((await store.get(m.id))?.reports[0]?.nodeKey, "scan")
      assert.equal((await tick(m)).outcome, "fired")
      const plan: MissionDocV3 = (await scan("ses_new")).mission
      assert.notEqual(plan.nodes[0]?.id, previous.id)
      assert.deepEqual([plan.nodes[0]?.status, plan.nodes[0]?.summary], ["ready", undefined])
      assert.deepEqual([plan.runs[0]?.id, plan.runs[0]?.summary], [first.runID, "Done"])
      assert.deepEqual(plan.reports[0], { ...report, nodeKey: `${previous.id}:scan` })
      await assert.rejects(h.callTool("mission_report", { outcome: "failed", summary: "Late" }, "ses_old"))
      await h.callTool("mission_report", { outcome: "completed", summary: "New result" }, "ses_new")
      const current = await store.get(m.id)
      assert.deepEqual(current?.reports.filter(r => r.nodeKey === "scan").map(r => r.summary), ["New result"])
    } finally { await h.dispose() }
  })

  it("preserves children, open tasks and their prerequisites when retiring a previous plan", async () => {
    const { h, tick, finish, store } = await fixture()
    try {
      const m: MissionDocV3 = await h.callRpc("create", input)
      await tick(m)
      const task = (key: string, status: string, blockedBy: string[] = []) =>
        h.callTool("mission_task", { action: "create", key, status, blockedBy }, m.sessionID!)
      await task("base", "completed")
      await task("build", "completed", ["base"])
      await task("live", "running", ["build"])
      await task("old", "cancelled")
      const child = await h.callRpc("create", { title: "Child", objective: "Check", parentID: m.id })
      await finish(m)
      const before = await store.get(m.id)
      assert.equal((await tick(m)).outcome, "fired")
      const after = await store.get(m.id)
      assert.deepEqual(after?.nodes, before?.nodes.filter(n => n.key !== "old"))
      assert.equal((await store.get(child.id))?.parentID, m.id)
    } finally { await h.dispose() }
  })

  it("keeps capacity for new work after a previous launch filled its plan", async () => {
    const { h, tick, finish } = await fixture()
    try {
      const m: MissionDocV3 = await h.callRpc("create", input)
      await tick(m)
      for (let i = 1; i <= MISSION_MAX_NODES; i++) {
        await h.callTool("mission_task", { action: "create", key: `done_${i}`, status: "completed" }, m.sessionID!)
      }
      await finish(m)
      assert.equal((await tick(m)).outcome, "fired")
      const result = await h.callTool("mission_task", { action: "create", key: "new_work" }, m.sessionID!)
      assert.ok(result.assignment)
    } finally { await h.dispose() }
  })

  it("ends the running parent link when a child completes at idle without a final report", async () => {
    const { h, tick, store } = await fixture()
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Follow" })
      const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id })
      await tick(child)
      await h.callTool("mission_report", { outcome: "progress", summary: "Working" }, child.sessionID!)
      const link = async () => (await store.get(parent.id))?.nodes[0]?.status
      assert.equal(await link(), "running")
      h.goals.set(child.sessionID!, { ...h.goals.get(child.sessionID!)!, status: "complete" })
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: child.sessionID!, background: [] }))
      const ended = await store.get(child.id)
      assert.deepEqual([ended?.status, ended?.runs.at(-1)?.status], ["idle", "completed"])
      assert.equal(await link(), "completed")
    } finally { await h.dispose() }
  })

  it("recovers a restart-paused pass after a transient refusal to resume", async () => {
    let refused = false
    const { h, tick, restart, store } = await fixture({ failGoalCommand: () => refused })
    try {
      const m: MissionDocV3 = await h.callRpc("create", input)
      await tick(m)
      h.goals.set(m.sessionID!, { ...h.goals.get(m.sessionID!)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON })
      refused = true
      await restart()
      assert.equal((await store.get(m.id))?.goal?.restartResumes, 0)
      refused = false
      assert.equal((await tick(m)).outcome, "skipped")
      const doc = await store.get(m.id)
      assert.equal(h.goals.get(m.sessionID!)?.status, "active")
      assert.equal(doc?.goal?.restartResumes, 1)
      assert.equal(doc?.runs.length, 1)
      assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    } finally { await h.dispose() }
  })

  it("does not consume an event or run a command when unloaded during observation", async () => {
    let reading!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { reading = resolve })
    const resume = new Promise<void>(resolve => { release = resolve })
    let first = true, calls = 0
    const { h, store, tick } = await fixture({
      runGit: async () => {
        if (first) { first = false; return "a".repeat(40) }
        reading()
        await resume
        return "b".repeat(40)
      },
      runShell: async () => { calls++; return { exitCode: 0, output: "done" } },
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        ...input, schedules: [{ ...daily, kind: "shell", command: "fake", conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] }],
      })
      assert.equal((await tick(m)).outcome, "waiting")
      const pending = tick(m).catch(() => undefined)
      await started
      await h.dispose()
      release()
      await pending
      const after = await store.get(m.id)
      assert.deepEqual([calls, after?.runs.length, after?.schedules[0]?.checkpoints?.[0]?.fingerprint], [0, 0, "a".repeat(40)])
    } finally { release(); await h.dispose() }
  })
})

describe("continuity from v2 documents and calendar slots", () => {
  const legacy = { title: "Check", objective: "Check", template: "custom" }
  const cron = { kind: "cron", expression: "0 9 * * *", zone: "UTC" }
  const now = Date.UTC(2026, 11, 24, 9)
  const saved = { id, version: 1, projectID: project, projectCanonical: directory, state: "running", firstPlayedAt: now - 60_000 }

  it("reconciles an active recurring document without an existing coordinator", async () => {
    const data = new Map<string, Schema.Json>()
    data.set(docKey, { ...saved, configuration: { ...legacy, launch: { when: [cron] } } })
    const { h, store, restart } = await fixture({ storageData: data })
    try {
      await restart()
      const m = await store.get(id)
      assert.equal(m?.status, "idle")
      assert.ok(m.schedules[0]?.enabled)
      assert.ok(m.sessionID && h.automations.get(m.schedules[0].automationID!)?.sessionID === m.sessionID,
        "enabled schedule has no coordinator-bound Automation")
    } finally { await h.dispose() }
  })

  const ends = { at: null, maxLaunches: null, afterMs: null }
  const barriers: [string, Schema.Json, Record<string, Schema.Json>][] = [
    ["unresolved outcome", { when: [cron] }, {
      blocked: "ended-without-report", launchedCount: 1, settledCount: 1,
      history: [{ id: "psg_old", createdAt: now - 50_000, admittedAt: now - 49_000, settledAt: now - 40_000, outcome: "ended-without-report" }],
    }],
    ["passed end date", { timing: cron, condition: null, ends: { ...ends, at: now - 1 } }, { slotEndsAt: now - 1 }],
    ["exhausted budget", { timing: cron, condition: null, ends: { ...ends, maxLaunches: 2 } }, { launchedCount: 2 }],
    ["future one-time delay", { timing: { kind: "in", delayMs: 120_000 }, condition: null, ends }, { oneShotAt: now + 90_000 }],
  ]
  for (const [label, policy, fields] of barriers) {
    it(`does not launch early or past a barrier on restart: ${label}`, async () => {
      const data = new Map<string, Schema.Json>()
      data.set(docKey, { ...saved, ...fields, configuration: { ...legacy, coordinatorSessionID: sid, launch: policy } })
      const { h, restart, store } = await fixture({ storageData: data, now: () => now })
      try {
        h.sessions.set(sid, { id: sid, title: "Saved", projectID: project })
        await restart()
        const doc = await store.get(id)
        assert.ok(doc)
        if (typeof fields.oneShotAt === "number") {
          const rule = doc.schedules[0]
          assert.ok(rule?.trigger.type === "at" && rule.automationID)
          assert.equal(Date.parse(rule.trigger.at), fields.oneShotAt)
          assert.deepEqual(h.automations.get(rule.automationID)?.trigger, rule.trigger)
        } else {
          assert.equal(h.automations.size, 0)
        }
        assert.deepEqual({
          commands: h.commands.length, active: doc.runs.filter(r => r.status === "running").map(r => r.trigger),
        }, { commands: 0, active: [] })
      } finally { await h.dispose() }
    })
  }

  it("preserves the instant of an unconsumed v2 numeric date", async () => {
    const data = new Map<string, Schema.Json>()
    const at = now + 600_000
    const launch = { timing: { kind: "at", at, zone: "Europe/Paris" }, condition: null, ends }
    data.set(docKey, { ...saved, oneShotAt: at, configuration: { ...legacy, coordinatorSessionID: sid, launch } })
    const { h, restart, store } = await fixture({ storageData: data, now: () => now })
    try {
      h.sessions.set(sid, { id: sid, title: "Saved", projectID: project })
      await restart()
      const doc = await store.get(id)
      assert.equal(doc?.status, "idle")
      assert.equal(h.commands.length, 0)
      const trigger = doc.schedules[0]?.trigger
      assert.ok(trigger?.type === "at")
      assert.equal(Date.parse(trigger.at), at)
    } finally { await h.dispose() }
  })

  // v2 kept the current launch separately and only moved it into history on the next launch.
  const condition = { directory, kind: "branch-commits", ref: "refs/heads/main" }
  async function importCalendar(h: MockHarness, source = condition) {
    h.storageData.delete(missionMigratedKey(token))
    h.storageData.set(`codenomad-missions/calendar-v1/${token}/cal_saved`, {
      version: 1, coordinatorSessionID: sid, launches: 2,
      launched: { automationID: "aut_saved", run: 2, at: now - 100, missionID: id, outcome: "failed" },
      history: [{ at: now - 500, missionID: "msn_before", outcome: "completed" }],
      checkpoints: [{
        key: stableToken(JSON.stringify(source), 64), kind: condition.kind,
        placementDigest: "c".repeat(64), value: { oid: "a".repeat(40) },
      }],
    })
    await migrateLegacyMissionsV2ToV3(storage(h), project, directory, () => now, async () => [{
      id: Automation.ID.make("aut_saved"), projectID: ProjectID.make(project), directory,
      sessionID: Session.ID.make(`ses_cn_schedule_calendar_${token}`),
      name: legacy.title, status: "active", tz: "UTC", trigger: { type: "cron", cron: cron.expression },
      action: {
        type: "code", code: "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }",
        args: { ...legacy, calendar: "cal_saved", when: [condition] },
      },
    }])
    h.sessions.set(sid, { id: sid, title: legacy.title, projectID: project })
  }

  it("retains the latest settled launch in addition to the earlier history", async () => {
    const { h, store, restart } = await fixture()
    try {
      await importCalendar(h)
      await restart()
      const doc = await store.get(id)
      assert.equal(doc?.status, "idle")
      assert.deepEqual(doc.runs.map(r => [r.startedAt, r.status]), [[now - 500, "completed"], [now - 100, "failed"]])
    } finally { await h.dispose() }
  })

  it("does not silently consume a branch change across migration as a new baseline", async () => {
    const { h, store, restart, tick } = await fixture({ runGit: async () => "b".repeat(40) })
    try {
      await importCalendar(h)
      await restart()
      const doc = await store.get(id)
      assert.ok(doc)
      assert.equal(doc.schedules[0]?.checkpoints?.[0]?.fingerprint, "a".repeat(40))
      assert.equal((await tick(doc, "cal:cal_saved")).outcome, "fired")
      assert.equal((await store.get(id))?.schedules[0]?.checkpoints?.[0]?.fingerprint, "b".repeat(40))
    } finally { await h.dispose() }
  })

  it("does not transfer a different checkout's checkpoint for the same ref", async () => {
    const { h, store, restart, tick } = await fixture({ runGit: async () => "b".repeat(40) })
    try {
      await importCalendar(h, { ...condition, directory: "/repo/other" })
      await restart()
      const doc = await store.get(id)
      assert.ok(doc)
      assert.equal((await tick(doc, "cal:cal_saved")).outcome, "waiting")
    } finally { await h.dispose() }
  })
})

describe("forge coverage", () => {
  it("includes GitLab releases, issues and merge requests in all, without replay", async () => {
    const source = { provider: "gitlab", host: "gitlab.com", repository: "org/repo", kind: "repository-activity" } as const
    const feeds = new Map<string, unknown[]>()
    const deps: EventEvaluatorDeps = { forge: { openRepository: async () => ({
      status: "ok", repository: { ...source, path: source.repository, webUrl: "https://gitlab.com/org/repo", access: "cli" },
      transport: { access: "cli", request: async endpoint => ({
        status: 200, headers: new Map(),
        body: JSON.stringify(feeds.get(endpoint.split("?")[0]!) ?? []),
      }) },
    }) } }
    for (const activity of ["releases", "all"] as const) {
      feeds.clear()
      const rules = [{ ...source, activity }]
      let result = await evaluateConditions(rules, directory, [], deps)
      assert.equal(result.status, "unchanged")
      for (const feed of ["releases", "issues", "merge_requests"]) {
        const id = feed === "releases" ? { tag_name: "v1" } : { iid: 1 }
        feeds.set(`projects/org%2Frepo/${feed}`, [{ ...id, created_at: "2026-01-01T10:00:00Z" }])
        result = await evaluateConditions(rules, directory, result.checkpoints, deps)
        assert.equal(result.status, activity === "all" || feed === "releases" ? "changed" : "unchanged", `${activity}: ${feed}`)
        assert.equal((await evaluateConditions(rules, directory, result.checkpoints, deps)).status, "unchanged")
      }
    }
  })

  it("finds the matching new PR behind 25 newer PRs by another author", async () => {
    const rules = [{ kind: "github-pull-request", repository: "org/repo", author: "alice" }] as const
    let rows: { number: number; user: { login: string }; created_at: string; updated_at: string }[] = []
    const pages: number[] = []
    const deps: EventEvaluatorDeps = { githubTransport: () => ({
      access: "cli",
      request: async endpoint => {
        assert.ok(endpoint.startsWith("repos/org/repo/pulls?"))
        const query = new URL(endpoint, "https://example.invalid").searchParams
        const size = Number(query.get("per_page") ?? 30), page = Number(query.get("page") ?? 1), start = (page - 1) * size
        pages.push(page)
        const headers = new Map([["date", rows.length ? "2026-01-01T11:00:00Z" : "2026-01-01T10:00:00Z"]])
        if (rows.length > start + size) headers.set("link", `<https://example.invalid/?page=${page + 1}>; rel="next"`)
        return { status: 200, headers, body: JSON.stringify(rows.slice(start, start + size)) }
      },
    }) }
    const first = await evaluateConditions(rules, directory, [], deps)
    assert.equal(first.status, "unchanged")
    rows = Array.from({ length: 26 }, (_, i) => {
      const at = new Date(Date.UTC(2026, 0, 1, 10, 26 - i)).toISOString()
      return { number: 26 - i, user: { login: i === 25 ? "alice" : "bob" }, created_at: at, updated_at: at }
    })
    const second = await evaluateConditions(rules, directory, first.checkpoints, deps)
    assert.equal(second.status, "changed")
    assert.deepEqual(pages, [1, 1, 2])
    assert.equal((await evaluateConditions(rules, directory, second.checkpoints, deps)).status, "unchanged")

    pages.length = 0
    rows = Array.from({ length: 101 }, (_, i) => ({ ...rows[0]!, number: 127 - i }))
    const incomplete = await evaluateConditions(rules, directory, second.checkpoints, deps)
    assert.deepEqual(pages, [1, 2, 3, 4])
    assert.equal(incomplete.status, "unread")
    assert.deepEqual(incomplete.checkpoints, second.checkpoints)

    const busy = await evaluateConditions(rules, directory, [], deps)
    assert.equal(busy.status, "unchanged")
    rows.unshift({ ...rows[0]!, number: 128, user: { login: "alice" } })
    assert.equal((await evaluateConditions(rules, directory, busy.checkpoints, deps)).status, "changed")
  })
})
