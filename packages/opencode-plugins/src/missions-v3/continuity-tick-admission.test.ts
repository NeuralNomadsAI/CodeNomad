import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { setImmediate } from "node:timers/promises"
import type { Automation } from "@opencode/schema/automation"
import { DateTime, Effect } from "effect"
import type { MissionDocV3, MissionScheduleV3 } from "./schema"
import { daily, fixture, input } from "./test-continuity"

describe("continuity between launches", () => {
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
})
