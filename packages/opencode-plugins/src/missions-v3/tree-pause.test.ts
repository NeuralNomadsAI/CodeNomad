import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect, Schema } from "effect"
import { CODENOMAD_MISSIONS_V3_RPC } from "./rpc"
import type { MissionDocV3 } from "./schema"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const brief = { title: "Review", objective: "Verify" }
const conflict = { data: { code: "conflict" } }

for (const action of ["pause", "stop"]) {
  it(`rejects a child whose session creation spans ${action} and releases only its new session`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    let entered!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { entered = resolve })
    const hold = new Promise<void>(resolve => { release = resolve })
    try {
      const parent = await h.callRpc("create", brief)
      const create = h.ctx.session.create
      Object.assign(h.ctx.session, {
        create: (input: Parameters<typeof create>[0]) => Effect.promise(() => { entered(); return hold }).pipe(Effect.andThen(create(input))),
      })
      const flight = h.callTool("mission_manage", { ...brief, action: "create" }, parent.sessionID)
      await started
      const { mission } = await h.callRpc("control", { missionID: parent.id, action, graceful: true })
      const commands = h.commands.length, prompts = h.prompts.length
      release()
      await assert.rejects(flight, /paused|stopped/)
      assert.deepEqual((await h.callRpc("get", { missionID: parent.id })).tree, [mission])
      assert.deepEqual([...h.sessions.keys()], [parent.sessionID])
      assert.deepEqual([h.commands.length, h.prompts.length], [commands, prompts])
      const independent = await h.callTool("mission_manage", { ...brief, action: "create", parentID: null }, parent.sessionID)
      assert.equal(independent.status, "running")
    } finally { release(); await h.dispose() }
  })

  it(`checks ancestors on admission after ${action}, including through a draft`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent = await h.callRpc("create", brief)
      const draft = await h.callRpc("create", { ...brief, parentID: parent.id, start: false })
      await h.callRpc("control", { missionID: parent.id, action })
      const commands = h.commands.length, prompts = h.prompts.length
      const start = () => h.callRpc("control", { missionID: draft.id, action: "start" })
      await assert.rejects(start(), conflict)
      await assert.rejects(h.callRpc("create", { ...brief, parentID: draft.id }), conflict)
      await assert.rejects(h.callRpc("create", { ...brief, parentID: parent.id, schedules: [{
        id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" },
      }] }), conflict)
      assert.deepEqual([h.commands.length, h.prompts.length, h.automations.size], [commands, prompts, 0])
      await h.callRpc("control", { missionID: parent.id, action: action === "pause" ? "resume" : "start" })
      assert.equal((await start()).mission.status, "running")
    } finally { await h.dispose() }
  })
}

it("resumes independent branches past a stopped subtree while refusing a direct descendant resume", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const control = (missionID: string, action: string) => h.callRpc("control", { missionID, action, graceful: true })
    const root = await h.callRpc("create", brief)
    const stopped = await h.callRpc("create", { ...brief, parentID: root.id })
    await control(stopped.id, "stop")
    const nested = await h.callRpc("create", brief)
    await control(nested.id, "pause")
    await h.callRpc("update", { missionID: nested.id, parentID: stopped.id })
    const branch = await h.callRpc("create", { ...brief, parentID: root.id })
    const leaf = await h.callRpc("create", { ...brief, parentID: branch.id })
    await control(root.id, "pause")
    await control(root.id, "resume")
    await assert.rejects(control(nested.id, "resume"), conflict)
    const states = await Promise.all([root, stopped, nested, branch, leaf].map(async m =>
      (await h.callRpc("document", { missionID: m.id })).mission.status))
    assert.deepEqual(states, ["running", "stopped", "paused", "running", "running"])
    assert.equal(h.goals.get(nested.sessionID)?.status, "paused")
    assert.equal(h.goals.get(leaf.sessionID)?.status, "active")
  } finally { await h.dispose() }
})

