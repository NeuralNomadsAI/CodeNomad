import assert from "node:assert/strict"
import { it } from "node:test"
import { setTimeout as delay } from "node:timers/promises"
import { Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import { childInterrupts } from "./runtime-locks"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, suspendCalendar, tickArgs, waitUntil, type MockHarness } from "./test-harness"

const brief = { title: "Check", objective: "Verify" }
const wait = { outcome: "progress", summary: "Wait", waitForChildren: true }
const done = { outcome: "completed", summary: "Done" }

for (const fault of ["scan", "get"]) {
  it(`keeps a user interruption through a failed ${fault} before the last child reports`, async () => {
    let key = "", failed = false
    const failOnce = () => !!key && !failed && (failed = true)
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      failStorageScan: () => fault === "scan" && failOnce(),
      failStorageGet: id => fault === "get" && id === key && failOnce(),
    })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      const sid = root.sessionID
      assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, true)
      key = missionDocKey(projectTokenFor(root.projectID, root.projectCanonical), root.id)
      await h.emitUserInterrupt(sid)
      await waitUntil(() => failed && ![...childInterrupts].some(event => event.sessionID === sid))
      const result = await h.callTool("mission_report", done, child.sessionID)
      assert.equal(result.notifiedParent, false)
      assert.equal((h.storageData.get(key) as MissionDocV3).goal?.childWait?.interrupted, true)
      assert.equal(h.goals.get(sid)?.status, "paused")
      assert.equal(h.commands.some(c => c.text === "resume"), false)
    } finally { await h.dispose() }
  })
}

it("honours a user interruption queued by the final repair read", async () => {
  let target = "", reads = 0
  const h: MockHarness = await createMockPluginHarness({
    skipStartupReconcile: true,
    failGoalRead: id => id === target && reads === 4,
    beforeGoalRead: async id => { if (id === target && ++reads === 6) await h.emitUserInterrupt(id) },
  })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    await h.callTool("mission_report", wait, root.sessionID)
    const prompts = h.prompts.length
    const { command } = h.ctx.session
    Object.assign(h.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text === "resume"
        ? command(i).pipe(Effect.andThen(Effect.fail(new Error("synthetic refused")))) : command(i),
    })
    target = root.sessionID
    await h.callTool("mission_report", done, child.sessionID)
    const key = missionDocKey(projectTokenFor(root.projectID, root.projectCanonical), root.id)
    const receipt = () => (h.storageData.get(key) as MissionDocV3).goal?.childWait
    await waitUntil(() => reads >= 6 && (!receipt() || !!receipt()?.interrupted))
    assert.equal(h.prompts.length, prompts)
    assert.equal(receipt()?.interrupted, true)
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
  } finally { await h.dispose() }
})

function runtimeFor(h: MockHarness, root: { projectID: string; projectCanonical: string }) {
  const kv = h.ctx.storage
  const store = new MissionStoreV3({
    get: key => Effect.runPromise(kv.get(key)), set: (key, value) => Effect.runPromise(kv.set(key, value)),
    remove: key => Effect.runPromise(kv.remove(key)), scan: input => Effect.runPromise(kv.scan(input)),
  }, root.projectID, root.projectCanonical)
  return new MissionRuntimeV3(h.ctx, store)
}

for (const action of ["start", "one-shot"]) for (const fault of ["final goal", "profile"]) {
  it("keeps the same pass waiting after a transient " + fault + " read on child " + action, async () => {
    let target = "", reads = 0, profileReads = 0, now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => ++now,
      failGoalRead: id => id === target && ++reads === 2 && fault === "final goal",
      failSessionGet: id => id === target && reads > 0 && fault === "profile" && ++profileReads === 1 })
    try {
      const root = await h.callRpc("create", brief)
      const trigger = action === "start" ? { type: "every", every: "1 day" }
        : { type: "at", at: new Date(now + 60_000).toISOString() }
      const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false,
        ...(fault === "profile" ? { profiles: { coordinator: { agent: "build" } } } : {}),
        schedules: [{ id: "review", name: "Review", kind: "mission", enabled: true, trigger }] })
      target = child.sessionID
      let agentAtLaunch: string | undefined
      if (fault === "profile") {
        h.sessions.get(target)!.agent = "plan"
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => {
            if (i.sessionID === target) agentAtLaunch ??= h.sessions.get(target)?.agent
            return command(i)
          },
        })
      }
      now += 60_000
      const id = child.schedules[0].automationID
      if (action === "start") await h.callRpc("control", { missionID: child.id, action })
      else assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, id), target, id)).outcome, "fired")
      const goal = h.goals.get(target)
      const leaf = await h.callRpc("create", { ...brief, parentID: child.id })
      const report = await h.callTool("mission_report", wait, target)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: target, background: [] }))
      const read = async () => (await h.callRpc("document", { missionID: child.id })).mission
      const waiting = await read()
      const result = await h.callTool("mission_report", done, leaf.sessionID)
      const commands = h.commands.filter(c => c.sessionID === target)
      assert.deepEqual([report.waitingForChildren, waiting.runs[0].status, result.notifiedParent,
        commands.filter(c => c.text === "resume").length], [true, "running", true, 1])
      assert.equal(goal?.status, "active")
      if (fault === "profile") assert.equal(agentAtLaunch, "build")
      assert.equal(h.goals.get(target)?.id, goal?.id)
      assert.equal(h.goals.get(target)?.status, "active")
      assert.equal(commands.length, 3)
      assert.equal(h.prompts.filter(p => p.sessionID === target).length, 1)
      assert.deepEqual((await read()).runs, waiting.runs)
    } finally { await h.dispose() }
  })
}

