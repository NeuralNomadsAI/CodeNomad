import assert from "node:assert/strict"
import { afterEach, beforeEach, describe, it } from "node:test"
import { DateTime, Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { missionDocKey, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, tickArgs, waitUntil, type MockHarness } from "./test-harness"
import {
  brief, createLifecycleHarness, delayed, failHarnessWrite, final, holdCall,
  restartHarness, schedules, storeForHarness,
} from "./test-runtime-lifecycle"

describe("Mission lifecycle consistency", () => {
  let h: MockHarness
  let refusePrompt: boolean, refuseGoal: boolean
  let now: number
  beforeEach(async () => {
    refusePrompt = refuseGoal = false
    now = 1_760_000_000_000
    h = await createLifecycleHarness(() => ++now, () => refusePrompt, () => refuseGoal)
  })
  afterEach(async () => { await h.dispose() })

  const create = (fields: Record<string, unknown> = {}): Promise<MissionDocV3> => h.callRpc("create", { ...brief, ...fields })
  const get = async (missionID: string): Promise<MissionDocV3> => (await h.callRpc("get", { missionID })).mission
  const control = (missionID: string, action: string) => h.callRpc("control", { missionID, action })
  const storeFor = (m: MissionDocV3) => storeForHarness(h, m)
  const restart = (m: MissionDocV3) => restartHarness(h, m, () => now)
  const failWrite = (index: number, committed = false, target?: MissionDocV3) => failHarnessWrite(h, index, committed, target)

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
