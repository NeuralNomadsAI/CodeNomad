import assert from "node:assert/strict"
import { afterEach, beforeEach, describe, it } from "node:test"
import { DateTime, Effect, Schema } from "effect"
import { CODENOMAD_MISSIONS_V3_RPC } from "./rpc"
import { MissionRuntimeV3 } from "./runtime"
import { MISSION_MAX_NODES, missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, tickArgs, waitUntil, type MockHarness } from "./test-harness"

const brief = { title: "Review", objective: "Check the result" }
const final = { outcome: "completed", summary: "Done" }
const schedules = [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }]

// Hold one native call for a turn so a competing request can proceed or queue behind it.
function holdCall(h: MockHarness, name: "get" | "interrupt" | "prompt", matches: (id: string) => boolean) {
  const original = h.ctx.session[name]
  let entered!: () => void
  const waiting = new Promise<void>(resolve => { entered = resolve })
  let held = false
  Object.assign(h.ctx.session, {
    [name]: (input: Parameters<MockHarness["ctx"]["session"]["prompt"]>[0]) => {
      const effect: Effect.Effect<unknown, unknown> = original(input)
      if (held || !matches(input.sessionID)) return effect
      held = true
      return Effect.promise(() => new Promise<void>(resolve => {
        entered()
        setImmediate(resolve)
      })).pipe(Effect.andThen(effect))
    },
  })
  return waiting
}

