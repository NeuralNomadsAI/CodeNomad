import assert from "node:assert/strict"
import { describe, it } from "node:test"
import type { Goal } from "@opencode/schema/goal"
import { DateTime, Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import { adopt, daily, fixture, manual, sid } from "./test-continuity"

describe("goal release in adopted conversations", () => {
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
