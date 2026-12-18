import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { setImmediate } from "node:timers/promises"
import type { Goal } from "@opencode/schema/goal"
import { Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { waitUntil } from "./test-harness"
import { adopt, fixture, manual, sid } from "./test-continuity"

describe("goal release in adopted conversations", () => {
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
})
