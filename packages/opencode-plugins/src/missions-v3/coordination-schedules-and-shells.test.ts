import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { createMockPluginHarness, waitUntil, type MockHarness } from "./test-harness"
import { brief, daily, finish, idle, pair, peer, read, wait } from "./test-coordination"

it("keeps a live shell through peer startup and serializes the next invocation", async () => {
  let release!: () => void, started = false, overlapping = false
  const gate = new Promise<void>(resolve => { release = resolve })
  await pair(async (a, spawn) => {
    const m = await a.callRpc("create", { ...brief, schedules: [{ ...daily, kind: "shell", command: "fixture" }] })
    const tick = (h: MockHarness) => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: daily.id }, m.sessionID)
    const first = tick(a)
    try {
      await waitUntil(() => started)
      let reading = false
      const b = await spawn({
        skipStartupReconcile: false, failStorageGet: k => { if (k.endsWith(m.id)) reading = true; return false },
        runShell: async () => { overlapping = started; return { exitCode: 0, output: "peer" } },
      })
      await waitUntil(() => reading)
      const second = tick(b)
      await setImmediate()
      release()
      const results = await Promise.all([first, second])
      assert.equal(overlapping, false)
      assert.equal(results[0].outcome, "fired")
      assert.equal((await read(a, m.id)).runs[0].summary, "original")
    } finally { release() }
  }, { runShell: async () => { started = true; await gate; started = false; return { exitCode: 0, output: "original" } } })
})

for (const legacy of [false, true]) for (const reload of [false, true, "rename"]) {
  it(`${reload === "rename" ? "guarantees: " : ""}adopts a countdown without its creation receipt (legacy: ${legacy}, reload: ${reload})`, async () => {
    const start = 1_760_000_000_000
    let t = start, offline = true
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => t })
    let b = h
    try {
      const api = h.ctx.experimental.automation
      const { create, list } = api
      Object.assign(api, {
        create: (input: Parameters<typeof create>[0]) => create(input).pipe(Effect.flatMap(row => {
          Object.assign(row, { time: { created: DateTime.makeUnsafe(t) }, nextDueAt: DateTime.makeUnsafe(t + 600_000),
            trigger: { type: "at", at: new Date(t + 600_000).toISOString() } })
          return offline ? Effect.fail(new Error("lost receipt")) : Effect.succeed(row)
        })),
        list: () => offline ? Effect.fail(new Error("unavailable")) : list(),
      })
      const once = { ...daily, trigger: { type: "at", at: "in 10 minutes" } }
      const m = await h.callRpc("create", { ...brief, schedules: [once] })
      assert.equal(m.status, "paused")
      const [old] = h.automations.values()
      assert.ok(old)
      const { args } = old.action as { args: Record<string, unknown> }
      if (legacy) delete args.generation
      t += 300_000
      offline = false
      if (reload === "rename") {
        Object.assign(api, { create })
        const edited = await h.callRpc("update", { missionID: m.id, schedules: [{ ...once, name: "Renamed" }] })
        assert.equal(edited.status, "paused")
        assert.equal(edited.schedules[0].name, "Renamed")
      }
      if (reload) {
        b = await (await peer)({ now: () => t, storageData: h.storageData, goals: h.goals })
        b.sessions.set(m.sessionID, h.sessions.get(m.sessionID)!)
        Object.assign(b.ctx.experimental, { automation: api })
        await setImmediate()
      }
      await b.callRpc("control", { missionID: m.id, action: "resume" })
      if (reload !== "rename") {
        assert.deepEqual([...h.automations.keys()], [old.id])
        assert.deepEqual(h.deletedAutomations, [])
      }
      assert.equal(h.automations.size, 1)
      const [active] = h.automations.values()
      assert.deepEqual(active!.trigger, { type: "at", at: new Date(start + 600_000).toISOString() })
      const input = (active!.action as { args: Record<string, unknown> }).args
      const tick = () => b.callTool("codenomad_mission_tick", input, m.sessionID)
      assert.equal((await tick()).outcome, "skipped")
      t += 300_000
      assert.equal((await tick()).outcome, "fired")
      assert.equal((await tick()).outcome, "skipped")
      assert.equal(b.prompts.length, 1)
    } finally {
      if (b !== h) await b.dispose()
      await h.dispose()
    }
  })
}