for (const fault of ["persistent", "replacement"]) {
  it("keeps the final child launch guard after a profile read failure: " + fault, async () => {
    let target = "", checking = false, reads = 0
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => { if (id === target) checking = true },
      failSessionGet: id => {
        if (id !== target || !checking) return false
        if (++reads === 1) return true
        if (fault === "persistent") return reads === 2
        if (reads === 2) h.goals.set(id, {
          id: "other", objective: "Independent", status: "paused", reason: "Paused by the user",
          boot: "boot_1", updatedAt: 1760000001000, rounds: 0, maxRounds: 20,
        })
        return false
      } })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false,
        profiles: { coordinator: { agent: "build" } } })
      target = child.sessionID
      await h.callRpc("control", { missionID: child.id, action: "start" })
      assert.equal(h.commands.filter(c => c.sessionID === target).length, 0)
      assert.equal(h.goals.get(target)?.id, fault === "replacement" ? "other" : undefined)
    } finally { await h.dispose() }
  })
}

for (const fault of ["persistent", "replacement", "suspension"]) {
  it("withholds the child launch when final goal verification cannot recover: " + fault, async () => {
    let target = "", reads = 0, rootID = ""
    const schedules = [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }]
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: id => id === target && (reads === 2 || (fault === "persistent" && reads > 2)),
      beforeGoalRead: async id => {
        if (id !== target || ++reads !== 3) return
        if (fault === "replacement") h.goals.set(id, {
          id: "other", objective: "Independent", status: "paused", reason: "Paused by the user",
          boot: "boot_1", updatedAt: 1760000001000, rounds: 0, maxRounds: 20,
        })
        if (fault === "suspension") {
          await suspendCalendar(h, rootID)
        }
      } })
    try {
      rootID = (await h.callRpc("create", { ...brief, schedules })).id
      const child = await h.callRpc("create", { ...brief, parentID: rootID, start: false })
      target = child.sessionID
      await h.callRpc("control", { missionID: child.id, action: "start" })
      assert.equal(h.commands.filter(c => c.sessionID === target).length, 0)
      assert.equal(h.goals.get(target)?.id, fault === "replacement" ? "other" : undefined)
      if (fault === "suspension") {
        assert.equal((await h.callRpc("document", { missionID: rootID })).mission.status, "paused")
        assert.equal(h.prompts.filter(p => p.sessionID === target).length, 0)
      } else assert.equal(reads, 3)
    } finally { await h.dispose() }
  })
}

for (const action of ["create", "start", "replacement", "repeated moves"]) {
  it(`revalidates the child launch after a draft ancestor moves during the last goal read (${action})`, async () => {
    let reads = 0, moving = false, rootID = "", branchID = ""
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async sid => {
        if (!moving || ++reads < 2) return
        if (reads === 2 || (action === "repeated moves" && reads <= 5)) {
          await h.callRpc("update", { missionID: branchID, parentID: reads % 2 ? null : rootID })
        }
        if (reads === 3 && action === "replacement") h.goals.set(sid, {
          id: "replacement", objective: "Independent", status: "paused", reason: "Paused by the user",
          boot: "boot_1", updatedAt: 1760000001000, rounds: 0, maxRounds: 20,
        })
      } })
    try {
      rootID = (await h.callRpc("create", brief)).id
      branchID = (await h.callRpc("create", { ...brief, start: false })).id
      const draft = action === "start" && await h.callRpc("create", { ...brief, start: false, parentID: branchID })
      moving = true
      const child = draft ? (await h.callRpc("control", { missionID: draft.id, action: "start" })).mission
        : await h.callRpc("create", { ...brief, parentID: branchID })
      moving = false
      const sid = child.sessionID
      const commands = h.commands.filter(c => c.sessionID === sid)
      assert.equal(h.prompts.filter(p => p.sessionID === sid).length, 1)
      if (action === "replacement" || action === "repeated moves") {
        assert.equal(reads, 3)
        assert.equal(commands.length, 0)
        assert.equal(h.goals.get(sid)?.id, action === "replacement" ? "replacement" : undefined)
        return
      }
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.equal(commands.length, 1)
      assert.equal((await h.callRpc("document", { missionID: child.id })).mission.rootID, rootID)
      await h.callRpc("create", { ...brief, parentID: child.id })
      assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, true)
    } finally { await h.dispose() }
  })
}

