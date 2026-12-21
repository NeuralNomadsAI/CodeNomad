import assert from "node:assert/strict"
import { afterEach, beforeEach, describe, it } from "node:test"
import { Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { MISSION_MAX_NODES, missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, tickArgs, waitUntil, type MockHarness } from "./test-harness"
import {
  brief, createLifecycleHarness, delayed, failHarnessWrite, final, holdCall,
  restartHarness, schedules, storeForHarness,
} from "./test-runtime-lifecycle"

describe("Mission lifecycle consistency", () => {
  let h: MockHarness
  let refuseGoal: boolean
  let now: number
  beforeEach(async () => {
    refuseGoal = false
    now = 1_760_000_000_000
    h = await createLifecycleHarness(() => ++now, () => false, () => refuseGoal)
  })
  afterEach(async () => { await h.dispose() })

  const create = (fields: Record<string, unknown> = {}): Promise<MissionDocV3> => h.callRpc("create", { ...brief, ...fields })
  const get = async (missionID: string): Promise<MissionDocV3> => (await h.callRpc("get", { missionID })).mission
  const control = (missionID: string, action: string) => h.callRpc("control", { missionID, action })
  const storeFor = (m: MissionDocV3) => storeForHarness(h, m)
  const restart = (m: MissionDocV3) => restartHarness(h, m, () => now)
  const failWrite = (index: number, committed = false, target?: MissionDocV3) => failHarnessWrite(h, index, committed, target)

  for (const autonomous of [true, false]) for (const failures of [1, 2]) {
    it(`admission: bounds idle owner reads without replaying settlement (autonomous: ${autonomous}, failures: ${failures})`, async () => {
      await h.dispose()
      let armed = false, scans = 0, writes = 0
      h = await createMockPluginHarness({ autonomous, skipStartupReconcile: true,
        failStorageScan: () => armed && ++scans <= failures,
        failStorageSet: key => { if (armed && !key.endsWith("/_epoch")) writes++; return false } })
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
})