it("boundary: an orphaned shell alone cannot keep its parent waiting", async () => {
  let release!: () => void, started = false
  const hold = new Promise<void>(resolve => { release = resolve })
  await pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const c = await a.callRpc("create", { ...brief, parentID: p.id, schedules: [{ ...daily, kind: "shell", command: "fixture" }] })
    const pending = a.callTool("codenomad_mission_tick", { missionID: c.id, scheduleID: daily.id }, c.sessionID)
    let b: MockHarness
    try {
      await waitUntil(() => started)
      b = await spawn({ autonomous: true, storageData: structuredClone(a.storageData) })
    } finally { release(); await pending }
    // The snapshot still says running, but the command has left the shared registry.
    assert.equal((await read(b, c.id)).runs[0].status, "running")
    await idle(b, p.sessionID)
    assert.deepEqual(b.prompts.map(row => row.sessionID), [p.sessionID])
  }, { autonomous: true, runShell: async () => { started = true; await hold; return { exitCode: 0, output: "Result" } } })
})

for (const exitCode of [0, 1]) for (const mixed of [true, false]) {
  it(`boundary: a live shell owns the result and wakes its autonomous parent once (mixed: ${mixed}, exit: ${exitCode})`, async () => {
    let calls = 0, release!: () => void
    const hold = new Promise<void>(resolve => { release = resolve })
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", brief)
      const shell = { ...daily, id: "job", kind: "shell", command: "fixture" }
      const c = await a.callRpc("create", { ...brief, parentID: p.id, schedules: mixed ? [shell, daily] : [shell] })
      const b = await spawn({ autonomous: true })
      const tick = a.callTool("codenomad_mission_tick", { missionID: c.id, scheduleID: shell.id, generation: 0 },
        c.sessionID, c.schedules[0].automationID)
      let runID: string
      let result: Awaited<typeof tick>
      try {
        await waitUntil(() => calls === 1)
        const active = await read(b, c.id)
        runID = active.runs[0].id
        assert.equal(active.runs[0].shell, true)
        await idle(b, c.sessionID)
        await b.callTool("mission_report", { outcome: exitCode ? "completed" : "failed", summary: "Late" }, c.sessionID)
        assert.equal((await read(a, c.id)).runs[0].status, "running")
        for (let i = 0; i < 3; i++) await idle(b, p.sessionID)
        const parent = await read(a, p.id)
        assert.deepEqual([parent.autonomy.phase, parent.autonomy.turns, parent.autonomy.stalls], ["children", 0, 0])
        assert.deepEqual(parent.autonomy.waiting, [c.id])
        assert.equal(parent.nodes[0].status, "running")
        assert.equal(a.prompts.length + b.prompts.length, 1)
      } finally { release(); result = await tick }
      await b.emitToolSuccess(c.sessionID)
      await setImmediate()
      const parent = await read(b, p.id), child = await read(b, c.id)
      const outcome = exitCode ? "failed" : "completed"
      assert.deepEqual([calls, child.launches, result.runID, child.runs[0].status, child.runs[0].summary], [1, 1, runID, outcome, "Result"])
      assert.deepEqual([parent.nodes[0].status, parent.autonomy.phase, parent.autonomy.turns, parent.autonomy.stalls],
        [outcome, "working", 1, 0])
      assert.deepEqual([...a.prompts, ...b.prompts].map(row => row.sessionID), [p.sessionID, p.sessionID])
      assert.equal(a.commands.length + b.commands.length, 0)
    }, { autonomous: true, runShell: async () => { calls++; await hold; return { exitCode, output: "Result" } } })
  })
}

