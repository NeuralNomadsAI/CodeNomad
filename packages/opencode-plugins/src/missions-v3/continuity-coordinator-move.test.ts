import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { MissionNativeBridge } from "./runtime-helpers"
import type { MissionDocV3, MissionScheduleV3 } from "./schema"
import { daily, fixture, input } from "./test-continuity"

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
})