for (const change of ["move", "new pause"]) {
  it(`rechecks an invalidated restart event against the exact pause (${change})`, async () => {
    let target = "", move!: () => Promise<void>, moved = false
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => { if (id === target && !moved) { moved = true; await move() } } })
    try {
      const root = await h.callRpc("create", brief)
      const branch = await h.callRpc("create", { ...brief, start: false })
      const child = await h.callRpc("create", { ...brief, parentID: branch.id })
      target = child.sessionID
      const active = h.goals.get(target)!
      const restart = { ...active, status: "paused" as const, updatedAt: active.updatedAt + 1, reason: MISSION_GOAL_RESTART_REASON }
      move = async () => {
        await h.callRpc("update", { missionID: branch.id, parentID: root.id })
        if (change === "new pause") h.goals.set(target, { ...restart, updatedAt: restart.updatedAt + 1, reason: "Paused by the user" })
      }
      await h.emitGoalChanged(target, restart)
      assert.ok(moved)
      if (change === "move") await waitUntil(() => h.goals.get(target)?.status === "active", 850)
      else await delay(550)
      assert.equal(h.commands.filter(c => c.text === "resume").length, change === "move" ? 1 : 0)
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.deepEqual(mission.runs, child.runs)
      assert.equal(mission.goal.restartResumes, change === "move" ? 1 : 0)
    } finally { await h.dispose() }
  })
}

for (const fault of [1, 2, "persistent"] as const) {
  it(`uses the startup retry budget when child goal verification fails (${fault})`, async () => {
    let target = "", reads = 0
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: id => id === target && (++reads === fault || (fault === "persistent" && reads % 2 === 0)) })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      target = child.sessionID
      h.goals.set(target, null)
      const commands = h.commands.length
      const runtime = runtimeFor(h, root)
      const resumed = await runtime.reconcileStartup({ missionIDs: [child.id], retryDelayMs: 0 })
      assert.equal(resumed, fault === "persistent" ? 0 : 1)
      assert.equal(h.commands.length - commands, resumed)
      assert.equal(h.goals.get(target)?.status, resumed ? "active" : undefined)
      if (!resumed) assert.equal(reads, 6)
    } finally { await h.dispose() }
  })
}

for (const fault of ["readback", "delivery", "interrupt"]) {
  it(`checks the old queue on calendar release after ${fault}`, async () => {
    let target = "", reads = 0, missing = false, checks = 0
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: id => {
        if (id !== target || !missing) return false
        missing = false
        return true
      },
      beforeGoalRead: async id => {
        if (id !== target || ++reads !== 3 || fault !== "interrupt") return
        await h.emitUserInterrupt(id)
        await waitUntil(() => [...childInterrupts].some(e => e.sessionID === id))
      } })
    try {
      const rule = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }
      const root = await h.callRpc("create", { ...brief, schedules: [rule] })
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      const leaf = await h.callRpc("create", { ...brief, parentID: child.id })
      const sid = child.sessionID
      await h.callTool("mission_report", wait, sid)
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, { command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i) })
      await h.callTool("mission_report", done, leaf.sessionID)
      await suspendCalendar(h, root.id)
      const runtime = runtimeFor(h, root)
      const key = missionDocKey(runtime.store.projectToken, child.id)
      const saved = (await h.callRpc("document", { missionID: child.id })).mission
      saved.goal.childWait.queuedIn = "previous-daemon"
      h.storageData.set(key, saved)
      const interrupt = fault === "interrupt"
      if (interrupt) h.goals.set(sid, { ...h.goals.get(sid)!, reason: MISSION_GOAL_RESTART_REASON,
        updatedAt: saved.goal.dispatchedAt + 1 })
      assert.equal(await runtime.reconcileStartup({ missionIDs: [child.id], retryDelayMs: 0 }), 0)
      const prompts = h.prompts.length
      target = sid
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => interrupt || i.text !== "resume" ? command(i)
          : command(i).pipe(Effect.tap(() => Effect.sync(() => { missing = fault === "readback" })),
            Effect.andThen(Effect.fail(new Error("lost")))),
        context: () => Effect.sync(() => { missing = ++checks === 1 && fault === "delivery"; return [] }),
      })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      if (interrupt) {
        await waitUntil(() => reads >= 3)
        await delay(50)
      } else await waitUntil(() => h.prompts.length > prompts, 950)
      const current = await runtime.store.get(child.id)
      assert.equal(h.commands.filter(c => c.text === "resume").length, interrupt ? 0 : 1)
      assert.equal(h.prompts.length - prompts, interrupt ? 0 : 1)
      assert.equal(h.goals.get(sid)?.status, interrupt ? "paused" : "active")
      assert.equal(current?.goal?.childWait?.interrupted, interrupt ? true : undefined)
      if (!interrupt) assert.equal(current?.goal?.childWait, undefined)
      assert.deepEqual(current?.runs, child.runs)
    } finally { await h.dispose() }
  })
}