for (const mode of ["startup", "resume first", "live peer"]) {
  it(`verified: a paused child publishes its one-shot shell outcome without replay (${mode})`, async () => {
    let release!: () => void, started = false, calls = 0, now = 1_760_000_000_000
    const gate = new Promise<void>(resolve => { release = resolve })
    const options = { autonomous: true, now: () => now, runShell: async () => {
      calls++
      started = true
      await gate
      return { exitCode: 0, output: "Done" }
    } }
    const a = await createMockPluginHarness({ ...options, skipStartupReconcile: true })
    let b: MockHarness | undefined
    try {
      const p = await a.callRpc("create", brief)
      const c = await a.callRpc("create", { ...brief, parentID: p.id, schedules: [
        { ...daily, kind: "shell", command: "fixture", trigger: { type: "at", at: "in 1 minute" } },
      ] })
      const id = c.schedules[0].automationID
      const tick = (h: MockHarness) => h.callTool("codenomad_mission_tick",
        { missionID: c.id, scheduleID: daily.id, generation: 0 }, c.sessionID, id)
      now += 60_000
      a.automations.delete(id)
      const pending = tick(a)
      await waitUntil(() => started)
      await a.callRpc("control", { missionID: c.id, action: "pause", graceful: true })
      const paused = await read(a, c.id)
      assert.equal(paused.runs[0].status, "running")
      // Capture the durable state before the native result. Drain the original
      // process against its own copy so its live reservation is gone on restart.
      const live = mode === "live peer"
      const storageData = live ? a.storageData : structuredClone(a.storageData)
      if (!live) {
        release()
        await pending
        await a.dispose()
      }
      let observed = false
      b = await (await peer)({ ...options, storageData, sessions: a.sessions, skipStartupReconcile: mode === "resume first",
        failStorageGet: key => { if (key.endsWith(`/${c.id}`)) observed = true; return false } })
      if (mode !== "resume first") {
        await waitUntil(() => observed, 600)
        await setImmediate()
        const current = await read(b, c.id)
        assert.equal(current.status, "paused")
        assert.equal(current.runs[0].status, live ? "running" : "failed")
        assert.equal((await read(b, p.id)).nodes[0].status, live ? "blocked" : "failed")
      }
      if (live) { release(); await pending }
      await b.callRpc("control", { missionID: c.id, action: "resume" })
      assert.equal((await tick(b)).outcome, "skipped")
      const child = await read(b, c.id)
      assert.equal(child.runs[0].id, paused.runs[0].id)
      assert.equal(child.runs[0].status, live ? "completed" : "failed")
      assert.equal((await read(b, p.id)).nodes[0].status, live ? "completed" : "failed")
      assert.deepEqual([calls, child.launches, child.runs.length, b.automations.size, b.commands.length], [1, 1, 1, 0, 0])
      assert.ok(!b.prompts.some(row => row.sessionID === c.sessionID))
      await finish(b, p.sessionID)
      assert.equal((await read(b, p.id)).status, "completed")
    } finally { release(); await b?.dispose(); await a.dispose() }
  })
}

for (const exitCode of [0, 1]) for (const action of ["move", "delete"]) {
  it(`links: a shell settled during pause keeps its prerequisite outcome on resume (${exitCode}, ${action})`, async () => {
    let release!: () => void, started = false, calls = 0
    const gate = new Promise<void>(resolve => { release = resolve })
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", brief)
      const c = await a.callRpc("create", { ...brief, parentID: p.id, schedules: [{ ...daily, kind: "shell", command: "fixture" }] })
      const key = (await read(a, p.id)).nodes[0].key
      await a.callTool("mission_task", { action: "create", key: "after", blockedBy: [key] }, p.sessionID)
      const b = await spawn()
      const pending = a.callTool("codenomad_mission_tick", { missionID: c.id, scheduleID: daily.id }, c.sessionID)
      try {
        await waitUntil(() => started)
        await b.callRpc("control", { missionID: c.id, action: "pause", graceful: true })
      } finally { release() }
      const result = await pending
      const paused = await read(b, c.id)
      assert.equal(paused.status, "paused")
      assert.equal(paused.runs[0].id, result.runID)
      assert.deepEqual((await read(b, p.id)).nodes.map((n: { status: string }) => n.status),
        exitCode ? ["failed", "pending"] : ["completed", "ready"])
      await b.callRpc("control", { missionID: c.id, action: "resume" })
      const parent = await read(b, p.id)
      assert.deepEqual(parent.nodes.map((n: { status: string }) => n.status),
        exitCode ? ["failed", "pending"] : ["completed", "ready"])
      const remove = action === "move" ? b.callRpc("update", { missionID: c.id, parentID: null })
        : b.callRpc("delete", { missionID: c.id, deleteSessions: false })
      if (exitCode) await assert.rejects(remove, /dependency/)
      else {
        await remove
        assert.deepEqual((await read(b, p.id)).nodes[0].blockedBy, [])
      }
      assert.equal(calls, 1)
      assert.ok(![...a.prompts, ...b.prompts].some(row => row.sessionID === c.sessionID))
    }, { runShell: async () => { calls++; started = true; await gate; return { exitCode, output: "result" } } })
  })
}

