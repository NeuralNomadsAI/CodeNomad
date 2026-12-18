import assert from "node:assert/strict"
import { afterEach, beforeEach, describe, it } from "node:test"
import { DateTime, Effect, Schema } from "effect"
import { CODENOMAD_MISSIONS_V3_RPC } from "./rpc"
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
})