for (const fault of ["goal", "profile", "persistent goal", "persistent profile", "replacement", "new pause"]) {
  it(`rechecks a child's exact pause before resuming the branch once (${fault})`, async () => {
    let target = "", reads = 0, profiles = 0
    const profile = fault.endsWith("profile")
    const h: MockHarness = await createMockPluginHarness({
      skipStartupReconcile: true,
      failSessionGet: id => id === target && profile && (++profiles === 1 || fault === "persistent profile"),
      failGoalRead: id => id === target && !profile && (reads === 2 || (reads > 2 && fault === "persistent goal")),
      beforeGoalRead: async id => {
        if (id !== target || ++reads !== 3 || (fault !== "replacement" && fault !== "new pause")) return
        const paused = h.goals.get(id)!
        h.goals.set(id, fault === "replacement" ? { ...paused, id: "other" } : { ...paused, updatedAt: paused.updatedAt + 1 })
      },
    })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id, profiles: { coordinator: { agent: "build" } } })
      const sibling = await h.callRpc("create", { ...brief, parentID: root.id })
      const branch = [root, child, sibling]
      const original = branch.map(m => h.goals.get(m.sessionID)!.id)
      await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
      target = child.sessionID
      if (profile) h.sessions.get(target)!.agent = "plan"
      const before = h.commands.length
      const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
      const success = fault === "profile" || fault === "goal"
      if (success) await resume()
      else await assert.rejects(resume(), conflict)
      const docs = await Promise.all(branch.map(async m => (await h.callRpc("document", { missionID: m.id })).mission))
      assert.deepEqual(docs.map(m => m.runs), branch.map(m => m.runs))
      if (success) {
        assert.deepEqual(docs.map(m => m.status), ["running", "running", "running"])
        assert.deepEqual(branch.map(m => h.goals.get(m.sessionID)?.id), original)
        assert.ok(branch.every(m => h.goals.get(m.sessionID)?.status === "active"))
        assert.equal(h.sessions.get(target)?.agent, "build")
        await resume()
        assert.deepEqual(h.commands.slice(before).map(c => [c.sessionID, c.text]).sort(),
          branch.map(m => [m.sessionID, "resume"]).sort())
      } else {
        assert.equal(docs[1].status, "paused")
        assert.equal(h.goals.get(target)?.status, "paused")
        assert.equal(h.goals.get(target)?.id, fault === "replacement" ? "other" : original[1])
        assert.equal(h.commands.slice(before).some(c => c.sessionID === target), false)
      }
      assert.equal(profile ? profiles : reads, profile ? 2 : success ? 4 : 3)
    } finally { await h.dispose() }
  })
}

it("resumes a paused child only after its parent can run", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const parent = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: parent.id })
    await h.callRpc("control", { missionID: parent.id, action: "pause" })
    await assert.rejects(h.callRpc("control", { missionID: child.id, action: "resume" }), conflict)
    assert.equal(h.goals.get(child.sessionID)?.status, "paused")
    await h.callRpc("control", { missionID: parent.id, action: "resume" })
    assert.equal(h.goals.get(child.sessionID)?.status, "active")
  } finally { await h.dispose() }
})

for (const action of ["pause", "stop"]) {
  it(`protects a resuming descendant from a draft move under a root after ${action}`, async () => {
    let target = "", move: () => Promise<unknown>, moved: boolean | undefined
    const h = await createMockPluginHarness({ skipStartupReconcile: true, beforeGoalRead: async sid => {
      if (sid !== target) return
      target = ""
      moved = await move().then(() => true, error => { assert.equal(error.data.code, "conflict"); return false })
    } })
    try {
      const root = await h.callRpc("create", brief)
      await h.callRpc("control", { missionID: root.id, action })
      const draft = await h.callRpc("create", { ...brief, start: false })
      const child = await h.callRpc("create", { ...brief, parentID: draft.id })
      const pause = () => h.callRpc("control", { missionID: child.id, action: "pause", graceful: true })
      await pause()
      move = () => h.callRpc("update", { missionID: draft.id, parentID: root.id })
      target = child.sessionID
      const resumed = await h.callRpc("control", { missionID: child.id, action: "resume" }).then(() => true, () => false)
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.deepEqual({ moved, resumed, status: mission.status, goal: h.goals.get(child.sessionID)?.status },
        { moved: false, resumed: true, status: "running", goal: "active" })
      assert.equal(mission.rootID, draft.id)
      await pause()
      await move()
      assert.equal((await h.callRpc("document", { missionID: child.id })).mission.rootID, root.id)
    } finally { await h.dispose() }
  })
}

it("keeps a draft link editable but refuses to move running work under a paused parent", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    await h.callRpc("control", { missionID: root.id, action: "pause" })
    const draft = await h.callRpc("create", { ...brief, start: false, parentID: root.id })
    await h.callRpc("update", { missionID: draft.id, parentID: null })
    const child = await h.callRpc("create", { ...brief, parentID: draft.id })
    const attach = () => h.callRpc("update", { missionID: draft.id, parentID: root.id })
    await assert.rejects(attach(), conflict)
    assert.equal((await h.callRpc("document", { missionID: child.id })).mission.rootID, draft.id)
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    await attach()
    assert.equal((await h.callRpc("document", { missionID: child.id })).mission.rootID, root.id)
  } finally { await h.dispose() }
})