for (const transient of [false, true]) for (const failed of [false, true]) {
  it(`rechecks a wake invalidated by the first attachment of an ancestor (transient: ${transient}, failed: ${failed})`, async () => {
    let target = "", reads = 0, attach!: () => Promise<unknown>
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      failGoalRead: id => transient && id === target && reads === 1,
      beforeGoalRead: async id => { if (id === target && ++reads === (transient ? 4 : 3)) await attach() },
    })
    try {
      const root = await h.callRpc("create", brief)
      const branch = await h.callRpc("create", { ...brief, start: false })
      const child = await h.callRpc("create", { ...brief, parentID: branch.id })
      const leaf = await h.callRpc("create", { ...brief, parentID: child.id })
      await h.callTool("mission_report", wait, child.sessionID)
      const move = () => h.callRpc("update", { missionID: branch.id, parentID: root.id })
      attach = async () => {
        if (!failed) return move()
        const { set } = h.ctx.storage
        Object.assign(h.ctx.storage, {
          set: (...args: Parameters<typeof set>) => args[0].endsWith(`/${branch.id}`)
            ? Effect.fail(new Error("move refused")) : set(...args),
        })
        try { await assert.rejects(move(), /move refused/) }
        finally { Object.assign(h.ctx.storage, { set }) }
      }
      target = child.sessionID
      await h.callRpc("delete", { missionID: leaf.id, deleteSessions: false })
      await waitUntil(() => h.goals.get(target)?.status === "active", 900)
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.rootID, failed ? branch.id : root.id)
      assert.equal(mission.goal.childWait, undefined)
      assert.deepEqual(mission.runs, child.runs)
      assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    } finally { await h.dispose() }
  })
}

it("repairs a refused wake after a verified one-shot encounters a transient context failure", async () => {
  let t = 1760000000000, checks = 0
  const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => ++t })
  try {
    const rule = { id: "once", name: "Once", kind: "mission", enabled: true, trigger: { type: "at", at: "in 1 minute" } }
    const parent = await h.callRpc("create", { ...brief, start: true, schedules: [rule] })
    const child = await h.callRpc("create", { ...brief, parentID: parent.id })
    await h.callTool("mission_report", wait, parent.sessionID)
    const { command } = h.ctx.session
    const prompts = h.prompts.length
    Object.assign(h.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text === "resume"
        ? command(i).pipe(Effect.andThen(Effect.fail(new Error("lost")))) : command(i),
      context: () => ++checks <= 4 ? Effect.fail(new Error("offline")) : Effect.succeed([]),
    })
    await h.callTool("mission_report", done, child.sessionID)
    await waitUntil(() => checks === 3)
    await delay(250)
    assert.equal(checks, 3)
    const id = parent.schedules[0].automationID
    t += 90000
    const tick = await h.callTool("codenomad_mission_tick", tickArgs(h, id), parent.sessionID, id)
    assert.equal(tick.reason, "already-running")
    await waitUntil(() => h.prompts.length > prompts, 850)
    const { mission } = await h.callRpc("document", { missionID: parent.id })
    assert.equal(mission.goal.childWait, undefined)
    assert.deepEqual(mission.runs, parent.runs)
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    assert.equal(h.prompts.length - prompts, 1)
  } finally { await h.dispose() }
})