it("records the admitted shell failure on the same rule after pause and resume", async () => {
  let release!: () => void, started = false
  const gate = new Promise<void>(resolve => { release = resolve })
  await pair(async (a, spawn) => {
    const m = await a.callRpc("create", { ...brief, schedules: [{ ...daily, kind: "shell", command: "fixture" }] })
    const b = await spawn()
    const pending = a.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: daily.id }, m.sessionID)
    try {
      await waitUntil(() => started)
      await b.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      const resumed = await b.callRpc("control", { missionID: m.id, action: "resume" })
      assert.equal(resumed.mission.runs[0].status, "running")
    } finally { release() }
    const result = await pending
    const doc = await read(a, m.id)
    assert.deepEqual([result.outcome, doc.runs[0].status, doc.schedules[0].lastOutcome], ["failed", "failed", "failed"])
  }, { runShell: async () => { started = true; await gate; return { exitCode: 1, output: "error" } } })
})

for (const mode of ["anonymous", "ABA", "legacy", "retired one-shot", "already paused", "reactivated", "missed child idle"]) {
  it(`discards an old native invocation before any pass effects (${mode})`, () => pair(async (h, _spawn, now) => {
    const parent = mode === "missed child idle" && await h.callRpc("create", brief)
    const schedule = mode === "retired one-shot" ? { ...daily, trigger: { type: "at", at: "in 1 minute" } } : daily
    const m = await h.callRpc("create", { ...brief, schedules: [schedule], ...(parent && { parentID: parent.id, start: true }) })
    const rule = (doc: typeof m) => h.automations.get(doc.schedules[0].automationID)!
    const bare = { missionID: m.id, scheduleID: daily.id }
    const tick = (r: ReturnType<typeof rule>) => h.callTool("codenomad_mission_tick",
      parent ? bare : (r.action as { args: Record<string, unknown> }).args, m.sessionID, parent ? r.id : undefined)
    const old = rule(m)
    if (["legacy", "retired one-shot", "already paused"].includes(mode)) {
      old.action = { ...old.action as object, args: bare }
      if (mode !== "legacy") h.automations.clear()
      if (mode === "already paused") await h.callRpc("control", { missionID: m.id, action: "pause" })
    }
    if (parent) await h.callTool("mission_report", wait, parent.sessionID)
    const update = (every: string) => h.callRpc("update", {
      missionID: m.id, schedules: [{ ...daily, trigger: { type: "every", every } }],
    })
    if (mode === "reactivated") {
      await h.callRpc("control", { missionID: m.id, action: "pause" })
      await h.callRpc("control", { missionID: m.id, action: "resume" })
    } else await update("2h")
    if (mode === "already paused") await h.callRpc("control", { missionID: m.id, action: "resume" })
    if (mode === "ABA") await update("1h")
    if (parent) {
      h.goals.set(m.sessionID, { ...h.goals.get(m.sessionID)!, status: "complete", updatedAt: now() })
      h.sessions.get(m.sessionID)!.time = { idle: DateTime.makeUnsafe(now()) }
    }
    const before = await read(h, m.id)
    assert.equal((await tick(old)).outcome, "skipped")
    assert.deepEqual(await read(h, m.id), before)
    if (parent) assert.equal(h.goals.get(parent.sessionID)?.status, "paused")
    else assert.equal((await tick(rule(before))).outcome, "fired")
  }))
}