it("keeps graceful pause in the encoded get response after a worker reports", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", brief)
    for (const key of ["done", "pending"]) {
      h.sessions.set(`ses_${key}`, { id: `ses_${key}`, title: key, projectID: m.projectID, parentID: m.sessionID })
      await h.callTool("mission_task", { action: "create", key, status: "running", sessionID: `ses_${key}` }, m.sessionID)
    }
    const { mission: paused } = await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, "ses_done")
    const get = async () => Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.get.output)(
      await h.callRpc("get", { missionID: m.id }),
    )
    const { mission, tree } = await get()
    assert.ok(mission.revision > paused.revision)
    assert.deepEqual(mission.nodes.map(n => n.status), ["completed", "running"])
    assert.deepEqual([mission.gracefulPause, tree[0]?.gracefulPause], [true, true])
    await h.callRpc("control", { missionID: m.id, action: "pause", expectedRevision: mission.revision })
    assert.equal((await get()).mission.gracefulPause, undefined)
  } finally { await h.dispose() }
})

for (const refused of ["worker", "both", "coordinator"]) {
  it(`keeps the same conditional interrupt retryable after refusal by ${refused}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", brief)
      const worker = "ses_worker"
      h.sessions.set(worker, { id: worker, title: "Work", projectID: m.projectID, parentID: m.sessionID })
      const { mission } = await h.callTool("mission_task", {
        action: "create", key: "work", sessionID: worker, status: "running",
      }, m.sessionID)
      const { mission: paused } = await h.callRpc("control", {
        missionID: m.id, action: "pause", graceful: true, expectedRevision: mission.revision,
      })
      const interrupt = h.ctx.session.interrupt
      const attempts: string[] = []
      const denied = refused === "both" ? [worker, m.sessionID] : [refused === "worker" ? worker : m.sessionID]
      Object.assign(h.ctx.session, {
        interrupt: (input: Parameters<typeof interrupt>[0]) => {
          attempts.push(input.sessionID)
          return denied.includes(input.sessionID) ? Effect.fail(new Error("interrupt refused")) : interrupt(input)
        },
      })
      const retry = () => h.callRpc("control", { missionID: m.id, action: "pause", expectedRevision: paused.revision })
      await assert.rejects(retry(), conflict)
      assert.deepEqual(new Set(attempts), new Set([worker, m.sessionID]))
      assert.deepEqual((await h.callRpc("get", { missionID: m.id })).mission, paused)
      Object.assign(h.ctx.session, { interrupt })
      const { mission: confirmed } = await retry()
      assert.ok(confirmed.revision > paused.revision)
      assert.equal(confirmed.gracefulPause, undefined)
      assert.deepEqual(new Set(h.interruptedSessions), new Set([worker, m.sessionID]))
    } finally { await h.dispose() }
  })
}

it("requires a confirmed idle session when the interrupt returns a negative result", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", brief)
    const { mission } = await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    const session = h.sessions.get(m.sessionID)!
    session.time = { busy: DateTime.makeUnsafe(100) }
    Object.assign(h.ctx.session, { interrupt: () => Effect.succeed({ interrupted: false }) })
    const pause = () => h.callRpc("control", { missionID: m.id, action: "pause", expectedRevision: mission.revision })
    await assert.rejects(pause(), conflict)
    session.time.idle = DateTime.makeUnsafe(200)
    assert.ok((await pause()).mission.revision > mission.revision)
  } finally { await h.dispose() }
})

it("keeps a shell result arriving during an interrupt without blocking the idle hook", async () => {
  let start!: () => void, finish!: () => void
  const started = new Promise<void>(resolve => { start = resolve })
  const done = new Promise<void>(resolve => { finish = resolve })
  const h = await createMockPluginHarness({
    skipStartupReconcile: true, runShell: async () => { start(); await done; return { exitCode: 0, output: "Done" } },
  })
  try {
    const m = await h.callRpc("create", { ...brief, schedules: [{
      id: "daily", name: "Daily", kind: "shell", command: "synthetic", enabled: true, trigger: { type: "every", every: "1 day" },
    }] })
    const tick = h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "daily" }, m.sessionID)
    await started
    const interrupt = h.ctx.session.interrupt
    let returned = false
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) => interrupt(input).pipe(
        Effect.tap(() => Effect.promise(() => new Promise<void>(resolve => { finish(); setImmediate(resolve) }))),
        Effect.tap(() => h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }).pipe(
          Effect.tap(() => Effect.sync(() => { returned = true })), Effect.timeoutOption(500),
        )),
      ),
    })
    await h.callRpc("control", { missionID: m.id, action: "pause" })
    await tick
    const { mission } = await h.callRpc("get", { missionID: m.id })
    assert.equal(returned, true)
    assert.equal(mission.status, "paused")
    assert.equal(mission.runs.at(-1)?.summary, "Done")
  } finally { finish(); await h.dispose() }
})

it("keeps a late worker report without waking the coordinator or admitting a concurrent resume", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", brief)
    h.sessions.set("ses_worker", { id: "ses_worker", title: "Work", projectID: m.projectID, parentID: m.sessionID })
    const { mission } = await h.callTool("mission_task", {
      action: "create", key: "work", sessionID: "ses_worker", status: "running",
    }, m.sessionID)
    const interrupt = h.ctx.session.interrupt
    let reported = false, resumed = false
    Object.assign(h.ctx.session, {
      interrupt: (input: Parameters<typeof interrupt>[0]) => interrupt(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.sessionID !== "ses_worker") return
        resumed = await h.callRpc("control", { missionID: m.id, action: "resume" }).then(() => true, () => false)
        reported = await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, "ses_worker")
          .then(() => true, () => false)
      }))),
    })
    const result = await h.callRpc("control", { missionID: m.id, action: "pause", expectedRevision: mission.revision })
    assert.equal(resumed, false)
    assert.equal(reported, true)
    assert.equal(result.mission.nodes[0].status, "completed")
    assert.equal(h.prompts.length, 1)
  } finally { await h.dispose() }
})

for (const failure of ["read", "command", "confirmation"]) {
  it(`retries a whole conditional tree pause after the child's goal ${failure} fails`, async () => {
    let failedSession: string | undefined
    let reads = 0
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      failGoalRead: id => id === failedSession && (failure === "read" || (failure === "confirmation" && ++reads === 2)),
    })
    try {
      const root = await h.callRpc("create", brief)
      const first = await h.callRpc("create", { ...brief, parentID: root.id })
      await h.callRpc("create", { ...brief, parentID: root.id })
      const read = () => h.callRpc("get", { missionID: root.id })
      const original = await read()
      const pause = () => h.callRpc("control", {
        missionID: root.id, action: "pause", graceful: true, expectedRevision: original.mission.revision,
      })
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => failure === "command" && input.sessionID === failedSession
          ? Effect.fail(new Error("pause refused")) : command(input),
      })
      failedSession = first.sessionID
      const before = h.commands.length
      await assert.rejects(pause(), conflict)
      if (failure === "read") assert.equal(h.commands.length, before, "a goal was changed before validation")
      assert.deepEqual(await read(), original)
      assert.deepEqual([...h.goals.values()].map(g => g?.status), ["active", "active", "active"])
      failedSession = undefined
      const confirmed = await pause()
      assert.ok(confirmed.mission.revision > original.mission.revision)
      assert.deepEqual((await read()).tree.map((d: MissionDocV3) => d.status), ["paused", "paused", "paused"])
      assert.ok([...h.goals.values()].every(g => g?.status === "paused"))
      assert.deepEqual(h.interruptedSessions, [])
    } finally { await h.dispose() }
  })
}

it("does not resume a pre-paused goal or a replacement when a child pause confirmation fails", async () => {
  let childID: string | undefined, reads = 0
  const h = await createMockPluginHarness({
    skipStartupReconcile: true,
    failGoalRead: id => {
      if (id !== childID || ++reads !== 2) return false
      h.goals.set(id, { ...h.goals.get(id)!, id: "replacement", status: "paused" })
      return true
    },
  })
  try {
    const parent = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: parent.id })
    h.goals.set(parent.sessionID, { ...h.goals.get(parent.sessionID)!, status: "paused" })
    childID = child.sessionID
    await assert.rejects(h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true }), conflict)
    assert.deepEqual(h.commands.filter(c => c.text === "resume"), [])
    assert.deepEqual([...h.goals.values()].map(g => g?.status), ["paused", "paused"])
  } finally { await h.dispose() }
})