for (const [failures, refused] of [[1, false], [2, false], [2, true]] as const) {
  it(`settles Start after ${failures} failed ancestor reads (opening refused: ${refused})`, async () => {
    let target = "", parentID = "", verifying = false, missed = 0
    const h: MockHarness = await createMockPluginHarness({
      skipStartupReconcile: true,
      beforeGoalRead: async id => { if (id === target) verifying = true },
      failStorageGet: key => verifying && key.endsWith(`/${parentID}`) && ++missed <= failures,
      failPrompt: () => verifying && refused,
    })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false })
      parentID = root.id
      target = child.sessionID
      await h.callRpc("control", { missionID: child.id, action: "start" })
      const current = (await h.callRpc("document", { missionID: child.id })).mission
      const parent = (await h.callRpc("document", { missionID: root.id })).mission
      const status = refused ? "failed" : "running"
      assert.deepEqual([current.status, current.runs.at(-1).status, parent.nodes[0].status], [status, status, status])
      assert.equal(h.commands.filter(c => c.sessionID === target).length, failures === 1 ? 1 : 0)
      assert.equal(h.prompts.filter(p => p.sessionID === target).length, refused ? 0 : 1)
    } finally { await h.dispose() }
  })
}

for (const change of ["replacement", "later pause", "limit", "repair"]) {
  it(`discards a stale native sample during ancestor verification (${change})`, async () => {
    let target = "", reads = 0, changed = false
    const repair = change === "repair"
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: id => id === target && ++reads === 1 })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      const leaf = await h.callRpc("create", { ...brief, parentID: child.id })
      await h.callTool("mission_report", wait, child.sessionID)
      const prompts = h.prompts.length
      const { get } = h.ctx.storage
      const { command } = h.ctx.session
      target = child.sessionID
      if (repair) Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text === "resume"
          ? command(i).pipe(Effect.andThen(Effect.fail(new Error("lost")))) : command(i),
      })
      Object.assign(h.ctx.storage, {
        get: (key: string) => get(key).pipe(Effect.tap(() => Effect.sync(() => {
          if (changed || !key.endsWith(`/${root.id}`) || reads < 2) return
          const live = h.goals.get(target)!
          if (repair && live.status !== "active") return
          changed = true
          const update = change === "limit" ? { rounds: live.maxRounds }
            : change === "later pause" ? { updatedAt: live.updatedAt + 1 } : { id: "replacement" as typeof live.id }
          h.goals.set(target, { ...live, ...update, status: "paused" })
        }))),
      })
      await h.callTool("mission_report", done, leaf.sessionID)
      await waitUntil(() => changed, 900)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: target, background: [] }))
      assert.equal(h.commands.filter(c => c.text === "resume").length, repair ? 1 : 0)
      assert.equal(h.prompts.length, prompts)
      assert.equal(h.goals.get(target)?.status, "paused")
    } finally { await h.dispose() }
  })
}

for (const persistent of [false, true]) {
  it(`bounds retries of the first wake read on a verified one-shot (persistent: ${persistent})`, async () => {
    let t = 1760000000000, target = "", reads = 0, offline = true
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => ++t,
      failGoalRead: id => id === target && (++reads === 2 || offline || (persistent && reads > 2)) })
    try {
      const rule = { id: "once", name: "Once", kind: "mission", enabled: true, trigger: { type: "at", at: "in 1 minute" } }
      const parent = await h.callRpc("create", { ...brief, start: true, schedules: [rule] })
      const child = await h.callRpc("create", { ...brief, parentID: parent.id })
      await h.callTool("mission_report", wait, parent.sessionID)
      target = parent.sessionID
      await h.callTool("mission_report", done, child.sessionID)
      await waitUntil(() => reads === 3)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: target, background: [] }))
      const id = parent.schedules[0].automationID
      t += 90000
      offline = false
      reads = 0
      const tick = await h.callTool("codenomad_mission_tick", tickArgs(h, id), target, id)
      assert.equal(tick.reason, "already-running")
      if (persistent) {
        await waitUntil(() => reads >= 4)
        await delay(300)
        assert.equal(reads, 4)
      } else await waitUntil(() => h.goals.get(target)?.status === "active", 900)
      const { mission } = await h.callRpc("document", { missionID: parent.id })
      assert.equal(!!mission.goal.childWait, persistent)
      assert.deepEqual(mission.runs, parent.runs)
      assert.equal(h.commands.filter(c => c.text === "resume").length, persistent ? 0 : 1)
    } finally { await h.dispose() }
  })
}