describe("Mission lifecycle consistency", () => {
  let h: MockHarness
  let refusePrompt: boolean, refuseGoal: boolean
  let now: number
  beforeEach(async () => {
    refusePrompt = refuseGoal = false
    now = 1_760_000_000_000
    h = await createMockPluginHarness({
      now: () => ++now,
      skipStartupReconcile: true,
      failPrompt: () => refusePrompt,
      failGoalCommand: () => refuseGoal,
    })
  })
  afterEach(async () => { await h.dispose() })

  const create = (fields: Record<string, unknown> = {}): Promise<MissionDocV3> => h.callRpc("create", { ...brief, ...fields })
  const get = async (missionID: string): Promise<MissionDocV3> => (await h.callRpc("get", { missionID })).mission
  const control = (missionID: string, action: string) => h.callRpc("control", { missionID, action })
  const storeFor = (m: MissionDocV3) => new MissionStoreV3({
    get: key => Effect.runPromise(h.ctx.storage.get(key)),
    set: (key, value) => Effect.runPromise(h.ctx.storage.set(key, value)),
    remove: key => Effect.runPromise(h.ctx.storage.remove(key)),
    scan: options => Effect.runPromise(h.ctx.storage.scan(options)),
  }, m.projectID, m.projectCanonical)
  const restart = (m: MissionDocV3) => new MissionRuntimeV3(h.ctx, storeFor(m), { now: () => now }).reconcileStartup()

  function failWrite(index: number, committed = false, target?: MissionDocV3) {
    const set = h.ctx.storage.set
    const key = target && missionDocKey(storeFor(target).projectToken, target.id)
    Object.assign(h.ctx.storage, {
      set: (...args: Parameters<typeof set>) => {
        if (key && args[0] !== key) return set(...args)
        if (--index !== 0) return set(...args)
        Object.assign(h.ctx.storage, { set })
        return (committed ? set(...args) : Effect.void).pipe(Effect.andThen(Effect.fail(new Error("lost write"))))
      },
    })
  }

  const delayed = { ...schedules[0], trigger: { type: "at", at: "in 10 minutes" } }

  for (const route of ["attach", "move", "detach", "restore"]) {
    it(`placement: the first available launch determines the child link (${route})`, async () => {
      await h.dispose()
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
      const p = await create(), other = route === "move" || route === "detach" ? await create() : undefined
      const restore = route === "restore"
      const once = { ...delayed, id: "once", name: "Once" }
      const shell = { ...schedules[0], id: "shell", name: "Shell", kind: "shell", command: "echo test" }
      const c = await create({ parentID: restore ? p.id : other?.id, schedules: restore ? [once, ...schedules, shell] : [once] })
      const old = c.schedules[0]!.automationID!, args = tickArgs(h, old)
      const move = (parentID: string | null) => h.callRpc("update", { missionID: c.id, parentID })
      const reconcile = () => new MissionRuntimeV3(h.ctx, storeFor(c), { now: () => now }).reconcileStartup({ missionIDs: [c.id] })
      await control(c.id, "pause")
      now += 600_001
      const api = h.ctx.experimental.automation, { create: register } = api
      if (restore) Object.assign(api, { create: (input: Parameters<typeof register>[0]) =>
        input.name === "Daily" ? Effect.fail(new Error("offline")) : register(input) })
      await control(c.id, "resume")
      if (restore) {
        assert.equal((await get(p.id)).nodes[0]?.status, "failed")
        Object.assign(api, { create: register })
      } else {
        if (route === "detach") await move(null)
        const revision = (await get(p.id)).revision
        await move(p.id)
        const linked = await get(p.id)
        assert.deepEqual([linked.nodes[0]?.status, linked.revision], ["failed", revision + 1])
        if (other) assert.equal((await get(other.id)).nodes.length, 0)
      }
      await reconcile()
      const parent = await get(p.id), child = await get(c.id)
      assert.deepEqual([child.status, child.launches, child.runs.length], ["idle", 0, 0])
      assert.equal(parent.nodes[0]?.status, restore ? "ready" : "failed")
      await reconcile()
      assert.equal((await get(p.id)).revision, parent.revision)
      assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!, old)).outcome, "skipped")
      if (restore) {
        const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID!)
        assert.equal(wait.waitingForChildren, true)
        await assert.rejects(h.callTool("mission_report", final, p.sessionID!), /Resolve open/)
        const id = child.schedules[1]!.automationID!
        assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, id), c.sessionID!, id)).outcome, "fired")
        await h.callTool("mission_report", final, c.sessionID!)
      }
      assert.equal((await get(p.id)).autonomy?.turns, Number(restore))
      await h.callTool("mission_report", final, p.sessionID!)
      assert.equal((await get(p.id)).status, "completed")
    })
  }

  for (const autonomous of [true, false]) for (const failures of [1, 2]) {
    it(`admission: bounds idle owner reads without replaying settlement (autonomous: ${autonomous}, failures: ${failures})`, async () => {
      await h.dispose()
      let armed = false, scans = 0, writes = 0
      h = await createMockPluginHarness({ autonomous, skipStartupReconcile: true,
        failStorageScan: () => armed && ++scans <= failures,
        failStorageSet: () => { if (armed) writes++; return false } })
      const m = await create({ schedules, start: true })
      const sid = m.sessionID!
      if (!autonomous) h.goals.set(sid, { ...h.goals.get(sid)!, status: "complete", updatedAt: Date.now() })
      const commands = h.commands.length, prompts = h.prompts.length
      armed = true
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      armed = false
      const saved = await get(m.id)
      assert.equal(writes, Number(failures === 1))
      if (failures === 2) assert.equal(scans, 2)
      assert.equal(saved.runs.at(-1)?.id, m.runs.at(-1)?.id)
      assert.equal(saved.status, autonomous || failures === 2 ? "running" : "idle")
      assert.equal(h.prompts.length, prompts + Number(autonomous && failures === 1))
      assert.equal(h.commands.length, commands)
    })
  }

  for (const mode of ["two reads", "reload", "replacement", "stopped", "refused switch"]) {
    it(`results: restores the exact scheduled opening after the armed profile becomes unavailable (${mode})`, async () => {
      const text = "Inspect the release.\n\nPreserve  spaces and accents: été."
      const m = await create({ profiles: { coordinator: { agent: "build", model: { providerID: "demo", id: "work" } } },
        schedules: [{ ...delayed, kind: "prompt", prompt: text }] })
      const sid = m.sessionID!, session = h.sessions.get(sid)!
      const { get: getSession, prompt, command, switchAgent } = h.ctx.session
      let failed = 0, offline = true
      const profiles: string[] = []
      const profile = () => `${session.agent}/${session.model?.id}`
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => {
          profiles.push(profile())
          return command(i).pipe(Effect.tap(() => Effect.sync(() => {
            session.agent = "plan"
            session.model = { providerID: "demo", id: "manual" }
          })))
        },
        get: (i: Parameters<typeof getSession>[0]) => h.commands.length && offline && failed < 2
          ? (++failed, Effect.fail(new Error("offline"))) : getSession(i),
        switchAgent: (i: Parameters<typeof switchAgent>[0]) => mode === "refused switch" ? Effect.fail(new Error("refused")) : switchAgent(i),
        prompt: (i: Parameters<typeof prompt>[0]) => {
          profiles.push(profile())
          return prompt(i)
        },
      })
      now += 600_000
      const id = m.schedules[0]!.automationID!, args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, sid, id)
      const result = await tick()
      assert.equal(result.outcome, "fired")
      assert.equal(failed, 2)
      const store = storeFor(m)
      const pending = (await store.get(m.id))!.pendingInstruction
      assert.equal(pending?.text, text)
      assert.equal(pending?.runID, result.runID)
      assert.equal(pending?.goalID, h.goals.get(sid)?.id)
      assert.deepEqual(profiles, ["build/work"])
      if (mode === "replacement") h.goals.set(sid, { ...h.goals.get(sid)!, id: "different" })
      if (mode === "reload") await h.dispose()
      if (mode === "stopped") {
        Object.assign(h.ctx.session, { command })
        await control(m.id, "stop")
      }
      offline = false
      if (mode === "reload") await restart(m)
      const delivered = mode === "two reads" || mode === "reload"
      if (delivered) {
        await waitUntil(() => h.prompts.length === 1, 800)
        await restart(m)
      } else await new Promise(resolve => setTimeout(resolve, 550))
      if (mode !== "reload") assert.equal((await tick()).outcome, "skipped")
      assert.deepEqual(h.prompts.map(row => row.text), delivered ? [text] : [])
      assert.deepEqual(profiles, delivered ? ["build/work", "build/work"] : ["build/work"])
      if (mode !== "stopped") assert.equal(h.commands.length, 1)
      if (mode === "replacement") assert.equal(profile(), "plan/manual")
      if (delivered || mode === "stopped") assert.equal((await store.get(m.id))!.pendingInstruction, undefined)
    })
  }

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

  it("guarantees: a refused ISO replacement cannot impersonate the original relative countdown", async () => {
    const m = await create({ schedules: [delayed] })
    const store = storeFor(m)
    const old = (await store.get(m.id))!.schedules[0]!
    const due = old.oneShotDueAt!
    delete tickArgs(h, old.automationID!).generation
    const api = h.ctx.experimental.automation, remove = api.delete
    Object.assign(api, { delete: (i: Parameters<typeof remove>[0]) => i.automationID === old.automationID
      ? remove(i) : Effect.fail(new Error("cleanup refused")) })
    now = due - 300_000
    failWrite(1, false, m)
    await assert.rejects(h.callRpc("update", { missionID: m.id, schedules: [
      { ...delayed, trigger: { type: "at", at: new Date(due).toISOString() } },
    ] }), /lost write/)
    assert.ok(!h.automations.has(old.automationID!))
    const rejected = [...h.automations.keys()].find(id => tickArgs(h, id).generation)!
    assert.ok(rejected)
    const saved = (await store.get(m.id))!.schedules[0]!
    assert.notEqual(saved.automationID, rejected)
    assert.equal(saved.oneShotDueAt, due)
    const tick = (id: string) => h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID!, id)
    assert.equal((await tick(saved.automationID!)).reason, "not-due")
    now = due
    assert.equal((await tick(rejected)).reason, "unverified-cadence")
    assert.equal((await tick(saved.automationID!)).outcome, "fired")
    assert.equal((await tick(saved.automationID!)).reason, "already-consumed")
    assert.equal(h.prompts.length, 1)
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

  // Simulate a journal missing its registration ID while keeping the
  // deadline and generation. The edit itself writes them all together.
  function loseRegistration(m: MissionDocV3, index: number) {
    const key = missionDocKey(storeFor(m).projectToken, m.id)
    const stored = h.storageData.get(key) as MissionDocV3
    assert.ok(stored.schedules[index]?.automationID)
    const schedules = stored.schedules.map((s, i) => i === index ? { ...s, automationID: undefined } : s)
    h.storageData.set(key, JSON.parse(JSON.stringify({ ...stored, schedules })))
  }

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

  for (const useNativeDate of [true, false]) {
    it(`ignores an old recurring tick before the relative deadline (native date: ${useNativeDate})`, async () => {
      const m = await create({ schedules })
      const args = () => ([...h.automations.values()][0]!.action as { args: Record<string, string> }).args
      const old = args()
      const api = h.ctx.experimental.automation, register = api.create
      const due = now + (useNativeDate ? 650_000 : 600_000)
      if (useNativeDate) Object.assign(api, {
        create: (input: Parameters<typeof register>[0]) => register(input).pipe(
          Effect.map(rule => Object.assign(rule, { nextDueAt: DateTime.makeUnsafe(due) })),
        ),
      })
      failWrite(1, true)
      await assert.rejects(h.callRpc("update", { missionID: m.id, schedules: [delayed] }), /lost write/)
      const tick = (input: Record<string, string>) => h.callTool("codenomad_mission_tick", input, m.sessionID!)
      const early = await tick(old)
      if (early.outcome === "fired") await h.callTool("mission_report", final, m.sessionID!)
      await restart(m)
      if (useNativeDate) {
        now = due - 100
        assert.equal((await tick(old)).outcome, "skipped")
      }
      const current = args()
      now = due + 100
      const onTime = await tick(current)
      assert.deepEqual([early.outcome, onTime.outcome, h.prompts.length], ["skipped", "fired", 1])
      await h.callTool("mission_report", final, m.sessionID!)
      assert.equal((await tick(current)).outcome, "skipped")
      assert.equal((await get(m.id)).runs.length, 1)
    })
  }

  it("recovers a legacy relative deadline from the native creation date without changing calendar RPC fields", async () => {
    const m = await create({ schedules: [delayed] })
    const wire = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.create.output)(m)
    const id = m.schedules[0]!.automationID!
    assert.deepEqual(wire.schedules, [{ ...delayed, automationID: id }])
    h.storageData.set(missionDocKey(storeFor(m).projectToken, m.id), JSON.parse(JSON.stringify(wire)))
    Object.assign(h.automations.get(id)!, { time: { created: DateTime.makeUnsafe(now) } })
    now += 300_000
    await restart(m)
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "daily" }, m.sessionID!)
    assert.equal((await tick()).outcome, "skipped")
    now += 300_000
    assert.equal((await tick()).outcome, "fired")
    assert.deepEqual([...h.automations.keys()], [id])
  })

  for (const first of [true, false]) {
    it(`links: refuses to restart an absent legacy countdown before staging a sibling (first: ${first})`, async () => {
      const m = await create({ schedules: [delayed] })
      const wire = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.create.output)(m)
      const store = storeFor(m)
      h.storageData.set(missionDocKey(store.projectToken, m.id), JSON.parse(JSON.stringify(wire)))
      const id = m.schedules[0]!.automationID!
      const rule = h.automations.get(id)!
      const due = now + 600_000
      h.automations.delete(id)
      now += 300_000
      const sibling = { ...schedules[0], id: "another" }
      const edit = () => h.callRpc("update", { missionID: m.id, expectedRevision: m.revision,
        schedules: first ? [delayed, sibling] : [sibling, delayed] })
      await assert.rejects(edit(), /deadline/)
      assert.equal(h.automations.size, 0)
      assert.deepEqual(h.deletedAutomations, [])
      assert.deepEqual((await store.get(m.id))!.schedules, wire.schedules)
      h.automations.set(id, Object.assign(rule, { nextDueAt: DateTime.makeUnsafe(due) }))
      await edit()
      assert.equal(h.automations.size, 2)
      const saved = (await store.get(m.id))!.schedules.find(s => s.id === delayed.id)!
      assert.deepEqual([saved.automationID, saved.oneShotDueAt], [id, due])
      now = due
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID!, id)).outcome, "fired")
    })
  }

  for (const pause of ["control", "edit"]) for (const past of [false, true]) for (const visible of [false, true]) {
    it(`proofs: suspension cannot renew a legacy duration (${pause}, past: ${past}, visible: ${visible})`, async () => {
      const m = await create({ schedules: [delayed] })
      const wire = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.create.output)(m)
      const store = storeFor(m)
      h.storageData.set(missionDocKey(store.projectToken, m.id), JSON.parse(JSON.stringify(wire)))
      const id = m.schedules[0]!.automationID!, original = h.automations.get(id)!
      const args = tickArgs(h, id)
      const due = now + 600_000
      Object.assign(original, { nextDueAt: DateTime.makeUnsafe(due) })
      if (!visible) h.automations.delete(id)
      now += 120_000
      const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: m.id, scheduleEnabled })
      if (pause === "edit" && !visible) {
        await assert.rejects(edit(false), /deadline/)
        assert.deepEqual((await store.get(m.id))!.schedules, wire.schedules)
        assert.equal(h.automations.size + h.deletedAutomations.length, 0)
        h.automations.set(id, original)
      }
      if (pause === "edit") await edit(false)
      else await control(m.id, "pause")
      assert.equal(h.automations.size, 0)
      await restart(m)
      now = due + (past ? 1 : -300_000)
      if (pause === "edit") await edit(true)
      else await control(m.id, "resume")
      const saved = (await store.get(m.id))!.schedules[0]!
      if (!visible && pause === "control") {
        assert.deepEqual([saved.automationID, saved.oneShotDueAt, h.automations.size], [id, undefined, 0])
        assert.equal((await h.callTool("codenomad_mission_tick", args, m.sessionID!, id)).reason, "not-due")
        return
      }
      assert.equal(saved.oneShotDueAt, due)
      assert.equal(h.automations.size, past ? 0 : 1)
      if (past) return
      const tick = () => h.callTool("codenomad_mission_tick", tickArgs(h, saved.automationID!), m.sessionID!, saved.automationID)
      assert.equal((await tick()).reason, "not-due")
      now = due
      assert.equal((await tick()).outcome, "fired")
      assert.equal((await tick()).outcome, "skipped")
    })
  }

  for (const route of ["manual", "move", "stop"]) {
    it(`first-pass: an active assignment supersedes a calendar failure or cancellation (${route})`, async () => {
      await h.dispose()
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
      const p = await create(), target = route === "move" ? await create() : p
      const c = await create({ parentID: p.id, schedules })
      const old = c.schedules[0]!.automationID!, args = tickArgs(h, old)
      const edit = (change: object) => h.callRpc("update", { missionID: c.id, ...change })
      if (route === "stop") await control(c.id, "stop")
      else await edit({ schedules: [{ ...schedules[0], enabled: false }] })
      assert.equal((await get(p.id)).nodes[0]?.status, route === "stop" ? "cancelled" : "failed")
      const saved = await edit(route === "stop" ? { schedules: [delayed], scheduleEnabled: true }
        : { schedules: [], ...(route === "move" ? { parentID: target.id } : {}) })
      assert.deepEqual([saved.status, saved.launches], [route === "stop" ? "idle" : "draft", 0])
      assert.equal((await get(target.id)).nodes[0]?.status, "ready")
      await assert.rejects(h.callTool("mission_report", final, target.sessionID!), /Resolve open/)
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, target.sessionID!)
      assert.equal(wait.waitingForChildren, route === "stop")
      if (route === "stop") {
        const id = saved.schedules[0].automationID, current = tickArgs(h, id)
        now += 600_000
        assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!, old)).outcome, "skipped")
        h.automations.delete(id)
        assert.equal((await h.callTool("codenomad_mission_tick", current, c.sessionID!, id)).outcome, "fired")
      } else await control(c.id, "start")
      await h.callTool("mission_report", final, c.sessionID!)
      assert.equal((await get(target.id)).autonomy?.turns, Number(route === "stop"))
      assert.equal((await get(c.id)).launches, 1)
      await h.callTool("mission_report", final, target.sessionID!)
      assert.equal((await get(target.id)).status, "completed")
    })
  }

  for (const native of ["missing", "listed", "sibling", "unavailable"]) {
    it(`publication: an inherited ID alone cannot keep an autonomous parent waiting (${native})`, async () => {
      await h.dispose()
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
      const p = await create()
      const sibling = { ...schedules[0], id: "another" }
      const m = await create({ parentID: p.id, schedules: [delayed, ...(native === "sibling" ? [sibling] : [])] })
      const wire = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.create.output)(m)
      const store = storeFor(m)
      h.storageData.set(missionDocKey(store.projectToken, m.id), JSON.parse(JSON.stringify(wire)))
      const id = m.schedules[0]!.automationID!, original = h.automations.get(id)!
      h.automations.delete(id)
      await control(m.id, "pause")
      await restart(m)
      if (native === "listed") h.automations.set(id, original)
      await control(m.id, "resume")
      const saved = (await store.get(m.id))!.schedules[0]!
      assert.deepEqual([saved.automationID, saved.oneShotDueAt], [id, undefined])
      const api = h.ctx.experimental.automation, { list } = api
      if (native === "unavailable") Object.assign(api, { list: () => Effect.fail(new Error("offline")) })
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID!, background: [] }))
      const parent = await get(p.id)
      assert.equal(parent.autonomy?.phase, native === "missing" ? "working" : "children")
      assert.equal(parent.autonomy?.turns, Number(native === "missing"))
      if (native === "unavailable") {
        Object.assign(api, { list })
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID!, background: [] }))
        assert.equal((await get(p.id)).autonomy?.turns, 1)
      }
      assert.equal(h.automations.size, Number(native === "listed" || native === "sibling"))
      assert.equal(h.prompts.filter(row => row.sessionID === m.sessionID).length, 0)
      if (native === "missing" || native === "unavailable") {
        const child = (await store.get(m.id))!
        assert.deepEqual([child.schedules[0]?.automationID, child.schedules[0]?.oneShotDueAt, child.launches], [id, undefined, 0])
        assert.equal((await get(p.id)).nodes[0]?.status, "failed")
        await h.callTool("mission_report", final, p.sessionID!)
        assert.equal((await get(p.id)).status, "completed")
      } else await assert.rejects(h.callTool("mission_report", final, p.sessionID!), /Resolve open/)
    })
  }

  for (const past of [false, true]) for (const legacy of [false, true]) {
    it(`publication: toggling one countdown keeps its instant and the sibling (${past}, legacy: ${legacy})`, async () => {
      const sibling = { ...schedules[0], id: "another" }
      const m = await create({ schedules: [delayed, sibling] })
      const [old, other] = m.schedules
      const store = storeFor(m)
      const due = (await store.get(m.id))!.schedules[0]!.oneShotDueAt!
      const id = old!.automationID!, prior = tickArgs(h, id)
      if (legacy) {
        const wire = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.create.output)(m)
        h.storageData.set(missionDocKey(store.projectToken, m.id), JSON.parse(JSON.stringify(wire)))
        Object.assign(h.automations.get(id)!, { nextDueAt: DateTime.makeUnsafe(due) })
      }
      const edit = (enabled: boolean) => h.callRpc("update", { missionID: m.id, schedules: [{ ...delayed, enabled }, sibling] })
      now = due - 480_000
      await edit(false)
      assert.deepEqual([...h.automations.keys()], [other!.automationID])
      now = due + (past ? 100 : -300_000)
      await edit(true)
      const saved = (await store.get(m.id))!.schedules[0]!
      assert.equal(saved.oneShotDueAt, due)
      assert.equal(h.automations.size, past ? 1 : 2)
      assert.ok(h.automations.has(other!.automationID!))
      assert.equal((await h.callTool("codenomad_mission_tick", prior, m.sessionID!, id)).outcome, "skipped")
      if (past) return assert.equal(saved.automationID, undefined)
      const tick = () => h.callTool("codenomad_mission_tick", tickArgs(h, saved.automationID!), m.sessionID!, saved.automationID)
      assert.equal((await tick()).reason, "not-due")
      now = due
      assert.equal((await tick()).outcome, "fired")
      assert.equal((await tick()).outcome, "skipped")
      assert.equal(h.prompts.length, 1)
    })
  }

  for (const change of ["dispatch", "missing", "before due", "no receipt", "unknown", "different ID", "different generation"]) {
    it(`inventory-change: suspending a legacy duration keeps the verified instant (${change})`, async () => {
      await h.dispose()
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
      const m = await create({ schedules: [delayed] })
      const store = storeFor(m), key = missionDocKey(store.projectToken, m.id)
      const wire = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.create.output)(m)
      h.storageData.set(key, JSON.parse(JSON.stringify(wire)))
      if (change === "no receipt") loseRegistration(m, 0)
      const id = m.schedules[0]!.automationID!, row = h.automations.get(id)!, args = tickArgs(h, id)
      const due = now + 600_000
      if (change !== "unknown") Object.assign(row, { nextDueAt: DateTime.makeUnsafe(due) })
      const api = h.ctx.experimental.automation, { list } = api
      const tick = () => h.callTool("codenomad_mission_tick", args, m.sessionID!, id)
      let reads = 0, pending: ReturnType<typeof tick> | undefined
      Object.assign(api, { list: (input: Parameters<typeof list>[0]) => {
        if (++reads === 2) {
          now = change === "before due" ? due - 20_000 : due
          h.automations.delete(id)
          if (change === "dispatch") pending = tick()
          if (change === "different ID") h.automations.set("aut_other", { ...row, id: "aut_other" })
          if (change === "different generation") h.automations.set(id, {
            ...row, action: { ...row.action as object, args: { ...args, generation: 42 } },
          })
        }
        return list(input)
      } })
      const edit = (scheduleEnabled: boolean, expectedRevision: number) => h.callTool("mission_manage", {
        action: "update", missionID: m.id, scheduleEnabled, expectedRevision,
      }, m.sessionID!)
      const pause = edit(false, m.revision)
      if (change === "unknown" || change.startsWith("different")) {
        await assert.rejects(pause, /deadline|registration/i)
        assert.deepEqual((await store.get(m.id))!.schedules, wire.schedules)
        assert.deepEqual(h.deletedAutomations, [])
        return
      }
      const paused = await pause
      if (pending) assert.equal((await pending).outcome, "skipped")
      assert.equal(h.prompts.length, 0)
      const saved = (await store.get(m.id))!.schedules[0]!
      assert.deepEqual([saved.automationID, saved.oneShotDueAt, saved.lastTickAt], [undefined, due, undefined])
      await edit(true, paused.revision)
      const next = (await store.get(m.id))!.schedules[0]!
      assert.equal(next.oneShotDueAt, due)
      assert.equal((await tick()).outcome, "skipped")
      if (change === "before due") {
        const fresh = next.automationID!, proof = tickArgs(h, fresh)
        assert.deepEqual(h.automations.get(fresh)?.trigger, { type: "at", at: new Date(due).toISOString() })
        now = due
        h.automations.delete(fresh)
        assert.equal((await h.callTool("codenomad_mission_tick", proof, m.sessionID!, fresh)).outcome, "fired")
        assert.equal((await h.callTool("codenomad_mission_tick", proof, m.sessionID!, fresh)).outcome, "skipped")
      }
      assert.equal(h.automations.size, 0)
      assert.equal(h.prompts.length, Number(change === "before due"))
    })
  }

  it("publication: disabling a rule cannot erase the only evidence of a missing legacy countdown", async () => {
    const sibling = { ...schedules[0], id: "another" }
    const m = await create({ schedules: [delayed, sibling] })
    const wire = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.create.output)(m)
    const store = storeFor(m)
    h.storageData.set(missionDocKey(store.projectToken, m.id), JSON.parse(JSON.stringify(wire)))
    h.automations.delete(m.schedules[0]!.automationID!)
    await assert.rejects(h.callRpc("update", { missionID: m.id, schedules: [{ ...delayed, enabled: false }, sibling] }), /deadline/)
    assert.deepEqual((await store.get(m.id))!.schedules, wire.schedules)
    assert.deepEqual([...h.automations.keys()], [m.schedules[1]!.automationID])
  })

  it("proofs: an unknown countdown cannot supersede the coordinator's paused pass", async () => {
    const m = await create({ schedules: [delayed], start: true })
    const store = storeFor(m)
    await store.update(m.id, undefined, cur => ({ ...cur, schedules: cur.schedules.map(s => ({ ...s, oneShotDueAt: undefined })) }))
    const id = m.schedules[0]!.automationID!
    h.automations.delete(id)
    await control(m.id, "pause")
    now += 700_000
    await control(m.id, "resume")
    const current = await get(m.id)
    assert.deepEqual([current.status, current.runs.length, current.runs[0]?.id], ["running", 1, m.runs[0]?.id])
    assert.equal(h.commands.filter(cmd => cmd.text === "resume").length, 1)
    assert.equal(h.automations.size, 0)
    await h.callTool("mission_report", final, m.sessionID!)
    assert.equal(h.automations.size, 0)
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

  for (const route of ["startup", "attach", "refused", "sibling", "completed", "failed"]) {
    it(`conversion: an exhausted calendar publishes the withdrawal and keeps manual work open (${route})`, async () => {
      await h.dispose()
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
      const prior = route === "completed" || route === "failed"
      const p = await create(), once = { ...delayed, id: "once", name: "Once" }
      const extra = route === "sibling" ? schedules : []
      const c = await create({ parentID: route === "startup" ? p.id : null, schedules: [once, ...extra], start: prior })
      if (prior) await h.callTool("mission_report", { outcome: route, summary: "Result" }, c.sessionID!)
      const before = await get(c.id), id = before.schedules[0]!.automationID!, args = tickArgs(h, id)
      const edit = (fields: object, expectedRevision: number) => h.callRpc("update", { missionID: c.id, expectedRevision, ...fields })
      now += 600_001
      assert.ok(h.automations.delete(id))
      if (route === "startup") {
        await new MissionRuntimeV3(h.ctx, storeFor(c), { now: () => now }).reconcileStartup({ missionIDs: [c.id] })
        assert.equal((await get(c.id)).status, "failed")
      } else {
        if (route === "refused") {
          failWrite(1, false, c)
          await assert.rejects(edit({ parentID: p.id }, before.revision), /lost write/)
          assert.deepEqual(await get(c.id), before)
          assert.equal((await get(p.id)).nodes.length, 0)
        }
        await edit({ parentID: p.id }, before.revision)
      }
      const saved = await get(c.id)
      if (route !== "startup") {
        assert.equal(saved.revision, before.revision + 1)
        assert.deepEqual([saved.schedules[0]?.automationID, saved.schedules[0]?.lastTickAt], [undefined, undefined])
        assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!, id)).outcome, "skipped")
        assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!)).outcome, "skipped")
      }
      if (route === "attach") {
        const next = await edit({ schedules: [once, ...schedules], scheduleEnabled: true }, saved.revision)
        assert.ok(next.schedules[1].automationID)
        assert.equal((await get(p.id)).nodes[0]?.status, "ready")
      }
      await edit({ schedules: [], compact: true }, (await get(c.id)).revision)
      const manual = await get(c.id), link = (await get(p.id)).nodes[0]!
      assert.deepEqual([manual.status, link.status, manual.launches], prior ? [route, route, 1] : ["draft", "ready", 0])
      if (!prior) {
        await assert.rejects(h.callTool("mission_report", final, p.sessionID!), /Resolve open/)
        await control(c.id, "start")
        await h.callTool("mission_report", final, c.sessionID!)
      } else assert.equal(link.summary, "Result")
      await h.callTool("mission_report", final, p.sessionID!)
      assert.equal((await get(p.id)).status, "completed")
    })
  }

  for (const repair of ["startup", "refused edit"]) for (const end of ["provider", "implicit", "silent", "provider waiting", "report waiting"]) {
    it(`calendar repair publishes the last pass on the existing link (${repair}, ${end})`, async () => {
      await h.dispose()
      let refuse = ""
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now,
        failStorageSet: key => {
          if (key !== refuse) return false
          refuse = ""
          now += 600_001
          return true
        } })
      const implicit = end === "implicit", waiting = end.endsWith("waiting")
      const adopt = (id: string) => {
        h.sessions.set(id, { id, title: id, projectID: "prj_demo" })
        return id
      }
      const p = await create({ sessionID: waiting ? adopt("ses_parent") : undefined })
      const c = await create({ parentID: p.id, start: true, schedules: [delayed], autoReport: end !== "silent",
        sessionID: implicit ? adopt("ses_child") : undefined })
      const sessionID = c.sessionID!, store = storeFor(c), key = missionDocKey(store.projectToken, c.id)
      await h.callTool("mission_report", final, sessionID)
      now++
      await control(c.id, "start")
      if (implicit) {
        h.goals.set(sessionID, { ...h.goals.get(sessionID)!, status: "complete", updatedAt: ++now })
        await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
      } else if (end === "report waiting") {
        await h.callTool("mission_report", { outcome: "failed", summary: "Rejected" }, sessionID)
      } else {
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Rejected" } })
        await waitUntil(() => (h.storageData.get(key) as MissionDocV3).status === "idle")
      }
      if (waiting) {
        await create({ parentID: p.id })
        const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID!)
        assert.equal(wait.waitingForChildren, true)
      }
      const before = await get(c.id)
      if (repair === "startup") {
        assert.ok(h.automations.delete(c.schedules[0]!.automationID!))
        now += 600_001
        await new MissionRuntimeV3(h.ctx, store, { now: () => now }).reconcileStartup({ missionIDs: [c.id] })
      } else {
        refuse = key
        await assert.rejects(h.callRpc("update", { missionID: c.id, schedules: [] }), /storage write failed/)
      }
      const saved = await get(c.id), link = (await get(p.id)).nodes[0]!
      const status = implicit ? "completed" : "failed", summary = implicit ? undefined : "Rejected"
      assert.equal(before.runs.at(-1)?.summary, summary)
      assert.deepEqual([saved.runs, saved.reports, saved.launches], [before.runs, before.reports, 2])
      assert.equal(saved.schedules[0]?.lastOutcome, repair === "startup" ? "skipped" : "failed")
      assert.deepEqual([saved.status, link.status, link.summary], [status, status, end === "silent" ? undefined : summary])
    })
  }

  for (const childFirst of [true, false]) for (const sibling of [false, true]) {
    it(`retirement: startup settles a missing one-shot before publishing its link (child first: ${childFirst}, sibling: ${sibling})`, async () => {
      await h.dispose()
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
      const once = { ...delayed, id: "once", name: "Once" }
      const extra = sibling ? schedules : []
      const earlier = childFirst && await create({ schedules: [once, ...extra] })
      const p = await create()
      const c = earlier || await create({ parentID: p.id, schedules: [once, ...extra] })
      if (earlier) await h.callRpc("update", { missionID: c.id, parentID: p.id })
      const id = c.schedules[0]!.automationID!, args = tickArgs(h, id)
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID!)
      assert.equal(wait.waitingForChildren, true)
      assert.ok(h.automations.delete(id))
      now += 600_000
      await restart(c)
      const child = await get(c.id), link = await get(p.id)
      assert.deepEqual([child.schedules[0]?.automationID, child.schedules[0]?.lastTickAt, child.launches], [undefined, undefined, 0])
      assert.deepEqual([link.nodes[0]?.status, link.autonomy?.turns], sibling ? ["ready", 0] : ["failed", 1])
      for (const origin of [id, undefined]) {
        assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID!, origin)).outcome, "skipped")
      }
      const edited = await h.callRpc("update", { missionID: c.id, expectedRevision: (await get(c.id)).revision,
        schedules: [...child.schedules, { ...schedules[0], id: "next" }], scheduleEnabled: true })
      assert.equal(edited.schedules[0].automationID, undefined)
      assert.equal(edited.schedules[1].automationID === c.schedules[1]?.automationID, sibling)
      const next = edited.schedules.at(-1).automationID
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, next), c.sessionID!, next)).outcome, "fired")
      await h.callTool("mission_report", final, c.sessionID!)
      assert.equal((await get(p.id)).autonomy?.turns, 1)
      assert.equal(h.prompts.filter(row => row.sessionID === c.sessionID).length, 1)
      await h.callTool("mission_report", final, p.sessionID!)
      assert.equal((await get(p.id)).status, "completed")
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

  for (const proof of ["creation", "deadline"]) {
    it(`identity: rollback preserves the native countdown and a child report during staged cleanup (${proof})`, async () => {
      const m = await create({ schedules: [delayed] })
      const c = await create({ parentID: m.id })
      const store = storeFor(m)
      const key = missionDocKey(store.projectToken, m.id)
      const wire = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.create.output)((await store.get(m.id))!)
      h.storageData.set(key, JSON.parse(JSON.stringify(wire)))
      const original = m.schedules[0]!.automationID!
      const due = now + 600_000
      Object.assign(h.automations.get(original)!, proof === "creation"
        ? { time: { created: DateTime.makeUnsafe(now) } } : { nextDueAt: DateTime.makeUnsafe(due) })
      now += 300_000
      const api = h.ctx.experimental.automation, remove = api.delete
      let reported = false
      Object.assign(api, { delete: (i: Parameters<typeof remove>[0]) => i.automationID === original ? remove(i)
        : remove(i).pipe(Effect.tap(() => Effect.promise(async () => {
          await h.callTool("mission_report", final, c.sessionID!)
          reported = true
        }))) })
      failWrite(1, false, m)
      await assert.rejects(h.callRpc("update", { missionID: m.id, schedules }), /lost write/)
      assert.ok(reported)
      const saved = (await store.get(m.id))!
      assert.deepEqual([saved.nodes[0]?.status, saved.nodes[0]?.summary], ["completed", final.summary])
      const rule = saved.schedules[0]!
      assert.equal(rule.oneShotDueAt, due)
      assert.notEqual(rule.automationID, original)
      assert.deepEqual([...h.automations.keys()], [rule.automationID])
      assert.deepEqual(h.automations.get(rule.automationID!)!.trigger, { type: "at", at: new Date(due).toISOString() })
      const tick = () => h.callTool("codenomad_mission_tick", tickArgs(h, rule.automationID!), m.sessionID!, rule.automationID)
      assert.equal((await tick()).reason, "not-due")
      now = due
      assert.equal((await tick()).outcome, "fired")
      assert.equal((await tick()).outcome, "skipped")
      assert.equal(h.prompts.filter(p => p.sessionID === m.sessionID).length, 1)
    })
  }

  for (const proof of ["creation", "deadline", "unknown"]) {
    it(`handoff: preserves a legacy countdown across a refused edit before startup (${proof})`, async () => {
      const m = await create({ schedules: [delayed] })
      const wire = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.create.output)(m)
      const store = storeFor(m)
      h.storageData.set(missionDocKey(store.projectToken, m.id), JSON.parse(JSON.stringify(wire)))
      const id = m.schedules[0]!.automationID!
      const due = now + 600_000
      if (proof === "creation") Object.assign(h.automations.get(id)!, { time: { created: DateTime.makeUnsafe(now) } })
      if (proof === "deadline") Object.assign(h.automations.get(id)!, { nextDueAt: DateTime.makeUnsafe(due) })
      now += 300_000
      failWrite(1, false, m)
      await assert.rejects(h.callRpc("update", { missionID: m.id, schedules: [] }))
      const saved = (await store.get(m.id))!.schedules[0]!
      assert.deepEqual([...h.automations.keys()], [saved.automationID])
      if (proof === "unknown") return assert.equal(saved.automationID, id)
      assert.notEqual(saved.automationID, id)
      assert.equal(saved.oneShotDueAt, due)
      assert.deepEqual(h.automations.get(saved.automationID!)!.trigger, { type: "at", at: new Date(due).toISOString() })
      const tick = () => h.callTool("codenomad_mission_tick", tickArgs(h, saved.automationID!), m.sessionID!)
      assert.equal((await tick()).reason, "not-due")
      now = due
      assert.equal((await tick()).outcome, "fired")
      assert.equal((await tick()).outcome, "skipped")
      assert.equal(h.prompts.length, 1)
    })
  }

  for (const status of ["idle", "paused"]) for (const proof of ["normalized", "unknown", "ambiguous"]) {
    it(`combined: preserves an unacknowledged countdown across a refused removal (${status}, ${proof})`, async () => {
      const api = h.ctx.experimental.automation
      const { create: register, list } = api
      let due = 0
      Object.assign(api, {
        create: (input: Parameters<typeof register>[0]) => register(input).pipe(Effect.flatMap(row => {
          due = now + 600_000
          if (proof !== "unknown") Object.assign(row, {
            time: { created: DateTime.makeUnsafe(now) }, nextDueAt: DateTime.makeUnsafe(due),
            trigger: { type: "at", at: new Date(due).toISOString() },
          })
          if (status === "paused") return Effect.fail(new Error("lost receipt"))
          failWrite(1)
          return Effect.succeed(row)
        })),
        list: () => status === "paused" ? Effect.fail(new Error("offline")) : list(),
      })
      if (status === "idle") await assert.rejects(create({ schedules: [delayed] }), /lost write/)
      else await create({ schedules: [delayed] })
      Object.assign(api, { create: register, list })
      const [old] = h.automations.values()
      assert.ok(old)
      const id = tickArgs(h, old.id).missionID as string
      const m = await get(id)
      const store = storeFor(m)
      const before = (await store.get(id))!.schedules[0]!
      assert.deepEqual([m.status, before.automationID, before.oneShotDueAt], [status, undefined, undefined])
      if (proof === "ambiguous") h.automations.set("duplicate", { ...old, id: "duplicate" })
      now = due - 300_000
      failWrite(1, false, m)
      const edit = h.callRpc("update", { missionID: id, schedules: [] })
      if (proof !== "normalized") {
        await assert.rejects(edit)
        assert.deepEqual(h.deletedAutomations, [])
        assert.equal(h.automations.has(old.id), true)
        return
      }
      await assert.rejects(edit, /lost write/)
      assert.equal((await get(id)).status, status)
      if (status === "paused") {
        await restart(m)
        await control(id, "resume")
      }
      const saved = (await store.get(id))!.schedules[0]!
      assert.equal(saved.oneShotDueAt, due)
      assert.deepEqual([...h.automations.keys()], [saved.automationID])
      const tick = () => h.callTool("codenomad_mission_tick", tickArgs(h, saved.automationID!), m.sessionID!)
      assert.equal((await tick()).reason, "not-due")
      now = due
      assert.equal((await tick()).outcome, "fired")
      assert.equal((await tick()).outcome, "skipped")
      assert.equal(h.prompts.length, 1)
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

  it("keeps the original countdown when renaming an unspent relative one-shot", async () => {
    const once = { ...schedules[0], trigger: { type: "at", at: "in 10 minutes" } }
    const m = await create({ schedules: [once] })
    now += 60_000
    await h.callRpc("update", { missionID: m.id, schedules: [{ ...once, name: "Renamed" }] })
    await restart(m)
    const saved = (await get(m.id)).schedules[0]!
    assert.equal(saved.name, "Renamed")
    assert.deepEqual([...h.automations.keys()], [m.schedules[0]!.automationID])
    assert.equal(saved.automationID, m.schedules[0]!.automationID)
  })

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

  for (const failed of ["status acknowledgement", "rule write", "parent write", "interrupt write", "interrupt acknowledgement"]) {
    it(`finishes native stop and repairs the parent after a lost ${failed}`, async () => {
      const parent = await create()
      const m = await create({ parentID: parent.id, start: true, schedules })
      h.sessions.set("ses_worker", { id: "ses_worker", title: "Work", projectID: m.projectID, parentID: m.sessionID })
      await h.callTool("mission_task", { action: "create", key: "worker", status: "running", sessionID: "ses_worker" }, m.sessionID!)
      const index = failed.startsWith("interrupt") ? 3 : failed === "rule write" ? 2 : 1
      failWrite(index, failed.endsWith("acknowledgement"), failed === "parent write" ? parent : m)
      await control(m.id, "stop").catch(() => undefined)
      assert.equal((await get(m.id)).status, "stopped")
      assert.deepEqual(h.interruptedSessions, ["ses_worker", m.sessionID])
      assert.equal(h.goals.get(m.sessionID!), null)
      await control(m.id, "stop")
      assert.deepEqual(h.interruptedSessions, ["ses_worker", m.sessionID])
      assert.equal((await get(parent.id)).nodes[0]?.status, "cancelled")
      assert.equal((await get(m.id)).schedules[0]?.automationID, undefined)
      assert.equal(h.automations.size, 0)
    })
  }

  for (const lost of [false, true]) it(`cancels the queued opening when the final report settles (lost receipt: ${lost})`, async () => {
    const m = await create({ schedules })
    const waiting = holdCall(h, "prompt", id => id === m.sessionID)
    const launch = control(m.id, "start")
    await waiting
    if (lost) failWrite(1, true)
    const result = await h.callTool("mission_report", final, m.sessionID!).catch(() => undefined)
    await launch
    assert.equal((await get(m.id)).status, "idle")
    assert.equal(h.prompts.length, 0)
    assert.equal(result?.report.summary, final.summary)
    assert.equal(h.goals.get(m.sessionID!), null)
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

  for (const side of ["parent", "child"]) it(`keeps a confirmed child and link when the ${side}'s write acknowledgement was lost`, async () => {
    const root = await create({ start: false })
    const key = missionDocKey(storeFor(root).projectToken, root.id)
    const set = h.ctx.storage.set
    Object.assign(h.ctx.storage, {
      set: (...args: Parameters<typeof set>) => (args[0] === key) !== (side === "parent") ? set(...args)
        : set(...args).pipe(Effect.andThen(Effect.fail(new Error("lost acknowledgement")))),
    })
    const child = await create({ parentID: root.id, start: false })
    const link = (await get(root.id)).nodes[0]
    assert.ok(link?.kind === "mission")
    assert.equal(link.childMissionID, child.id)
    assert.ok(h.sessions.has(child.sessionID!))
    assert.equal((await get(child.id)).parentID, root.id)
  })

  for (const change of ["session", "identity"]) {
    it(`fences a worker report when its ${change} changes after tool resolution`, async () => {
      const m = await create()
      await h.callTool("mission_task", { action: "create", key: "job", status: "running", sessionID: "ses_old" }, m.sessionID!)
      const key = missionDocKey(storeFor(m).projectToken, m.id)
      const scan = h.ctx.storage.scan
      Object.assign(h.ctx.storage, {
        scan: (...args: Parameters<typeof scan>) => scan(...args).pipe(Effect.tap(() => Effect.sync(() => {
          Object.assign(h.ctx.storage, { scan })
          const doc = h.storageData.get(key) as unknown as MissionDocV3
          const patch = change === "session" ? { sessionID: "ses_new" } : { id: "nod_replacement" }
          h.storageData.set(key, JSON.parse(JSON.stringify({ ...doc, revision: doc.revision + 1, nodes: [{ ...doc.nodes[0], ...patch }] })))
        }))),
      })
      await assert.rejects(h.callTool("mission_report", final, "ses_old"), /changed/)
      const current = await get(m.id)
      assert.equal(current.nodes[0]?.status, "running")
      assert.equal(current.reports.length, 0)
    })
  }

  for (const route of ["missing", "remove", "disable", "manual"]) {
    it(`zero: an adopted Goal keeps the admitted pass policy when the calendar empties (${route})`, async () => {
      const sessionID = "ses_adopted"
      h.sessions.set(sessionID, { id: sessionID, title: "Test", projectID: "prj_demo" })
      const scheduled = route !== "manual"
      const m = await create({ sessionID, start: true, schedules: [{ ...delayed, enabled: scheduled }] })
      if (route === "missing") {
        now += 600_001
        assert.ok(h.automations.delete(m.schedules[0]!.automationID!))
      }
      const saved = await h.callRpc("update", { missionID: m.id, expectedRevision: m.revision, title: "Revised",
        schedules: route === "remove" ? [] : [{ ...delayed, enabled: route === "missing" }] })
      assert.equal(saved.schedules.some((s: { enabled: boolean }) => s.enabled), false)
      const idle = async () => {
        h.goals.set(sessionID, { ...h.goals.get(sessionID)!, status: "complete" })
        await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
      }
      await idle()
      const current = await get(m.id), status = scheduled ? "completed" : "running"
      assert.deepEqual([current.status, current.runs[0]?.status, current.runs[0]?.trigger, current.launches], [status, status, "manual", 1])
      if (scheduled) {
        await control(m.id, "start")
        await idle()
        assert.equal((await get(m.id)).status, "running")
      }
      await h.callTool("mission_report", final, sessionID)
    })
  }

  for (const source of ["shell", "report", "draft"]) for (const outcome of ["completed", "failed"] as const) {
    if (source === "draft" && outcome === "failed") continue
    it(`zero: resume keeps an acquired prerequisite without a live calendar (${source}, ${outcome})`, async () => {
      await h.dispose()
      let release!: () => void, entered!: () => void
      const gate = new Promise<void>(resolve => { release = resolve })
      const started = new Promise<void>(resolve => { entered = resolve })
      h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
        runShell: async () => { entered(); await gate; return { exitCode: outcome === "completed" ? 0 : 1, output: "Result" } } })
      const parent = await create(), shell = source === "shell"
      const rule = shell ? { ...schedules[0], kind: "shell", command: "synthetic" } : schedules[0]!
      const child = await create({ parentID: parent.id, schedules: [rule], start: source === "report" })
      const key = (await get(parent.id)).nodes[0]!.key
      await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [key] }, parent.sessionID!)
      if (shell) {
        const id = child.schedules[0]!.automationID!
        const job = h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID!, id)
        try {
          await started
          await h.callRpc("control", { missionID: child.id, action: "pause", graceful: true })
          await h.callRpc("update", { missionID: child.id, schedules: [] })
        } finally { release(); await job }
      } else {
        if (source === "report") await h.callTool("mission_report", { outcome, summary: "Result" }, child.sessionID!)
        await h.callRpc("update", { missionID: child.id, scheduleEnabled: false })
        await h.callRpc("update", { missionID: child.id, schedules: [{ ...rule, enabled: false }] })
      }
      const before = await get(child.id)
      assert.equal(before.status, "paused")
      await control(child.id, "resume")
      const saved = await get(child.id), nodes = (await get(parent.id)).nodes
      assert.deepEqual([saved.runs, saved.launches], [before.runs, before.launches])
      assert.deepEqual([saved.status, ...nodes.map(n => n.status)], source === "draft"
        ? ["draft", "ready", "pending"] : [outcome, outcome, outcome === "completed" ? "ready" : "pending"])
    })
  }

  it("does not invent a running pass after removing a paused calendar", async () => {
    const m = await create({ schedules })
    await control(m.id, "pause")
    await h.callRpc("update", { missionID: m.id, schedules: [] })
    await control(m.id, "resume")
    const doc = await get(m.id)
    assert.deepEqual([doc.status, doc.runs.length, h.commands.length], ["draft", 0, 0])
  })

  it("reuses settled task keys on manual launches of a scheduled Mission", async () => {
    const m = await create({ schedules, start: true })
    const task = { action: "create", key: "review" }
    await h.callTool("mission_task", task, m.sessionID!)
    await h.callTool("mission_report", { ...final, taskKey: task.key }, m.sessionID!)
    await h.callTool("mission_report", final, m.sessionID!)
    await control(m.id, "start")
    const { mission } = await h.callTool("mission_task", task, m.sessionID!)
    assert.equal(mission.nodes[0].status, "ready")
    assert.equal(mission.reports[0].summary, "Done")
    assert.notEqual(mission.reports[0].nodeKey, task.key)
  })

  for (const action of ["reconcile", "report"]) {
    it(`leaves settlement to the shell during ${action}`, async () => {
      const m = await create({ schedules: [{ ...schedules[0], kind: "shell", command: "synthetic" }] })
      const runtime = new MissionRuntimeV3(h.ctx, storeFor(m), {
        runShell: async () => {
          if (action === "reconcile") await restart(m)
          else await h.callTool("mission_report", final, m.sessionID!)
          return { exitCode: 1, output: "shell failed" }
        },
      })
      const tick = await runtime.handleScheduleTick(m.id, "daily")
      const doc = await get(m.id)
      assert.deepEqual([tick.outcome, doc.runs.at(-1)?.summary, h.commands.length], ["failed", "shell failed", 0])
      assert.equal(doc.summary, undefined)
    })
  }

  it("fails an orphaned shell even after its rule was removed, without waking the coordinator", async () => {
    const m = await create({ start: false })
    const run = { id: "run_interrupted", trigger: "schedule", shell: true, scheduleID: "removed", status: "running", startedAt: now }
    h.storageData.set(missionDocKey(storeFor(m).projectToken, m.id), JSON.parse(JSON.stringify({ ...m, status: "running", runs: [run] })))
    await restart(m)
    const doc = await get(m.id)
    assert.deepEqual([doc.status, doc.runs[0]?.status, h.commands.length], ["failed", "failed", 0])
  })

  it("restores only missing, unspent absolute one-shots", async () => {
    const dates = ["2027-01-02T00:00Z", "2026-01-02T00:00Z", "in 10 minutes"]
    const m = await create({ schedules: dates.map(at => ({ ...schedules[0], id: at, trigger: { type: "at", at } })) })
    assert.equal(h.automations.size, 3)
    h.automations.clear()
    now = Date.UTC(2026, 1, 1)
    await restart(m)
    await restart(m)
    assert.deepEqual([...h.automations.values()].map(rule => rule.trigger), [{ type: "at", at: dates[0] }])
    assert.deepEqual([...h.automations.keys()], [(await get(m.id)).schedules[0]?.automationID])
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

  for (const phase of ["quota", "working"]) it(`${phase === "quota" ? "handoff" : "combined"}: rechecks ${phase} when release observes its provisional turn`, async () => {
    await h.dispose()
    h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
    const root = await create({ schedules })
    const child = await create({ parentID: root.id })
    await h.callRpc("update", { missionID: root.id, scheduleEnabled: false })
    const store = storeFor(child)
    const pending = phase === "working" ? child : await store.update(child.id, undefined, cur => ({
      ...cur, autonomy: { ...cur.autonomy!, phase: "quota", attempts: 1, retryAt: now - 1 },
    }))
    const runtime = new MissionRuntimeV3(h.ctx, store, { now: () => ++now })
    const verify = store.verifyWakePath.bind(store)
    let captured = false
    store.verifyWakePath = async (...args) => {
      const result = await verify(...args)
      if (result === "blocked" && !captured) {
        const provisional = await store.get(child.id)
        assert.equal(provisional?.autonomy?.phase, "working")
        await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
        captured = true
      }
      return result
    }
    if (phase === "working") {
      h.sessions.get(child.sessionID!)!.time = { idle: DateTime.makeUnsafe(++now) }
      await runtime.handleSessionIdle(child.sessionID!, 0)
    } else await runtime.autonomy.reconcile(pending)
    await waitUntil(() => captured, 600)
    await waitUntil(() => h.prompts.length === 2, 600)
    assert.deepEqual(h.prompts.map(p => p.sessionID), [child.sessionID, child.sessionID])
    const after = await store.get(child.id)
    assert.equal(after?.runs.at(-1)?.id, child.runs.at(-1)?.id)
    assert.equal(after?.autonomy?.turns, 1)
  })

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

  it("uses the active owner of a shared migrated conversation for the coordinator and its descendants", async () => {
    const active = await create()
    const store = storeFor(active)
    const previous = {
      ...active, id: "msn_previous", rootID: "msn_previous", title: "Previous launch",
      status: "completed", createdAt: active.createdAt - 1, runs: [],
    }
    h.storageData.set(missionDocKey(store.projectToken, previous.id), JSON.parse(JSON.stringify(previous)))
    const runtime = new MissionRuntimeV3(h.ctx, store)
    h.sessions.set("ses_sub", { id: "ses_sub", title: "Worker", parentID: active.sessionID })
    assert.equal((await store.findBySessionID(active.sessionID!))?.id, active.id)
    for (const id of [active.sessionID!, "ses_sub"]) {
      assert.equal((await runtime.resolveSessionContext(id)).missionID, active.id)
    }
  })

  it("leaves no Mission or conversation behind when its parent is full", async () => {
    const root = await create({ start: false })
    const nodes = Array.from({ length: MISSION_MAX_NODES }, (_, i) => ({
      id: `nod_${i}`, key: `task_${i}`, kind: "task", title: "Task", brief: "", role: "specialist",
      status: "ready", blockedBy: [], createdAt: 1, updatedAt: 1,
    }))
    const key = missionDocKey(projectTokenFor(root.projectID, root.projectCanonical), root.id)
    h.storageData.set(key, JSON.parse(JSON.stringify({ ...root, nodes })))
    await assert.rejects(create({ parentID: root.id }), /exceeds/)
    const { missions } = await h.callRpc("list")
    assert.deepEqual({ missions: missions.length, sessions: h.sessions.size }, { missions: 1, sessions: 1 })
  })

  it("cannot orphan a new child when its parent is being deleted", async () => {
    const root = await create({ start: false })
    const waiting = holdCall(h, "interrupt", id => id === root.sessionID)
    const removal = h.callRpc("delete", { missionID: root.id })
    await Promise.race([waiting, removal])
    const creation = create({ parentID: root.id, start: false })
    const [removed, created] = await Promise.allSettled([removal, creation])
    assert.ok(removed.status === "fulfilled" || created.status === "fulfilled")
    const { missions } = await h.callRpc("list")
    const ids = new Set(missions.map(({ mission }: { mission: MissionDocV3 }) => mission.id))
    for (const { mission } of missions) {
      assert.ok(!mission.parentID || ids.has(mission.parentID), "child points at a deleted parent")
    }
  })

  it("does not delete a child successfully moved out of a subtree being deleted", async () => {
    const root = await create({ start: false })
    const other = await create({ start: false })
    const child = await create({ parentID: root.id, start: false })
    const sibling = await create({ parentID: root.id, start: false })
    const waiting = holdCall(h, "interrupt", id => id === sibling.sessionID)
    const removal = h.callRpc("delete", { missionID: root.id })
    await Promise.race([waiting, removal])
    const move = h.callRpc("update", { missionID: child.id, parentID: other.id })
    const [removed, moved] = await Promise.allSettled([removal, move])
    assert.ok(removed.status === "fulfilled" || moved.status === "fulfilled")
    if (moved.status === "fulfilled") {
      assert.equal(h.removedSessions.includes(child.sessionID!), false, "moved coordinator removed")
      assert.equal((await get(child.id)).parentID, other.id)
    }
  })

  for (const [action, expected] of [["stop", "stopped"], ["pause", "paused"]] as const) {
    it(`keeps ${expected} state when the coordinator's final report arrives after ${action}`, async () => {
      const m = await create({ schedules, start: true })
      await control(m.id, action)
      const { mission, notifiedParent } = await h.callTool("mission_report", final, m.sessionID!)
      assert.equal(mission.status, expected)
      assert.equal(mission.reports.at(-1)?.summary, final.summary)
      assert.equal(notifiedParent, false)
      assert.equal((await get(m.id)).runs.at(-1)?.status, action === "pause" ? "running" : "stopped")
    })
  }

  it("does not deliver an opening prompt after a confirmed stop", async () => {
    const m = await create({ start: false, profiles: { coordinator: { agent: "build" } } })
    const waiting = holdCall(h, "get", id => id === m.sessionID && h.commands.length > 0)
    const launch = control(m.id, "start")
    await Promise.race([waiting, launch])
    await control(m.id, "stop")
    const delivered = h.prompts.length
    await launch
    assert.equal((await get(m.id)).status, "stopped")
    assert.equal(h.prompts.length, delivered, "prompt delivered after stop")
  })

  for (const trigger of ["manual", "scheduled"]) {
    it(`cancels a still-pending ${trigger} opening prompt when stopped`, async () => {
      const m = await create({ schedules })
      const waiting = holdCall(h, "prompt", id => id === m.sessionID)
      const launch = trigger === "manual" ? control(m.id, "start")
        : h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "daily" }, m.sessionID!)
      await waiting
      await control(m.id, "stop")
      await launch
      assert.equal(h.prompts.length, 0)
    })
  }

  it("cannot interrupt a new launch while the previous one is stopping", async () => {
    const m = await create()
    const waiting = holdCall(h, "interrupt", id => id === m.sessionID)
    const stop = control(m.id, "stop")
    await waiting
    const launch = control(m.id, "start").then(() => h.interruptedSessions.length, () => undefined)
    await stop
    const atLaunch = await launch
    if (atLaunch !== undefined) assert.equal(atLaunch, h.interruptedSessions.length)
    else assert.equal((await get(m.id)).status, "stopped")
  })

  it("keeps a refused graceful pause retryable with the original revision", async () => {
    const m = await create({ schedules, start: true })
    const pause = () => h.callRpc("control", { missionID: m.id, expectedRevision: m.revision, action: "pause", graceful: true })
    refuseGoal = true
    await assert.rejects(pause(), { data: { code: "conflict" } })
    assert.deepEqual(await get(m.id), m)
    assert.equal(h.goals.get(m.sessionID!)?.status, "active")
    assert.equal(h.automations.size, 1)
    refuseGoal = false
    const { mission } = await pause()
    assert.equal(mission.status, "paused")
    assert.equal(h.goals.get(m.sessionID!)?.status, "paused")
    assert.equal(h.automations.size, 0)
    assert.deepEqual(h.interruptedSessions, [])
  })

  it("does not confirm a queued graceful pause while the native goal is still active", async () => {
    const m = await create()
    Object.assign(h.ctx.session, { command: () => Effect.void })
    await assert.rejects(h.callRpc("control", {
      missionID: m.id, expectedRevision: m.revision, action: "pause", graceful: true,
    }), { data: { code: "conflict" } })
    assert.equal(h.goals.get(m.sessionID!)?.status, "active")
    assert.deepEqual(await get(m.id), m)
  })

  it("escalates a graceful pause to an immediate interrupt of only the remaining work", async () => {
    const m = await create()
    for (const key of ["done", "pending"]) {
      h.sessions.set(`ses_${key}`, { id: `ses_${key}`, title: key, projectID: m.projectID, parentID: m.sessionID })
      await h.callTool("mission_task", { action: "create", key, status: "running", sessionID: `ses_${key}` }, m.sessionID!)
    }
    await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    await h.callTool("mission_report", final, "ses_done")
    assert.deepEqual(h.interruptedSessions, [])
    const paused = await get(m.id)
    const { mission } = await h.callRpc("control", { missionID: m.id, action: "pause", expectedRevision: paused.revision })
    assert.deepEqual(h.interruptedSessions.sort(), ["ses_pending", m.sessionID!].sort())
    assert.ok(mission.revision > paused.revision)
    assert.equal(mission.status, "paused")
    assert.equal(h.commands.filter(c => c.text === "pause").length, 1)
    await control(m.id, "pause")
    assert.equal(h.interruptedSessions.length, 2)
  })

  for (const action of ["pause", "stop", "resume", "start"]) {
    it(`keeps the ${action} receipt revision when goal.changed confirms the command`, async () => {
      const m = await create({ schedules, start: action !== "start" })
      if (action === "resume") await control(m.id, "pause")
      const { mission } = await control(m.id, action)
      const goal = h.goals.get(m.sessionID!)!
      await h.emitGoalChanged(m.sessionID!, goal)
      const current = await get(m.id)
      assert.equal(current.revision, mission.revision)
      assert.equal(current.goal?.status, goal?.status)
      assert.equal(current.goal?.goalID, goal?.id)
      assert.equal(current.goal?.armingAt, undefined)
      if (goal) {
        await h.emitGoalChanged(m.sessionID!, { ...goal, status: "complete" })
        assert.ok((await get(m.id)).revision > current.revision)
      }
    })
  }

  it("rejects task writes and reports re-entering the reserved tree during deletion", async () => {
    const m = await create()
    const { mission } = await h.callTool("mission_task", {
      action: "create", key: "worker", status: "running", sessionID: "ses_worker",
    }, m.sessionID!)
    const interrupt = h.ctx.session.interrupt
    const results: string[] = []
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) => interrupt(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.sessionID !== m.sessionID) return
        for (const write of [
          () => h.callTool("mission_task", { action: "create", key: "lost" }, m.sessionID!),
          () => h.callTool("mission_task", { action: "update", key: "worker", title: "Later" }, m.sessionID!),
          () => h.callTool("mission_task", { action: "interrupt", key: "worker" }, m.sessionID!),
          () => h.callTool("mission_report", final, "ses_worker"),
          () => storeFor(m).update(m.id, undefined, cur => ({ ...cur, notes: "Later" })),
        ]) results.push(await write().then(() => "accepted", () => "rejected"))
      }))),
    })
    await h.callRpc("delete", { missionID: m.id, expectedRevision: mission.revision, deleteSessions: false })
    assert.deepEqual(results, Array(5).fill("rejected"))
    assert.deepEqual(h.interruptedSessions, [m.sessionID])
    await assert.rejects(get(m.id), { data: { code: "not-found" } })
  })

  it("keeps a refused resume retryable instead of reporting a running Mission", async () => {
    const m = await create()
    await control(m.id, "pause")
    refuseGoal = true
    await assert.rejects(control(m.id, "resume"), /could not resume/)
    assert.equal(h.goals.get(m.sessionID!)?.status, "paused")
    assert.equal((await get(m.id)).status, "paused")
    refuseGoal = false
    await control(m.id, "resume")
    assert.equal(h.goals.get(m.sessionID!)?.status, "active")
  })

  it("does not launch a draft child during a parent pause/resume", async () => {
    const root = await create()
    const child = await create({ parentID: root.id, start: false })
    await control(root.id, "pause")
    await control(root.id, "resume")
    const current = await get(child.id)
    assert.deepEqual([current.status, current.runs.length, h.goals.has(child.sessionID!)], ["draft", 0, false])
  })

  it("resumes a still-running shell pass without waking a coordinator", async () => {
    const m = await create({ schedules: [{ ...schedules[0], kind: "shell", command: "synthetic" }] })
    let started!: () => void, finish!: () => void
    const running = new Promise<void>(resolve => { started = resolve })
    const wait = new Promise<void>(resolve => { finish = resolve })
    const runtime = new MissionRuntimeV3(h.ctx, storeFor(m), {
      runShell: async () => { started(); await wait; return { exitCode: 0, output: "Done" } },
    })
    const tick = runtime.handleScheduleTick(m.id, "daily")
    try {
      await running
      await control(m.id, "pause")
      await control(m.id, "resume")
      assert.equal((await get(m.id)).status, "running")
    } finally {
      finish()
      await tick
    }
    assert.equal((await get(m.id)).status, "idle")
    assert.equal(h.goals.has(m.sessionID!), false)
  })

  it("does not leave two live passes after starting a paused Mission", async () => {
    const m = await create()
    await control(m.id, "pause")
    await assert.rejects(control(m.id, "start"), /resume/)
    const current = await get(m.id)
    assert.equal(current.runs.filter(run => run.status === "running").length, 1)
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

  for (const mode of ["resume", "edit", "new date", "new rule"]) {
    it(`invariants: reactivates a recurrence alongside an unchanged expired one-shot (${mode})`, async () => {
      const once = { ...delayed, id: "once", trigger: { type: "at", at: new Date(now + 60_000).toISOString() } }
      const m = await create({ schedules: [...schedules, once] })
      await control(m.id, "pause")
      now += 120_000
      if (mode === "resume") await control(m.id, "resume")
      else {
        const proposal = mode === "new date" ? { ...once, trigger: { type: "at", at: new Date(now - 1).toISOString() } }
          : mode === "new rule" ? { ...once, id: "another" } : once
        const edit = h.callRpc("update", { missionID: m.id, scheduleEnabled: true, schedules: [...schedules, proposal] })
        if (mode !== "edit") {
          await assert.rejects(edit, /deadline has passed/)
          assert.equal((await get(m.id)).status, "paused")
          assert.equal(h.automations.size, 0)
          return
        }
        await edit
      }
      const saved = await get(m.id)
      assert.equal(saved.status, "idle")
      assert.equal(saved.schedules[1]?.automationID, undefined)
      const id = saved.schedules[0]!.automationID!
      assert.deepEqual([...h.automations.keys()], [id])
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID!, id)).outcome, "fired")
    })
  }

  it("does not rearm a one-time rule that expired while paused", async () => {
    const m = await create({ schedules: [{ ...schedules[0], trigger: { type: "at", at: new Date(now + 60_000).toISOString() } }] })
    assert.equal(h.automations.size, 1)
    await control(m.id, "pause")
    now += 60_000
    await control(m.id, "resume")
    assert.equal(h.automations.size, 0)
  })

  it("keeps a consumed relative one-shot spent when it is the only rule", async () => {
    const m = await create({ schedules: [{ ...schedules[0], trigger: { type: "at", at: "in 10 minutes" } }] })
    now += 600_000
    await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "daily" }, m.sessionID!)
    await h.callTool("mission_report", final, m.sessionID!)
    await control(m.id, "pause")
    await control(m.id, "resume")
    await new MissionRuntimeV3(h.ctx, storeFor(m)).reconcileStartup()
    assert.equal(h.automations.size, 0)
    assert.equal((await get(m.id)).runs.length, 1)
  })

  it("evaluates one-time expiration in the rule's time zone", async () => {
    now = Date.UTC(2026, 11, 24, 9)
    const trigger = { type: "at", at: "2026-12-24T09:30" }
    await create({ schedules: [
      { ...schedules[0], id: "east", name: "East", trigger: { ...trigger, tz: "Asia/Tokyo" } },
      { ...schedules[0], id: "west", name: "West", trigger: { ...trigger, tz: "America/New_York" } },
    ] })
    assert.deepEqual([...h.automations.values()].map(rule => rule.name), ["West"])
  })

  it("allows the native interrupt to await the coordinator's idle hook", async () => {
    const m = await create({ schedules, start: true })
    const interrupt = h.ctx.session.interrupt
    let returned = false
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) => interrupt(input).pipe(
        Effect.tap(() => h.idleHooks[0]!({ sessionID: input.sessionID, background: [] }).pipe(
          Effect.tap(() => Effect.sync(() => { returned = true })),
          Effect.timeoutOption(500),
        )),
      ),
    })
    await control(m.id, "pause")
    assert.ok(returned)
  })

  it("does not acknowledge an upward notification refused by the parent conversation", async () => {
    const parent = await create()
    const child = await create({ parentID: parent.id })
    refusePrompt = true
    const before = h.prompts.length
    const result = await h.callTool("mission_report", final, child.sessionID!)
    assert.equal(h.prompts.length, before)
    assert.equal((await get(child.id)).reports.at(-1)?.summary, final.summary)
    assert.equal(result.notifiedParent, false)
  })

  it("unblocks a dependent task even when the child sends no automatic message", async () => {
    const parent = await create()
    const child = await create({ parentID: parent.id, autoReport: false })
    const key = (await get(parent.id)).nodes[0]!.key
    await h.callTool("mission_task", { action: "create", key: "next", blockedBy: [key] }, parent.sessionID!)
    const before = h.prompts.length
    await h.callTool("mission_report", final, child.sessionID!)
    assert.equal(h.prompts.length, before)
    assert.deepEqual((await get(parent.id)).nodes.map(n => n.status), ["completed", "ready"])
  })

  it("reflects an undelivered child launch in its parent plan", async () => {
    const parent = await create()
    refusePrompt = refuseGoal = true
    const child = await create({ parentID: parent.id })
    assert.equal(child.status, "failed")
    assert.equal((await get(parent.id)).nodes[0]!.status, "failed")
  })

  for (const [scheduled, failures] of [[false, 1], [false, 2], [true, 2]] as const) {
    it(`settles an unarmed child when opening verification fails (${failures} scans, scheduled: ${scheduled})`, async () => {
      const parent = await create()
      const prompts = h.prompts.length
      const scan = h.ctx.storage.scan
      let remaining = 0
      Object.assign(h.ctx.storage, {
        scan: (...args: Parameters<typeof scan>) => remaining > 0
          ? Effect.sync(() => { remaining-- }).pipe(Effect.andThen(Effect.fail(new Error("offline"))))
          : scan(...args),
      })
      Object.assign(h.ctx.session, {
        command: () => Effect.sync(() => { remaining = failures }).pipe(Effect.andThen(Effect.fail(new Error("refused")))),
      })
      const child = await create({ parentID: parent.id, schedules: scheduled ? schedules : [] })
      if (scheduled) {
        const tick = await h.callTool("codenomad_mission_tick", { missionID: child.id, scheduleID: "daily" }, child.sessionID!)
        assert.equal(tick.outcome, "failed")
      }
      const doc = await get(child.id)
      const expected = failures === 1 ? "running" : "failed"
      assert.equal(h.prompts.length - prompts, failures === 1 ? 1 : 0)
      assert.equal(doc.status, scheduled ? "idle" : expected)
      assert.equal(doc.runs.at(-1)?.status, expected)
      assert.equal((await get(parent.id)).nodes[0]?.status, expected)
    })
  }

  it("keeps the parent's task tree current when editing its child's title and objective", async () => {
    const parent = await create()
    const child = await create({ parentID: parent.id })
    await h.callRpc("update", { missionID: child.id, title: "Edited", objective: "New objective" })
    const node = (await get(parent.id)).nodes[0]!
    assert.deepEqual([node.title, node.brief], ["Edited", "New objective"])
  })

  it("cannot mark a running child complete by reporting its link as a task", async () => {
    const parent = await create()
    const child = await create({ parentID: parent.id })
    const key = (await get(parent.id)).nodes[0]!.key
    await assert.rejects(h.callTool("mission_report", { ...final, taskKey: key }, parent.sessionID!), /not found/)
    assert.equal((await get(child.id)).status, "running")
    assert.equal((await get(parent.id)).nodes[0]!.status, "running")
  })

  it("does not turn a malformed task report into a Mission completion", async () => {
    const m = await create()
    await assert.rejects(h.callTool("mission_report", { ...final, taskKey: "" }, m.sessionID!), /not found/)
    assert.equal((await get(m.id)).status, "running")
  })

  it("records a cancelled worker's late result without waking the stopped coordinator", async () => {
    const m = await create()
    h.sessions.set("ses_worker", { id: "ses_worker", title: "Work", projectID: m.projectID, parentID: m.sessionID })
    await h.callTool("mission_task", {
      action: "create", key: "worker", status: "running", sessionID: "ses_worker",
    }, m.sessionID!)
    await control(m.id, "stop")
    const before = h.prompts.length
    await h.callTool("mission_report", final, "ses_worker")
    const current = await get(m.id)
    assert.equal(current.nodes[0]!.status, "cancelled")
    assert.equal(current.reports.at(-1)?.summary, final.summary)
    assert.equal(h.prompts.length, before, "a late task report woke the stopped coordinator")
  })

  for (const reporter of ["worker", "coordinator"]) for (const change of ["reused key", "reassigned worker", "transfer", "round trip"] as const) {
    it(`rejects an in-flight ${reporter} result after a ${change}`, async () => {
      const m = await create({ schedules, start: true })
      const task = { action: "create", key: "review", sessionID: "ses_worker", status: "running" }
      await h.callTool("mission_task", task, m.sessionID!)
      const transfer = change === "transfer" || change === "round trip"
      const other = transfer ? await create() : undefined
      if (transfer) await h.callTool("mission_report", final, task.sessionID)
      const store = storeFor(m)
      const runtime = new MissionRuntimeV3(h.ctx, store)
      const update = store.update.bind(store)
      // Another plugin instance changes the assignment after the worker's ownership check.
      store.update = async (...args) => {
        if (change === "reused key") {
          await h.callTool("mission_report", { ...final, taskKey: task.key }, m.sessionID!)
          await h.callTool("mission_report", final, m.sessionID!)
          await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "daily" }, m.sessionID!)
          await h.callTool("mission_task", task, m.sessionID!)
        } else if (other) {
          await h.callTool("mission_task", task, other.sessionID!)
          if (change === "round trip") {
            await h.callTool("mission_report", final, task.sessionID)
            await h.callTool("mission_task", { ...task, action: "update" }, m.sessionID!)
          }
        } else {
          await h.callTool("mission_task", { ...task, action: "update", sessionID: "ses_new" }, m.sessionID!)
        }
        return update(...args)
      }
      await assert.rejects(runtime.report({
        callerSessionID: reporter === "worker" ? task.sessionID : m.sessionID!,
        missionID: m.id, taskKey: task.key, outcome: "failed", summary: "Old result",
      }), /changed/)
      const current = await get(m.id)
      assert.equal(current.nodes[0]?.status, change === "transfer" ? "completed" : "running")
      assert.ok(!current.reports.some(r => r.summary === "Old result"))
    })
  }

  it("retains a successful task interruption across an unrelated notes edit", async () => {
    const m = await create()
    h.sessions.set("ses_worker", { id: "ses_worker", title: "Work", projectID: m.projectID })
    await h.callTool("mission_task", {
      action: "create", key: "worker", status: "running", sessionID: "ses_worker",
    }, m.sessionID!)
    const waiting = holdCall(h, "interrupt", id => id === "ses_worker")
    const stop = h.callTool("mission_task", { action: "interrupt", key: "worker" }, m.sessionID!)
    await waiting
    const edit = h.callRpc("update", { missionID: m.id, notes: "Keep me" })
    await Promise.all([stop, edit])
    assert.ok(h.interruptedSessions.includes("ses_worker"))
    const current = await get(m.id)
    assert.equal(current.notes, "Keep me")
    assert.equal(current.nodes[0]!.status, "cancelled")
  })

  it("does not cancel the replacement worker when an earlier interruption returns", async () => {
    const m = await create()
    h.sessions.set("ses_old", { id: "ses_old", title: "Work", projectID: m.projectID })
    const task = { key: "worker", status: "running" }
    await h.callTool("mission_task", { ...task, action: "create", sessionID: "ses_old" }, m.sessionID!)
    const waiting = holdCall(h, "interrupt", id => id === "ses_old")
    const stop = h.callTool("mission_task", { action: "interrupt", key: task.key }, m.sessionID!)
    await waiting
    await h.callTool("mission_task", { ...task, action: "update", sessionID: "ses_new" }, m.sessionID!)
    await assert.rejects(stop)
    const current = (await get(m.id)).nodes[0]!
    assert.deepEqual([current.sessionID, current.status], ["ses_new", "running"])
  })
})
