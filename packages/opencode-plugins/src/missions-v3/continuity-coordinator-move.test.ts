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

  it("cleans up the unclaimed replacement session when coordinator move fails before any removal", async () => {
    const now = Date.UTC(2026, 11, 12, 14)
    const { h, store } = await fixture({ now: () => now })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
      const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [daily] })
      const oldSessionID = child.sessionID!
      const oldAutomationID = child.schedules[0]!.automationID!
      h.sessions.get(oldSessionID)!.parentID = parent.sessionID
      const initialSessionCount = h.sessions.size
      const api = h.ctx.experimental.automation, list = api.list
      let listCalls = 0
      Object.assign(api, {
        list: () => {
          listCalls++
          // Call 1 is requireScheduleInventory before session creation; call 2 is refresh() after session creation.
          return listCalls === 2 ? Effect.fail(new Error("Inventory unavailable")) : list()
        },
      })
      await assert.rejects(
        () => h.callRpc("control", { missionID: child.id, action: "start" }),
        /Could not verify native schedules/i,
      )
      assert.equal(h.removedSessions.length, 1)
      assert.notEqual(h.removedSessions[0], oldSessionID)
      assert.equal(h.sessions.size, initialSessionCount)
      assert.equal(h.sessions.has(h.removedSessions[0]!), false)
      assert.deepEqual(h.deletedAutomations, [])
      const saved = (await store.get(child.id))!
      assert.equal(saved.sessionID, oldSessionID)
      assert.equal(saved.status, "idle")
      assert.equal(saved.revision, child.revision)
      assert.equal(saved.schedules[0]?.automationID, oldAutomationID)
      assert.ok(h.automations.has(oldAutomationID))
    } finally { await h.dispose() }
  })

  for (const mode of ["refused delete", "lost delete ack"] as const) {
    it(`restores withdrawn rules and pins relative one-shot deadlines on mid-removal failure (${mode})`, async () => {
      let now = Date.UTC(2026, 11, 12, 14)
      const due1 = now + 121_234
      const due2 = now + 182_345
      const { h, store, tick } = await fixture({ now: () => now })
      try {
        const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
        const first: MissionScheduleV3 = { ...daily, id: "first", name: "First", trigger: { type: "at", at: "in 2 minutes", tz: "UTC" } }
        const second: MissionScheduleV3 = { ...daily, id: "second", name: "Second", trigger: { type: "at", at: "in 3 minutes", tz: "UTC" } }
        const created: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [first, second] })
        const oldSessionID = created.sessionID!
        const aut1 = created.schedules[0]!.automationID!
        const aut2 = created.schedules[1]!.automationID!
        h.sessions.get(oldSessionID)!.parentID = parent.sessionID
        Object.assign(h.automations.get(aut1)!, { nextDueAt: DateTime.makeUnsafe(due1) })
        Object.assign(h.automations.get(aut2)!, { nextDueAt: DateTime.makeUnsafe(due2) })
        // Clear stored oneShotDueAt so rollback must pin the deadlines captured from native inventory.
        const child = await store.update(created.id, undefined, cur => ({
          ...cur,
          schedules: cur.schedules.map(s => ({ ...s, oneShotDueAt: undefined })),
        }))
        const initialSessionCount = h.sessions.size
        const api = h.ctx.experimental.automation, { delete: remove, list } = api
        let failConfirmReads = 0
        Object.assign(api, {
          delete: (args: Parameters<typeof remove>[0]) => {
            if (args.automationID !== aut2) return remove(args)
            if (mode === "lost delete ack") {
              failConfirmReads = 2
              return remove(args).pipe(Effect.andThen(Effect.fail(new Error("Lost delete ack"))))
            }
            return Effect.fail(new Error("Delete refused"))
          },
          list: () => {
            if (failConfirmReads > 0) {
              failConfirmReads--
              return Effect.fail(new Error("Confirm inventory unavailable"))
            }
            return list()
          },
        })

        await assert.rejects(
          () => h.callRpc("control", { missionID: child.id, action: "start" }),
          /Mission calendar changed/i,
        )
        Object.assign(api, { delete: remove, list })

        assert.equal(h.removedSessions.length, 1)
        assert.notEqual(h.removedSessions[0], oldSessionID)
        assert.equal(h.sessions.size, initialSessionCount)

        const saved = (await store.get(child.id))!
        assert.equal(saved.sessionID, oldSessionID)
        assert.equal(saved.status, "idle")
        const s1 = saved.schedules.find(s => s.id === first.id)!
        const s2 = saved.schedules.find(s => s.id === second.id)!
        assert.equal(s1.oneShotDueAt, due1)
        assert.ok(s1.automationID && s1.automationID !== aut1)
        assert.ok((s1.generation ?? 0) > 0)
        assert.equal(h.automations.get(s1.automationID!)?.sessionID, oldSessionID)
        assert.deepEqual(h.automations.get(s1.automationID!)?.trigger, { ...first.trigger, at: new Date(due1).toISOString() })

        if (mode === "refused delete") {
          assert.equal(s2.automationID, aut2)
          assert.ok(h.automations.has(aut2))
        } else {
          assert.equal(s2.oneShotDueAt, due2)
          assert.ok(s2.automationID && s2.automationID !== aut2)
          assert.ok((s2.generation ?? 0) > 0)
          assert.equal(h.automations.get(s2.automationID!)?.sessionID, oldSessionID)
          assert.deepEqual(h.automations.get(s2.automationID!)?.trigger, { ...second.trigger, at: new Date(due2).toISOString() })
        }
        assert.equal(h.automations.size, 2)

        // The restored one-shot fires at its exact original deadline, never earlier and never under the withdrawn ID.
        now = due1 - 1
        assert.equal((await tick(saved, first.id, s1.automationID)).outcome, "skipped")
        now = due1
        assert.equal((await tick(saved, first.id, aut1)).outcome, "skipped")
        assert.equal((await tick(saved, first.id, s1.automationID)).outcome, "fired")
        const moved = (await store.get(child.id))!
        assert.notEqual(moved.sessionID, oldSessionID)
        assert.equal(moved.schedules.find(s => s.id === second.id)?.oneShotDueAt, due2)
      } finally { await h.dispose() }
    })
  }

  it("restores withdrawn rules and preserves fallback one-shot deadlines when the moving store update fails", async () => {
    const now = Date.UTC(2026, 11, 12, 14)
    const fallbackDue = now + 120_000
    const { h, store } = await fixture({ now: () => now })
    let entered!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { entered = resolve })
    const wait = new Promise<void>(resolve => { release = resolve })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
      const later: MissionScheduleV3 = { ...daily, id: "later", name: "Later", trigger: { type: "at", at: "in 2 minutes" } }
      const created: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [later, daily] })
      const oldSessionID = created.sessionID!
      h.sessions.get(oldSessionID)!.parentID = parent.sessionID
      h.automations.clear()
      const pending = await store.update(created.id, undefined, cur => ({ ...cur, schedules: [later, daily] }))
      const api = h.ctx.experimental.automation, { create, delete: remove } = api
      let last = "", calls = 0
      Object.assign(api, {
        create: (args: Parameters<typeof create>[0]) => create(args).pipe(Effect.flatMap(row => {
          if (++calls !== 2) return Effect.succeed(row)
          Object.assign(api, { create })
          last = row.id
          entered()
          return Effect.promise(() => wait).pipe(Effect.andThen(Effect.fail(new Error("Lost receipt"))))
        })),
      })
      const batch = new MissionNativeBridge(h.ctx, store, () => now).syncAutomations(pending, [])
      await started
      Object.assign(api, {
        delete: (args: Parameters<typeof remove>[0]) => remove(args).pipe(Effect.tap(() =>
          args.automationID === last ? Effect.promise(async () => { release(); await batch }) : Effect.void)),
      })
      const { set } = h.ctx.storage
      const initialSessionCount = h.sessions.size
      const rpcCountBefore = h.rpcEvents.length
      let blockedMoveWrites = 0
      Object.assign(h.ctx.storage, {
        set: (key: string, value: Parameters<typeof set>[1]) => {
          const doc = value && typeof value === "object" ? value as Partial<MissionDocV3> : undefined
          if (doc?.id === created.id && doc.sessionID && doc.sessionID !== oldSessionID) {
            blockedMoveWrites++
            return Effect.fail(new Error("Moving write failed"))
          }
          return set(key, value)
        },
      })

      await assert.rejects(
        () => h.callRpc("control", { missionID: created.id, action: "start" }),
        /Moving write failed/i,
      )
      Object.assign(h.ctx.storage, { set })
      Object.assign(api, { delete: remove })

      // policy="retry" attempts the moving write twice before failing.
      assert.equal(blockedMoveWrites, 2)
      assert.equal(h.removedSessions.length, 1)
      assert.notEqual(h.removedSessions[0], oldSessionID)
      assert.equal(h.sessions.size, initialSessionCount)

      const saved = (await store.get(created.id))!
      assert.equal(saved.sessionID, oldSessionID)
      assert.equal(saved.status, "idle")
      const restoredLater = saved.schedules.find(s => s.id === later.id)!
      const restoredDaily = saved.schedules.find(s => s.id === daily.id)!
      assert.equal(restoredLater.oneShotDueAt, fallbackDue)
      assert.ok(restoredLater.automationID && h.automations.has(restoredLater.automationID))
      assert.equal(h.automations.get(restoredLater.automationID!)?.sessionID, oldSessionID)
      assert.deepEqual(h.automations.get(restoredLater.automationID!)?.trigger, { type: "at", at: new Date(fallbackDue).toISOString() })
      assert.ok(restoredDaily.automationID && h.automations.has(restoredDaily.automationID))
      assert.equal(h.automations.get(restoredDaily.automationID!)?.sessionID, oldSessionID)
      assert.equal(h.automations.size, 2)
      assert.ok(h.rpcEvents.slice(rpcCountBefore).some(e => e.name === "changed"
        && (e.data as { missionID?: string; revision?: number } | undefined)?.missionID === created.id
        && (e.data as { missionID?: string; revision?: number } | undefined)?.revision === saved.revision))
    } finally { release(); await h.dispose() }
  })

  it("isolates coordinator move rollback errors and still cleans up the unclaimed replacement session", async () => {
    const { h, store } = await fixture()
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
      const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [daily] })
      const oldSessionID = child.sessionID!
      h.sessions.get(oldSessionID)!.parentID = parent.sessionID
      const initialSessionCount = h.sessions.size
      const { set } = h.ctx.storage
      Object.assign(h.ctx.storage, {
        set: (key: string, value: Parameters<typeof set>[1]) => {
          const doc = value && typeof value === "object" ? value as Partial<MissionDocV3> : undefined
          if (doc?.id === child.id) {
            return Effect.fail(new Error(doc.sessionID !== oldSessionID ? "Original move write failed" : "Rollback restore write failed"))
          }
          return set(key, value)
        },
      })
      await assert.rejects(
        () => h.callRpc("control", { missionID: child.id, action: "start" }),
        /Original move write failed/i,
      )
      Object.assign(h.ctx.storage, { set })
      assert.equal(h.removedSessions.length, 1)
      assert.notEqual(h.removedSessions[0], oldSessionID)
      assert.equal(h.sessions.size, initialSessionCount)
      assert.equal((await store.get(child.id))?.sessionID, oldSessionID)
    } finally { await h.dispose() }
  })

  for (const mode of ["lost write ack", "second store update", "syncAutomations"] as const) {
    it(`preserves the claimed replacement session when failure happens after commit (${mode})`, async () => {
      const now = Date.UTC(2026, 11, 12, 14)
      const { h, store } = await fixture({ now: () => now })
      let entered!: () => void, release!: () => void
      const started = new Promise<void>(resolve => { entered = resolve })
      const gate = new Promise<void>(resolve => { release = resolve })
      try {
        const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
        const later: MissionScheduleV3 = { ...daily, id: "later", name: "Later", trigger: { type: "at", at: "in 2 minutes" } }
        const schedules = mode === "second store update" ? [daily, later] : [daily]
        const created: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules })
        const oldSessionID = created.sessionID!
        h.sessions.get(oldSessionID)!.parentID = parent.sessionID
        let batch: Promise<MissionDocV3> | undefined
        if (mode === "second store update") {
          h.automations.clear()
          const pending = await store.update(created.id, undefined, cur => ({ ...cur, schedules }))
          const api = h.ctx.experimental.automation, create = api.create
          const due = now + 181_234
          Object.assign(api, {
            create: (args: Parameters<typeof create>[0]) => create(args).pipe(Effect.tap(row => {
              if (row.sessionID !== oldSessionID) return Effect.void
              if (row.trigger.type === "at") {
                Object.assign(row, { nextDueAt: DateTime.makeUnsafe(due) })
                return Effect.promise(() => setImmediate())
              }
              entered()
              return Effect.promise(() => gate)
            })),
          })
          batch = new MissionNativeBridge(h.ctx, store, () => now).syncAutomations(pending, [])
          await started
          const old = [...h.automations.keys()][0]!
          const kv = h.ctx.storage, scan = kv.scan
          let released = false
          Object.assign(kv, {
            scan: (args: Parameters<typeof scan>[0]) => scan(args).pipe(Effect.tap(() => {
              if (released || !h.deletedAutomations.includes(old)) return Effect.void
              released = true
              release()
              return Effect.promise(() => setImmediate())
            })),
          })
        }

        const initialSessionCount = h.sessions.size
        const { get, set } = h.ctx.storage
        let failConfirmGets = 0
        let lostAckTriggered = false
        Object.assign(h.ctx.storage, {
          get: (key: Parameters<typeof get>[0]) => {
            if (failConfirmGets > 0 && key.endsWith(`/${created.id}`)) {
              failConfirmGets--
              return Effect.fail(new Error("Confirm read failed"))
            }
            return get(key)
          },
          set: (key: string, value: Parameters<typeof set>[1]) => {
            const doc = value && typeof value === "object" ? value as Partial<MissionDocV3> : undefined
            if (doc?.id === created.id && doc.sessionID && doc.sessionID !== oldSessionID) {
              if (mode === "lost write ack" && !lostAckTriggered) {
                lostAckTriggered = true
                failConfirmGets = 2
                return set(key, value).pipe(Effect.andThen(Effect.fail(new Error("Lost write ack"))))
              }
              if (mode === "second store update" && doc.schedules?.some(s => s.id === later.id && s.oneShotDueAt !== undefined)) {
                return Effect.fail(new Error("Second update failed"))
              }
              if (mode === "syncAutomations" && doc.schedules?.some(s => s.automationID !== undefined)) {
                return Effect.fail(new Error("Sync automations write failed"))
              }
            }
            return set(key, value)
          },
        })

        const expectedError = mode === "lost write ack" ? /Confirm read failed|Lost write ack/i
          : mode === "second store update" ? /Second update failed/i
          : /Sync automations write failed/i
        await assert.rejects(
          () => h.callRpc("control", { missionID: created.id, action: "start" }),
          expectedError,
        )
        release()
        if (batch) await batch
        Object.assign(h.ctx.storage, { get, set })

        const saved = (await store.get(created.id))!
        assert.notEqual(saved.sessionID, oldSessionID)
        assert.equal(h.removedSessions.length, 0)
        assert.equal(h.sessions.has(saved.sessionID!), true)
        assert.equal(h.sessions.size, initialSessionCount + 1)
        assert.ok([...h.automations.values()].every(r => r.sessionID !== oldSessionID))
      } finally { release(); await h.dispose() }
    })
  }

  for (const staleStatus of ["paused", "done"] as const) {
    it(`replaces a ${staleStatus} registration retired during rollback without touching an unwithdrawn sibling`, async () => {
      const { h, store } = await fixture()
      try {
        const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: false })
        const first: MissionScheduleV3 = { ...daily, id: "first", name: "First", trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }
        const sibling: MissionScheduleV3 = { ...daily, id: "sibling", name: "Sibling", trigger: { type: "every", every: "15 minutes" } }
        const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id, schedules: [first, sibling] })
        const oldSessionID = child.sessionID!
        const aut1 = child.schedules[0]!.automationID!
        const aut2 = child.schedules[1]!.automationID!
        h.sessions.get(oldSessionID)!.parentID = parent.sessionID
        h.automations.get(aut1)!.status = staleStatus
        const initialSessionCount = h.sessions.size
        const api = h.ctx.experimental.automation, remove = api.delete
        let aut1DeleteCalls = 0
        Object.assign(api, {
          delete: (args: Parameters<typeof remove>[0]) => {
            if (args.automationID !== aut1) return remove(args)
            aut1DeleteCalls++
            // Fail both attempts inside removeOwned during the move, then allow rollback to retire aut1.
            return aut1DeleteCalls <= 2 ? Effect.fail(new Error("Delete refused during move")) : remove(args)
          },
        })

        await assert.rejects(
          () => h.callRpc("control", { missionID: child.id, action: "start" }),
          /Mission calendar changed/i,
        )
        Object.assign(api, { delete: remove })

        assert.equal(aut1DeleteCalls, 3)
        assert.equal(h.removedSessions.length, 1)
        assert.notEqual(h.removedSessions[0], oldSessionID)
        assert.equal(h.sessions.size, initialSessionCount)

        const saved = (await store.get(child.id))!
        assert.equal(saved.sessionID, oldSessionID)
        assert.equal(saved.status, "idle")
        const s1 = saved.schedules.find(s => s.id === first.id)!
        const s2 = saved.schedules.find(s => s.id === sibling.id)!
        assert.ok(s1.automationID && s1.automationID !== aut1)
        assert.ok((s1.generation ?? 0) > 0)
        assert.equal(h.automations.has(aut1), false)
        const restoredRule = h.automations.get(s1.automationID!)
        assert.ok(restoredRule)
        assert.equal(restoredRule.sessionID, oldSessionID)
        assert.notEqual(restoredRule.status, "paused")
        assert.notEqual(restoredRule.status, "done")
        assert.deepEqual(restoredRule.trigger, first.trigger)
        assert.equal(s2.automationID, aut2)
        assert.ok(h.automations.has(aut2))
        assert.equal(h.automations.size, 2)
      } finally { await h.dispose() }
    })
  }
})
