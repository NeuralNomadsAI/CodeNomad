import assert from "node:assert/strict"
import { afterEach, beforeEach, describe, it } from "node:test"
import { DateTime, Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { missionDocKey, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, tickArgs, type MockHarness } from "./test-harness"
import {
  brief, createLifecycleHarness, delayed, failHarnessWrite, final,
  loseHarnessRegistration, restartHarness, schedules, storeForHarness,
} from "./test-runtime-lifecycle"

describe("Mission lifecycle consistency", () => {
  let h: MockHarness
  let now: number
  beforeEach(async () => {
    now = 1_760_000_000_000
    h = await createLifecycleHarness(() => ++now)
  })
  afterEach(async () => { await h.dispose() })

  const create = (fields: Record<string, unknown> = {}): Promise<MissionDocV3> => h.callRpc("create", { ...brief, ...fields })
  const get = async (missionID: string): Promise<MissionDocV3> => (await h.callRpc("get", { missionID })).mission
  const control = (missionID: string, action: string) => h.callRpc("control", { missionID, action })
  const storeFor = (m: MissionDocV3) => storeForHarness(h, m)
  const restart = (m: MissionDocV3) => restartHarness(h, m, () => now)
  const failWrite = (index: number, committed = false, target?: MissionDocV3) => failHarnessWrite(h, index, committed, target)
  const loseRegistration = (m: MissionDocV3, index: number) => loseHarnessRegistration(h, m, index)

  it("guarantees: a migrated calendar can resume again after its first inventory is unavailable", async () => {
    const m = await create({ schedules })
    await control(m.id, "pause")
    const store = storeFor(m)
    const { sessionID, ...paused } = (await store.get(m.id))!
    h.storageData.set(missionDocKey(store.projectToken, m.id), JSON.parse(JSON.stringify({
      ...paused, migrationCalendarDirectory: "/repo/demo",
    })))
    h.sessions.delete(sessionID!)
    const api = h.ctx.experimental.automation, { list } = api
    Object.assign(api, { list: () => Effect.fail(new Error("offline")) })
    await assert.rejects(control(m.id, "resume"), /verify native schedules/)
    assert.equal((await get(m.id)).status, "paused")
    assert.equal(h.automations.size, 0)
    Object.assign(api, { list })
    await control(m.id, "resume")
    const saved = await get(m.id)
    assert.equal(saved.status, "idle")
    assert.deepEqual([...h.sessions.keys()], [saved.sessionID])
    assert.deepEqual([...h.automations.keys()], [saved.schedules[0]!.automationID])
    assert.equal(h.automations.get(saved.schedules[0]!.automationID!)?.sessionID, saved.sessionID)
  })

  it("projection: refuses a future one-shot missing from the confirming inventory", async () => {
    const m = await create({ schedules })
    const original = structuredClone(h.automations)
    const api = h.ctx.experimental.automation, { list } = api
    let reads = 0
    Object.assign(api, { list: () => {
      if (++reads === 2) for (const id of h.automations.keys()) if (!original.has(id)) h.automations.delete(id)
      return list()
    } })
    await assert.rejects(h.callRpc("update", { missionID: m.id, title: "Future", schedules: [delayed] }))
    assert.deepEqual(await get(m.id), m)
    assert.deepEqual(h.automations, original)
  })

  it("projection: a refused registration cannot impersonate another edit at the same revision", async () => {
    const m = await create({ schedules })
    const api = h.ctx.experimental.automation, { list } = api
    let reads = 0, rejected!: Record<string, unknown>
    Object.assign(api, { list: () => {
      if (++reads !== 2) return list()
      rejected = tickArgs(h, [...h.automations.keys()].at(-1)!)
      return Effect.fail(new Error("lost inventory"))
    } })
    const edit = (every: string) => h.callRpc("update", { missionID: m.id, expectedRevision: m.revision,
      schedules: [{ ...schedules[0], trigger: { type: "every", every } }] })
    await assert.rejects(edit("2 hours"))
    assert.deepEqual(await get(m.id), m)
    const saved = await edit("3 hours")
    const tick = (args: Record<string, unknown>) => h.callTool("codenomad_mission_tick", args, m.sessionID!)
    assert.equal((await tick(rejected)).reason, "unverified-cadence")
    assert.equal((await get(m.id)).launches, 0)
    assert.equal((await tick(tickArgs(h, saved.schedules[0].automationID))).outcome, "fired")
    assert.equal(h.prompts.length, 1)
  })

  it("engine: repairs the original cadence after losing the removal and both confirmation replies", async () => {
    const m = await create({ schedules })
    const old = m.schedules[0]!.automationID!
    const api = h.ctx.experimental.automation, { list, delete: remove } = api
    let offline = 0
    Object.assign(api, {
      delete: (i: Parameters<typeof remove>[0]) => i.automationID === old
        ? remove(i).pipe(Effect.tap(() => Effect.sync(() => { offline = 2 })), Effect.andThen(Effect.fail(new Error("lost"))))
        : remove(i),
      list: () => offline > 0 && offline-- ? Effect.fail(new Error("offline")) : list(),
    })
    await assert.rejects(h.callRpc("update", { missionID: m.id, title: "Changed", schedules: [delayed] }))
    const saved = await get(m.id)
    assert.equal(offline, 0)
    assert.equal(saved.title, m.title)
    assert.deepEqual([...h.automations.values()].map(rule => rule.trigger), [schedules[0]!.trigger])
    assert.deepEqual([...h.automations.keys()], [saved.schedules[0]!.automationID])
    assert.notEqual(saved.schedules[0]!.automationID, old)
  })

  for (const stage of ["past", "inventory"]) it(`engine: rejects a missed replacement before retiring the working rule (${stage})`, async () => {
    const m = await create({ schedules })
    const live = structuredClone(h.automations)
    const due = now + (stage === "past" ? -1 : 60_000)
    const api = h.ctx.experimental.automation, { list } = api
    if (stage === "inventory") Object.assign(api, { list: () => { now = due; return list() } })
    const once = { ...delayed, trigger: { type: "at", at: new Date(due).toISOString() } }
    await assert.rejects(h.callRpc("update", { missionID: m.id, title: "Changed", schedules: [once] }))
    assert.deepEqual(await get(m.id), m)
    assert.deepEqual(h.automations, live)
    assert.deepEqual(h.deletedAutomations, [])
  })

  it("joint: rejects invalid title and duplicate rules before native effects", async () => {
    const m = await create({ schedules })
    const inventory = structuredClone(h.automations)
    for (const input of [{ title: " ", schedules: [] }, { schedules: [delayed, delayed] }]) {
      await assert.rejects(h.callRpc("update", { missionID: m.id, ...input }))
      assert.deepEqual(h.automations, inventory)
      assert.deepEqual(h.deletedAutomations, [])
      assert.deepEqual(await get(m.id), m)
    }
  })

  it("joint: the edit's only child write publishes the winning registration", async () => {
    const parent = await create()
    const m = await create({ parentID: parent.id, start: false })
    const { set } = h.ctx.storage
    const writes: MissionDocV3[] = []
    Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
      if (args[0].endsWith(`/${m.id}`)) {
        writes.push(args[1] as unknown as MissionDocV3)
        if (writes.length > 1) return Effect.fail(new Error("second write"))
      }
      return set(...args)
    } })
    const saved = await h.callRpc("update", { missionID: m.id, title: "Once", expectedRevision: m.revision,
      schedules: [delayed], scheduleEnabled: true })
    const [id] = h.automations.keys()
    assert.ok(id)
    assert.deepEqual(writes.map(doc => doc.schedules[0]?.automationID), [id])
    assert.equal(saved.revision, m.revision + 1)
    assert.equal(saved.schedules[0].automationID, id)
    assert.equal((await get(parent.id)).nodes[0]?.title, "Once")
  })

  for (const paused of [false, true]) {
    it(`pass-state: rejects a new elapsed date before suspending the calendar (already paused: ${paused})`, async () => {
      const m = await create({ schedules })
      if (paused) await control(m.id, "pause")
      const before = await get(m.id), live = structuredClone(h.automations)
      const once = { ...delayed, trigger: { type: "at", at: new Date(now - 1).toISOString() } }
      await assert.rejects(h.callRpc("update", { missionID: m.id, expectedRevision: before.revision,
        schedules: [once], scheduleEnabled: false }), /deadline has passed/)
      assert.deepEqual(await get(m.id), before)
      assert.deepEqual(h.automations, live)
      if (!paused) assert.deepEqual(h.deletedAutomations, [])
    })
  }

  for (const arriving of [true, false]) {
    it(`pass-state: edits a sibling during an active shell with an elapsed one-shot (queued: ${arriving})`, async () => {
      await h.dispose()
      let entered!: () => void, release!: () => void
      const started = new Promise<void>(resolve => { entered = resolve })
      const wait = new Promise<void>(resolve => { release = resolve })
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now,
        runShell: async () => { entered(); await wait; return { exitCode: 0, output: "Done" } } })
      const once = { ...delayed, id: "once", name: "Once" }
      const shell = { ...schedules[0], id: "shell", kind: "shell", command: "synthetic" }
      const m = await create({ schedules: [once, shell, ...schedules] })
      const id = m.schedules[0]!.automationID!, args = tickArgs(h, id), cmd = m.schedules[1]!.automationID!
      const tick = () => h.callTool("codenomad_mission_tick", args, m.sessionID!, id)
      const first = h.callTool("codenomad_mission_tick", tickArgs(h, cmd), m.sessionID!, cmd)
      let queued: ReturnType<typeof tick> | undefined
      try {
        await started
        const active = await get(m.id)
        now += 600_000
        assert.ok(h.automations.delete(id))
        if (arriving) queued = tick()
        await new Promise<void>(resolve => setImmediate(resolve))
        const other = { ...schedules[0], trigger: { type: "every", every: "2 days" } }
        const saved = await h.callRpc("update", { missionID: m.id, expectedRevision: active.revision, schedules: [once, shell, other] })
        assert.deepEqual([saved.status, saved.runs, saved.launches], ["running", active.runs, 1])
        assert.equal(saved.schedules[0].automationID, arriving ? id : undefined)
        assert.equal(saved.schedules[0].lastTickAt, undefined)
        assert.deepEqual(h.automations.get(saved.schedules[2].automationID)?.trigger, other.trigger)
      } finally {
        release()
        assert.equal((await first).outcome, "fired")
        if (queued) assert.equal((await queued).outcome, "fired")
      }
      if (arriving) await h.callTool("mission_report", final, m.sessionID!)
      assert.equal((await tick()).outcome, "skipped")
      assert.equal((await h.callTool("codenomad_mission_tick", args, m.sessionID!)).outcome, "skipped")
      assert.equal((await get(m.id)).launches, arriving ? 2 : 1)
      assert.equal(h.prompts.length, Number(arriving))
    })
  }

  for (const route of ["root", "attach", "refused", "in flight", "no receipt", "new date"]) {
    it(`definition: edits a sibling after a one-shot has left inventory (${route})`, async () => {
      await h.dispose()
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
      const p = await create(), once = { ...delayed, id: "once", name: "Once" }
      const c = await create({ schedules: [once, ...schedules] })
      const id = c.schedules[0]!.automationID!, args = tickArgs(h, id)
      if (route === "no receipt") loseRegistration(c, 0)
      const tick = () => h.callTool("codenomad_mission_tick", args, c.sessionID!, id)
      const other = { ...schedules[0], trigger: { type: "every", every: "2 days" } }
      now += 600_001
      assert.ok(h.automations.delete(id))
      const api = h.ctx.experimental.automation, { create: register } = api
      let pending: ReturnType<typeof tick> | undefined
      if (route === "in flight") Object.assign(api, {
        create: (input: Parameters<typeof register>[0]) => register(input).pipe(Effect.tap(() => Effect.sync(() => { pending = tick() }))),
      })
      const edit = (rule: object) => h.callRpc("update", { missionID: c.id, expectedRevision: c.revision,
        ...(route === "root" ? {} : { parentID: p.id }), schedules: [rule, other] })
      if (route === "new date") {
        await assert.rejects(edit({ ...once, trigger: { type: "at", at: new Date(now - 1).toISOString() } }), /deadline/)
        assert.deepEqual(await get(c.id), c)
        return
      }
      if (route === "refused") {
        failWrite(1, false, c)
        await assert.rejects(edit(once), /lost write/)
        assert.equal((await get(p.id)).nodes.length, 0)
        assert.equal((await get(c.id)).schedules[0]!.automationID, id)
        return
      }
      const saved = await edit(once)
      assert.deepEqual([saved.revision, saved.schedules[0].lastTickAt, saved.launches], [c.revision + 1, undefined, 0])
      assert.equal(saved.schedules[0].automationID, pending ? id : undefined)
      if (pending) {
        assert.equal((await pending).outcome, "fired")
        await h.callTool("mission_report", final, c.sessionID!)
      }
      assert.equal((await tick()).outcome, "skipped")
      assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!)).outcome, "skipped")
      const fresh = saved.schedules[1].automationID
      assert.deepEqual(h.automations.get(fresh)?.trigger, other.trigger)
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, fresh), c.sessionID!, fresh)).outcome, "fired")
      await h.callTool("mission_report", final, c.sessionID!)
      assert.equal((await get(c.id)).launches, pending ? 2 : 1)
      await h.callTool("mission_report", final, p.sessionID!)
    })
  }

  for (const kind of ["every", "cron"]) {
    it(`definition: a withdrawn ${kind} without a stored ID loses generation-only authority`, async () => {
      const api = h.ctx.experimental.automation, { create: register, delete: remove } = api
      Object.assign(api, { create: (input: Parameters<typeof register>[0]) =>
        register(input).pipe(Effect.tap(() => Effect.sync(() => failWrite(1)))) })
      const rule = kind === "every" ? schedules[0] : { ...schedules[0], trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }
      await assert.rejects(create({ schedules: [rule] }), /lost write/)
      const [old] = h.automations.keys()
      const args = tickArgs(h, old!), id = args.missionID as string
      const c = await get(id)
      assert.equal(c.schedules[0]?.automationID, undefined)
      Object.assign(api, { create: register })
      const leaf = await create({ parentID: id })
      Object.assign(api, { delete: (i: Parameters<typeof remove>[0]) => remove(i).pipe(Effect.tap(() =>
        Effect.promise(() => h.callTool("mission_report", final, leaf.sessionID!)))) })
      await assert.rejects(h.callRpc("update", { missionID: id, expectedRevision: (await get(id)).revision, schedules: [] }), /revision conflict/)
      const saved = await get(id), fresh = saved.schedules[0]!.automationID!
      assert.equal(saved.nodes[0]?.status, "completed")
      assert.notEqual(fresh, old)
      assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!)).outcome, "skipped")
      assert.notEqual(tickArgs(h, fresh).generation, args.generation)
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, fresh), c.sessionID!)).outcome, "fired")
      assert.equal((await get(id)).launches, 1)
    })
  }

  for (const fault of ["one read", "both reads", "sibling", "countdown", "uncertain", "refused repair", "lost repair", "restored"]) {
    it(`resume-boundary: failed compensation after a child report preserves only proven registrations (${fault})`, async () => {
      await h.dispose()
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
      const p = await create()
      const rule = fault === "countdown" ? delayed : schedules[0]!
      const sibling = { ...schedules[0], id: "other", name: "Other" }
      const repair = fault.endsWith("repair") || fault === "restored"
      const extra = fault === "sibling" || repair ? [sibling] : []
      const c = await create({ parentID: p.id, schedules: [rule, ...extra] })
      const leaf = await create({ parentID: c.id })
      const store = storeFor(c)
      const before = (await store.get(c.id))!
      const old = before.schedules[0]!.automationID!, args = tickArgs(h, old)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID!, background: [] }))
      assert.equal((await get(p.id)).autonomy?.phase, "children")
      const api = h.ctx.experimental.automation, { list, delete: remove, create: register } = api
      let reported = false, missed = 0
      const failures = repair ? 0 : fault === "one read" ? 1 : fault === "uncertain" ? 4 : 2
      Object.assign(api, {
        create: (i: Parameters<typeof register>[0]) => !reported || i.name !== rule.name ? register(i)
          : fault === "refused repair" ? Effect.fail(new Error("refused"))
          : fault === "lost repair" ? register(i).pipe(Effect.andThen(Effect.fail(new Error("lost")))) : register(i),
        delete: (i: Parameters<typeof remove>[0]) => i.automationID !== old ? remove(i)
          : (fault === "uncertain" ? Effect.void : remove(i)).pipe(Effect.tap(() => Effect.promise(async () => {
            await h.callTool("mission_report", final, leaf.sessionID!)
            reported = true
          })), Effect.andThen(fault === "uncertain" ? Effect.fail(new Error("refused")) : Effect.void)),
        list: () => reported && missed < failures
          ? (++missed, Effect.fail(new Error("offline"))) : list(),
      })
      await assert.rejects(h.callRpc("update", { missionID: c.id, expectedRevision: before.revision, schedules: extra }),
        fault === "uncertain" ? /Could not remove/ : /revision conflict/)
      assert.ok(reported)
      assert.equal(missed, failures)
      const saved = (await store.get(c.id))!, parent = await get(p.id)
      assert.deepEqual([saved.nodes[0]?.status, saved.nodes[0]?.summary, saved.launches], ["completed", final.summary, 0])
      const active = fault === "one read" || fault === "uncertain"
      const paused = !active && !extra.length
      assert.equal(saved.status, paused ? "paused" : "idle")
      assert.equal(parent.autonomy?.turns, Number(paused))
      assert.equal(parent.autonomy?.phase, paused ? "working" : "children")
      assert.equal(saved.schedules[0]?.oneShotDueAt, before.schedules[0]?.oneShotDueAt)
      assert.equal(saved.schedules[1]?.automationID, before.schedules[1]?.automationID)
      assert.equal(h.automations.has(old), fault === "uncertain")
      if (repair) {
        Object.assign(api, { create: register })
        assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!)).outcome, "skipped")
        assert.notEqual(saved.schedules[0]?.generation, before.schedules[0]?.generation)
        assert.equal(!!saved.schedules[0]?.automationID, fault !== "refused repair")
        await restart(c)
        const fresh = (await get(c.id)).schedules[0]!.automationID!
        assert.equal(h.automations.size, 2)
        assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!)).outcome, "skipped")
        assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, fresh), c.sessionID!)).outcome, "fired")
        await h.callTool("mission_report", final, c.sessionID!)
        assert.equal((await get(p.id)).autonomy?.turns, 1)
        assert.equal(h.prompts.filter(row => row.sessionID === c.sessionID).length, 1)
        await h.callTool("mission_report", final, p.sessionID!)
        return
      }
      if (active) {
        assert.deepEqual([...h.automations.keys()], [saved.schedules[0]?.automationID])
        return
      }
      assert.equal(saved.schedules[0]?.automationID, undefined)
      assert.equal(saved.schedules[0]?.lastOutcome, "failed")
      assert.equal(h.automations.size, extra.length)
      // Some native hosts forward only the action's generation, without the ID.
      assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!)).outcome, "skipped")
      if (paused) await control(c.id, "resume")
      else await restart(c)
      const recovered = (await store.get(c.id))!
      assert.deepEqual([recovered.status, recovered.nodes[0]?.summary], ["idle", final.summary])
      assert.equal(h.automations.size, 1 + extra.length)
      const fresh = recovered.schedules[0]!.automationID!
      assert.ok(fresh !== old && h.automations.has(fresh))
      assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!, old)).outcome, "skipped")
      if (fault === "countdown") now = before.schedules[0]!.oneShotDueAt!
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, fresh), c.sessionID!, fresh)).outcome, "fired")
      assert.equal(h.prompts.filter(row => row.sessionID === c.sessionID).length, 1)
    })
  }

  const receipts = ["absolute", "saved", "unacknowledged", "lost", "inventory unavailable", "foreign rule"]
  for (const receipt of receipts) it(`checks a queued tick after a slow observation (${receipt})`, async () => {
    const watch = { ...schedules[0], id: "watch", conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] }
    const m = await create({ schedules: [watch, ...schedules] })
    let entered!: () => void, release!: () => void
    const observing = new Promise<void>(resolve => { entered = resolve })
    const wait = new Promise<void>(resolve => { release = resolve })
    const runtime = new MissionRuntimeV3(h.ctx, storeFor(m), {
      now: () => now,
      eventDeps: { runGit: async () => { entered(); await wait; return "a".repeat(40) } },
    })
    const first = runtime.handleScheduleTick(m.id, "watch")
    await observing
    const queued = runtime.handleScheduleTick(m.id, "daily")
    const due = now + 600_000
    const api = h.ctx.experimental.automation, register = api.create, list = api.list
    const once = receipt === "absolute" ? { ...delayed, trigger: { type: "at", at: new Date(due).toISOString() } } : delayed
    Object.assign(api, {
      create: (input: Parameters<typeof register>[0]) => register(input).pipe(
        Effect.map(rule => Object.assign(rule, { nextDueAt: DateTime.makeUnsafe(due) })),
      ),
    })
    try {
      const update = () => h.callRpc("update", { missionID: m.id, schedules: [watch, once] })
      if (receipt === "absolute" || receipt === "saved") await update()
      else {
        failWrite(1, true)
        await assert.rejects(update(), /lost write/)
        if (receipt !== "unacknowledged") loseRegistration(m, 1)
      }
      if (receipt === "inventory unavailable") Object.assign(api, { list: () => Effect.fail(new Error("unavailable")) })
      if (receipt === "foreign rule") Object.assign(api, {
        list: () => list().pipe(Effect.map(rules => rules.map(r => ({ ...r, sessionID: "ses_other", nextDueAt: DateTime.makeUnsafe(now - 1) })))),
      })
    } finally { release() }
    assert.equal((await first).outcome, "waiting")
    assert.deepEqual(await queued, { outcome: "skipped", reason: "not-due" })
    assert.equal((await get(m.id)).schedules[1]?.lastTickAt, undefined)
    assert.equal(h.prompts.length, 0)
    if (receipt === "lost") Object.assign(api, { list: () => Effect.fail(new Error("unavailable at deadline")) })
    else Object.assign(api, { list })
    now = due
    assert.equal((await runtime.handleScheduleTick(m.id, "daily")).outcome, "fired")
    assert.equal(h.prompts.length, 1)
    assert.equal(h.automations.size, 2)
  })

  for (const [stop, start] of [["stop", "start"], ["pause", "resume"]] as const) {
    it(`re-registers a pending relative date after the ${stop} receipt is lost`, async () => {
      const m = await create({ schedules: [delayed], start: true })
      failWrite(2)
      await assert.rejects(control(m.id, stop), /lost write/)
      assert.equal(h.automations.size, 0)
      await control(m.id, start)
      await h.callTool("mission_report", final, m.sessionID!)
      const current = await get(m.id)
      assert.equal(current.status, "idle")
      assert.deepEqual([...h.automations.keys()], [current.schedules[0]?.automationID])
      assert.notEqual(current.schedules[0]?.automationID, m.schedules[0]?.automationID)
      now += 600_000
      const args = tickArgs(h, current.schedules[0]!.automationID!)
      const result = await h.callTool("codenomad_mission_tick", args, m.sessionID!)
      assert.equal(result.outcome, "fired")
    })
  }

  for (const change of ["add", "replace"]) {
    it(`recovers the native ID lost after a successful ${change} without registering again`, async () => {
      const m = await create({ schedules })
      const next = { ...schedules[0], id: change === "add" ? "more" : "daily", trigger: { type: "every", every: "2 hours" } }
      failWrite(1, true)
      await assert.rejects(h.callRpc("update", { missionID: m.id, schedules: [next] }), /lost write/)
      loseRegistration(m, 0)
      const [registered] = [...h.automations.values()]
      assert.deepEqual(registered?.trigger, next.trigger)
      const api = h.ctx.experimental.automation, list = api.list
      Object.assign(api, { list: () => Effect.fail(new Error("unavailable")) })
      await restart(m)
      Object.assign(api, { list })
      await restart(m)
      await restart(m)
      assert.deepEqual([...h.automations.keys()], [registered!.id])
      assert.equal((await get(m.id)).schedules[0]?.automationID, registered!.id)
    })
  }

  it("does not consume a future one-shot if the old tick arrives before startup reconciliation", async () => {
    const m = await create({ schedules })
    const trigger = { type: "at", at: "2030-01-02T00:00Z" }
    failWrite(1, true)
    await assert.rejects(h.callRpc("update", { missionID: m.id, schedules: [{ ...schedules[0], trigger }] }), /lost write/)
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "daily" }, m.sessionID!)
    assert.equal((await tick()).outcome, "skipped")
    assert.equal((await get(m.id)).schedules[0]?.lastTickAt, undefined)
    await restart(m)
    await restart(m)
    const current = await get(m.id)
    assert.equal(current.runs.length, 0)
    assert.deepEqual([...h.automations.values()].map(rule => rule.trigger), [trigger])
    assert.deepEqual([...h.automations.keys()], [current.schedules[0]?.automationID])
    now = Date.parse(trigger.at)
    assert.equal((await tick()).outcome, "skipped")
    const args = tickArgs(h, current.schedules[0]!.automationID!)
    assert.equal((await h.callTool("codenomad_mission_tick", args, m.sessionID!)).outcome, "fired")
  })

  for (const change of ["remove", "replace", "relative"]) {
    it(`retires only the Mission's obsolete rules after an interrupted ${change} edit`, async () => {
      const m = await create({ schedules })
      const old = m.schedules[0]!.automationID!
      const rule = h.automations.get(old)!
      const action = rule.action as { args: Record<string, string> }
      h.automations.set("unrelated", { ...rule, id: "unrelated", action: { ...action, args: { ...action.args, missionID: "other" } } })
      const next = change === "remove" ? [] : change === "replace" ? [{ ...schedules[0], id: "new" }]
        : [{ ...schedules[0], trigger: { type: "at", at: "in 10 minutes" } }]
      // Simulate process loss after storing the desired rules, before any native cleanup.
      const key = missionDocKey(storeFor(m).projectToken, m.id)
      const pending = next.map(s => change === "relative" ? { ...s, automationID: old } : s)
      h.storageData.set(key, JSON.parse(JSON.stringify({ ...m, schedules: pending })))
      await restart(m)
      await restart(m)
      const saved = (await get(m.id)).schedules
      assert.deepEqual([...h.automations.keys()], ["unrelated", ...saved.map(s => s.automationID)])
      assert.deepEqual(saved.map(s => h.automations.get(s.automationID!)?.trigger), next.map(s => s.trigger))
    })
  }

  it("can resume again after a temporary inventory failure", async () => {
    const m = await create({ schedules })
    await control(m.id, "pause")
    const api = h.ctx.experimental.automation, list = api.list
    Object.assign(api, { list: () => Effect.fail(new Error("unavailable")) })
    await control(m.id, "resume").catch(() => undefined)
    assert.equal((await get(m.id)).status, "paused")
    Object.assign(api, { list })
    await control(m.id, "resume")
    const saved = await get(m.id)
    assert.equal(saved.status, "idle")
    assert.deepEqual([...h.automations.keys()], [saved.schedules[0]!.automationID])
  })

  it("preserves unrelated native actions even when the stored ID references one", async () => {
    const m = await create({ schedules })
    const [original] = [...h.automations.values()]
    h.automations.clear()
    const action = original!.action as { type: string; code: string; args: Record<string, string> }
    for (const rule of [
      { ...original!, sessionID: "ses_other" },
      { ...original!, id: "aut_action", action: { ...action, code: "return {}" } },
      { ...original!, id: "aut_other", action: { ...action, args: { ...action.args, missionID: "msn_other" } } },
    ]) h.automations.set(rule.id, rule)
    await restart(m)
    const current = await get(m.id)
    const restored = current.schedules[0]?.automationID
    assert.ok(restored && restored !== original!.id)
    await control(m.id, "pause")
    assert.deepEqual([...h.automations.keys()], [original!.id, "aut_action", "aut_other"])
    assert.deepEqual(h.deletedAutomations, [restored])
  })

  it("enforces the migrated launch count on manual starts, including the last allowed pass", async () => {
    const m = await create({ schedules })
    const key = missionDocKey(storeFor(m).projectToken, m.id)
    h.storageData.set(key, JSON.parse(JSON.stringify({ ...m, launchLimit: 1, launches: 0 })))
    await control(m.id, "start")
    await h.callTool("mission_report", final, m.sessionID!)
    await assert.rejects(control(m.id, "start"), /budget/)
    const current = await get(m.id)
    assert.deepEqual([current.status, current.launches, current.runs.length, h.automations.size, h.prompts.length], ["completed", 1, 1, 0, 1])
  })

  it("rejects manual starts after the migrated end date", async () => {
    const m = await create({ start: false })
    const key = missionDocKey(storeFor(m).projectToken, m.id)
    h.storageData.set(key, JSON.parse(JSON.stringify({ ...m, launchEndsAt: now })))
    await assert.rejects(control(m.id, "start"), /budget/)
    assert.deepEqual([(await get(m.id)).runs.length, h.commands.length], [0, 0])
  })

  it("does not invent a running pass after removing a paused calendar", async () => {
    const m = await create({ schedules })
    await control(m.id, "pause")
    await h.callRpc("update", { missionID: m.id, schedules: [] })
    await control(m.id, "resume")
    const doc = await get(m.id)
    assert.deepEqual([doc.status, doc.runs.length, h.commands.length], ["draft", 0, 0])
  })

  for (const retry of [true, false]) {
    it(`checks registration at final report when initial creation failed (available: ${retry})`, async () => {
      const api = h.ctx.experimental.automation, register = api.create
      Object.assign(api, { create: () => Effect.fail(new Error("unavailable")) })
      const m = await create({ schedules, start: true })
      if (retry) Object.assign(api, { create: register })
      await h.callTool("mission_report", final, m.sessionID!)
      const current = await get(m.id)
      assert.equal(current.status, retry ? "idle" : "paused")
      if (retry) assert.deepEqual([...h.automations.keys()], [current.schedules[0]?.automationID])
      assert.equal(current.runs.at(-1)?.status, "completed")
    })
  }

  for (const action of ["replace", "remove"]) {
    it(`keeps the previous cadence and permits retry when native deletion fails on ${action}`, async () => {
      const old = { ...schedules[0], trigger: { type: "every", every: "10 minutes" } }
      const m = await create({ schedules: [old] })
      const api = h.ctx.experimental.automation, remove = api.delete
      const edit = () => h.callRpc("update", { missionID: m.id, schedules: action === "replace" ? schedules : [] })
      Object.assign(api, { delete: () => Effect.fail(new Error("unavailable")) })
      await assert.rejects(edit())
      assert.deepEqual((await get(m.id)).schedules, m.schedules)
      Object.assign(api, { delete: remove })
      await restart(m)
      await edit()
      if (action === "remove") {
        assert.equal((await get(m.id)).status, "draft")
        await h.callRpc("update", { missionID: m.id, schedules, scheduleEnabled: true })
      }
      assert.deepEqual([...h.automations.values()].map(a => a.trigger), [schedules[0]!.trigger])
    })
  }

  for (const legacy of [false, true]) {
    it(`handoff: ignores only a different generation after both withdrawals fail (legacy: ${legacy})`, async () => {
      const m = await create({ schedules })
      const id = m.schedules[0]!.automationID!
      const active = h.automations.get(id)!
      const args = tickArgs(h, id)
      if (legacy) delete args.generation
      const tick = (input: Record<string, unknown>) => h.callTool("codenomad_mission_tick", input, m.sessionID!)
      Object.assign(h.ctx.experimental.automation, { delete: () => Effect.fail(new Error("refused")) })
      await assert.rejects(h.callRpc("update", { missionID: m.id, schedules: [
        { ...schedules[0], trigger: { type: "every", every: "2 hours" } },
      ] }))
      assert.equal(h.automations.size, 2)
      const refused = [...h.automations.keys()].find(key => key !== id)!
      assert.equal((await tick(tickArgs(h, refused))).reason, "unverified-cadence")
      h.automations.set("duplicate", { ...active, id: "duplicate" })
      assert.equal((await tick(args)).reason, "unverified-cadence")
      h.automations.delete("duplicate")
      assert.equal((await tick(args)).outcome, "fired")
      assert.equal(h.prompts.length, 1)
    })
  }

  it("repairs an older native cadence still associated with the saved ID", async () => {
    const m = await create({ schedules })
    const id = m.schedules[0]!.automationID!
    h.automations.get(id)!.trigger = { type: "every", every: "10 minutes" }
    await restart(m)
    await restart(m)
    const saved = await get(m.id)
    assert.deepEqual([...h.automations.keys()], [saved.schedules[0]?.automationID])
    assert.deepEqual([...h.automations.values()].map(a => a.trigger), [schedules[0]!.trigger])
  })

  it("does not duplicate a native rule when its deletion failed during pause", async () => {
    const m = await create({ schedules })
    const automation = h.ctx.experimental.automation
    const remove = automation.delete
    Object.assign(automation, { delete: () => Effect.fail(new Error("temporarily unavailable")) })
    await control(m.id, "pause")
    Object.assign(automation, { delete: remove })
    await control(m.id, "resume")
    const current = await get(m.id)
    assert.equal(current.status, "idle")
    assert.deepEqual([...h.automations.keys()], [current.schedules[0]!.automationID])
  })

  it("preserves the registration when its native inventory cannot be read", async () => {
    const m = await create({ schedules })
    Object.assign(h.ctx.experimental.automation, { list: () => Effect.fail(new Error("unavailable")) })
    await new MissionRuntimeV3(h.ctx, storeFor(m)).reconcileStartup()
    assert.deepEqual([...h.automations.keys()], [m.schedules[0]!.automationID])
    assert.deepEqual((await get(m.id)).schedules, m.schedules)
  })
})
