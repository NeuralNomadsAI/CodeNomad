import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect } from "effect"
import type { MissionDocV3 } from "./schema"
import { createMockPluginHarness, harnessStore, tickArgs, waitUntil, type MockHarnessOptions } from "./test-harness"
import { setImmediate } from "node:timers/promises"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
const setup = async (options?: MockHarnessOptions) => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, ...options })
  const create = (parentID?: string) => h.callRpc("create", { title: "Test", objective: "Verify", parentID })
  const read = async (id: string) => (await h.callRpc("document", { missionID: id })).mission
  const idle = (sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
  return { h, create, read, idle }
}

const calendarRule = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }
for (const stage of [1, 2]) for (const status of ["ready", "running", "completed"]) {
  it(`inventory-change: a ${status} task arrives during child check ${stage}`, async () => {
    let now = 1_760_000_000_000
    const { h, create, read, idle } = await setup({ now: () => now })
    try {
      const p = await create()
      const once = { ...calendarRule, trigger: { type: "at", at: "in 1 minute" } }
      const c = await h.callRpc("create", { title: "Check", objective: "Verify", parentID: p.id, schedules: [once] })
      now += 60_000
      let reads = 0
      const api = h.ctx.experimental.automation, { list } = api
      Object.assign(api, { list: (input: Parameters<typeof list>[0]) => ++reads === stage
        ? Effect.promise(() => h.callTool("mission_task", { action: "create", key: "parallel", status }, p.sessionID))
          .pipe(Effect.andThen(list(input))) : list(input) })
      const reply = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID)
      const saved = await read(p.id), waiting = status === "completed"
      assert.equal(reply.waitingForChildren, waiting)
      assert.equal(saved.autonomy.phase, waiting ? "children" : "working")
      assert.deepEqual([saved.revision, saved.nodes[1].status, saved.reports.length], [reply.mission.revision, status, 1])
      assert.equal(saved.autonomy.turns, 0)
      await h.callRpc("update", { missionID: p.id, expectedRevision: reply.mission.revision, title: "Continue" })
      await idle(p.sessionID)
      assert.equal((await read(p.id)).autonomy.turns, Number(!waiting))
      await h.callRpc("control", { missionID: c.id, action: "stop" })
      await setImmediate()
      assert.equal((await read(p.id)).autonomy.turns, 1)
      assert.equal(h.prompts.filter(row => row.sessionID === p.sessionID).length, 2)
    } finally { await h.dispose() }
  })
}

for (const mode of ["missing", "sibling", "second check", "suspended ancestor", "concurrent task"]) {
  it(`receipt-order: a progress receipt includes the last child check (${mode})`, async () => {
    let now = 1_760_000_000_000
    const { h, create, read } = await setup({ now: () => now })
    try {
      const ancestor = mode === "suspended ancestor"
        ? await h.callRpc("create", { title: "Root", objective: "Check", schedules: [calendarRule] }) : undefined
      const p = await create(ancestor?.id)
      const once = { ...calendarRule, trigger: { type: "at", at: "in 1 minute" } }
      const c = await h.callRpc("create", { title: "Check", objective: "Verify", parentID: p.id, schedules: [once] })
      const sibling = mode === "sibling" && await create(p.id)
      const id = c.schedules[0].automationID
      if (ancestor) await h.callRpc("update", { missionID: ancestor.id, scheduleEnabled: false })
      now += 60_000
      if (mode === "missing" || sibling) h.automations.delete(id)
      let reads = 0
      const api = h.ctx.experimental.automation, { list } = api
      Object.assign(api, { list: (input: Parameters<typeof list>[0]) => {
        if (++reads !== 2) return list(input)
        if (mode === "second check" || ancestor) h.automations.delete(id)
        if (mode === "concurrent task") return Effect.promise(() => h.callTool("mission_task",
          { action: "create", key: "parallel", status: "completed" }, p.sessionID)).pipe(Effect.andThen(list(input)))
        return list(input)
      } })
      const before = (await read(p.id)).revision, start = h.rpcEvents.length
      const reply = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID)
      const saved = await read(p.id)
      const revisions = h.rpcEvents.slice(start).map(e => e.data as { missionID: string; revision: number })
        .filter(e => e.missionID === p.id).map(e => e.revision)
      assert.deepEqual([reply.mission.revision, revisions.at(-1), reply.mission.nodes], [saved.revision, saved.revision, saved.nodes])
      assert.ok(revisions.every((r, i) => r > (revisions[i - 1] ?? before)))
      assert.equal(saved.nodes[0].status, mode === "concurrent task" ? "ready" : "failed")
      assert.equal(reply.waitingForChildren, !!sibling || !!ancestor || mode === "concurrent task")
      assert.deepEqual(saved.reports.map((r: { id: string }) => r.id), [reply.report.id])
      assert.equal(saved.autonomy.turns, Number(mode === "second check"))
      const edit = { missionID: p.id, expectedRevision: reply.mission.revision, title: "Updated" }
      await h.callRpc("update", edit)
      await assert.rejects(h.callRpc("update", edit), /revision conflict/)
      if (ancestor) await h.callRpc("update", { missionID: ancestor.id, scheduleEnabled: true })
      if (sibling) await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sibling.sessionID)
      if (mode === "concurrent task") await h.callRpc("control", { missionID: c.id, action: "stop" })
      await setImmediate()
      assert.equal(h.prompts.filter(row => row.sessionID === p.sessionID).length, mode === "missing" ? 1 : 2)
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, p.sessionID)
    } finally { await h.dispose() }
  })
}

for (const stalls of [0, 4]) {
  it(`calendar: blocked child notifications do not consume turns or stall budget (${stalls})`, async () => {
    const { h, create, read, idle } = await setup()
    try {
      const root = await h.callRpc("create", { title: "Root", objective: "Check", schedules: [calendarRule] })
      const p = await create(root.id)
      const a = await create(p.id), b = await create(p.id)
      await idle(p.sessionID)
      const key = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
      const waiting = await read(p.id)
      waiting.autonomy.progress = { resolved: 1, started: 2 }
      waiting.autonomy.stalls = stalls
      h.storageData.set(key, waiting)
      const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: root.id, scheduleEnabled })
      await edit(false)
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, a.sessionID)
      for (let i = 0; i < 6; i++) await h.callTool("mission_report", { outcome: "progress", summary: "Work" }, b.sessionID)
      const blocked = await read(p.id)
      assert.equal(blocked.status, "running")
      assert.deepEqual(blocked.autonomy, waiting.autonomy)
      assert.equal(h.prompts.length, 3)
      await edit(true)
      await waitUntil(() => [...h.storageData.values()].some(d => (d as any).id === p.id && (d as any).autonomy.phase !== "children"))
      const after = await read(p.id)
      assert.equal(after.autonomy.stalls, stalls + 1)
      assert.equal(after.autonomy.phase, stalls === 4 ? "stalled" : "working")
      assert.equal(h.prompts.length, stalls === 4 ? 3 : 4)
    } finally { await h.dispose() }
  })
}

for (const fault of ["one read", "pass changed", "persistent"]) {
  it(`calendar: rechecks only the released autonomous pass after an unavailable session (${fault})`, async () => {
    let target = "", reads = 0
    const h = await createMockPluginHarness({ autonomous: true, now: Date.now, skipStartupReconcile: true,
      failSessionGet: id => id === target && (++reads === 1 || fault === "persistent") })
    try {
      const root = await h.callRpc("create", { title: "Root", objective: "Check", schedules: [calendarRule] })
      const c = await h.callRpc("create", { title: "Child", objective: "Work", parentID: root.id })
      const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: root.id, scheduleEnabled })
      await edit(false)
      target = c.sessionID
      h.sessions.get(target)!.time = { idle: DateTime.makeUnsafe(Date.now() + 1) }
      await edit(true)
      await waitUntil(() => reads === 1)
      if (fault === "pass changed") {
        const key = [...h.storageData.keys()].find(k => k.endsWith(`/${c.id}`))!
        h.storageData.set(key, { ...c, runs: [{ ...c.runs[0], id: "replacement" }] })
      }
      if (fault === "one read") await waitUntil(() => h.prompts.length === 2, 900)
      else if (fault === "persistent") await waitUntil(() => reads === 3, 900)
      else await new Promise(resolve => setTimeout(resolve, 350))
      assert.equal(h.prompts.length, fault === "one read" ? 2 : 1)
      assert.equal(reads, fault === "pass changed" ? 1 : 3)
    } finally { await h.dispose() }
  })
}

for (const fault of ["one read", "persistent", "manual goal"]) {
  it(`guarantees: rechecks an unavailable Goal before releasing a child wait (${fault})`, async () => {
    let target = "", reads = 0
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
      failGoalRead: id => id === target && (++reads === 1 || fault === "persistent") })
    try {
      const brief = { title: "Work", objective: "Check" }
      const root = await h.callRpc("create", { ...brief, schedules: [calendarRule] })
      const p = await h.callRpc("create", { ...brief, parentID: root.id })
      const c = await h.callRpc("create", { ...brief, parentID: p.id })
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: root.id, scheduleEnabled })
      await edit(false)
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
      target = p.sessionID
      if (fault === "manual goal") h.goals.set(target, {
        id: "independent", objective: "Manual", status: "active", updatedAt: Date.now(), boot: "manual", rounds: 0, maxRounds: 10,
      })
      await edit(true)
      await waitUntil(() => reads > 0)
      await setImmediate()
      const saved = (await h.callRpc("document", { missionID: p.id })).mission
      assert.equal(saved.autonomy.phase, fault === "one read" ? "working" : "blocked")
      assert.equal(saved.autonomy.turns, fault === "one read" ? 1 : 0)
      if (fault !== "one read") assert.equal(saved.autonomy.progress, undefined)
      assert.equal(reads, 2)
      assert.deepEqual(h.prompts.slice(2).map(p => p.sessionID), fault === "one read" ? [target] : [])
      assert.equal(h.commands.length, 0)
    } finally { await h.dispose() }
  })
}

for (const fault of ["one read", "persistent", "foreign", "interrupt", "manual goal", "goal during switch"]) {
  it(`integration: verifies the autonomous parent before waking after detach (${fault})`, async () => {
    let target = "", reads = 0
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
      failSessionGet: sid => {
        if (sid !== target) return false
        reads++
        return fault === "persistent" || (reads === 1 && ["one read", "foreign", "interrupt"].includes(fault))
      } })
    try {
      const p = await h.callRpc("create", { title: "Parent", objective: "Check",
        profiles: { coordinator: { agent: "build", model: { providerID: "demo", id: "work" } } } })
      h.sessions.set("ses_child", { id: "ses_child", projectID: p.projectID, title: "Child" })
      const c = await h.callRpc("create", { parentID: p.id, title: "Child", objective: "Check", sessionID: "ses_child" })
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      const manual = { ...h.goals.get(c.sessionID)!, id: "independent", objective: "Manual" }
      target = p.sessionID
      const session = h.sessions.get(target)!
      session.agent = "plan"
      session.model = { providerID: "demo", id: "manual" }
      const { get, switchAgent } = h.ctx.session
      if (fault === "manual goal") h.goals.set(target, manual)
      if (fault === "foreign") session.projectID = "different"
      if (fault === "interrupt") Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => {
          if (input.sessionID !== target || reads !== 2) return
          await h.emitUserInterrupt(target)
          await setImmediate()
        }))),
      })
      if (fault === "goal during switch") Object.assign(h.ctx.session, {
        switchAgent: (input: Parameters<typeof switchAgent>[0]) => switchAgent(input).pipe(
          Effect.tap(() => Effect.sync(() => { h.goals.set(target, manual) }))),
      })
      const prompts = h.prompts.length
      await h.callRpc("update", { missionID: c.id, parentID: null })
      if (fault === "interrupt") await waitUntil(() => [...h.storageData.values()].some(d =>
        (d as any).id === p.id && (d as any).autonomy.phase === "interrupted"), 600)
      const saved = (await h.callRpc("document", { missionID: p.id })).mission
      assert.deepEqual(h.prompts.slice(prompts).map(p => p.sessionID), fault === "one read" ? [target] : [])
      if (fault === "one read") assert.deepEqual([saved.status, saved.autonomy.phase, session.agent], ["running", "working", "build"])
      if (fault === "persistent") assert.equal(reads, 2)
      if (fault === "one read") assert.equal(reads, 2)
      assert.equal(session.model.id, fault === "one read" ? "work" : "manual")
      if (fault !== "one read" && fault !== "goal during switch") assert.equal(session.agent, "plan")
      if (fault.includes("goal")) assert.deepEqual(h.goals.get(target), manual)
    } finally { await h.dispose() }
  })
}

it("integration: progress alone keeps an autonomous parent waiting", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const p = await create()
    const child = await create(p.id)
    await idle(p.sessionID)
    await h.callTool("mission_report", { outcome: "progress", summary: "Working" }, child.sessionID)
    assert.equal((await read(p.id)).autonomy.phase, "children")
    const system: Array<{ type: "text"; text: string }> = []
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: p.sessionID, system }))
    assert.doesNotMatch(system.map(p => p.text).join("\n"), /next report wakes you/)
    assert.equal(h.prompts.length, 2)
  } finally { await h.dispose() }
})

for (const open of ["child", "task", "none"]) {
  it(`results: validates an autonomous completion before acknowledging resume callbacks (${open})`, async () => {
    const { h, create, read } = await setup()
    try {
      const p = await create()
      const c = open === "child" ? await create(p.id) : undefined
      if (open === "task") await h.callTool("mission_task", { action: "create", key: "pending" }, p.sessionID)
      await h.callRpc("control", { missionID: p.id, action: "pause" })
      const { prompt } = h.ctx.session
      let accepted: boolean | undefined
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) =>
        i.sessionID !== (c ?? p).sessionID ? prompt(i) : Effect.promise(async () => {
          accepted = await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, p.sessionID)
            .then(() => true, error => { assert.match(error.message, /Resolve open tasks/); return false })
        }).pipe(Effect.andThen(prompt(i))) })
      await h.callRpc("control", { missionID: p.id, action: "resume" })
      assert.equal(accepted, open === "none")
      const after = await read(p.id)
      assert.equal(after.status, accepted ? "completed" : "running")
      assert.equal(after.reports.length, Number(accepted))
      if (c) assert.equal((await read(c.id)).status, "running")
    } finally { await h.dispose() }
  })
}

for (const worker of [false, true]) for (const nested of [false, true]) {
  it(`pass-state: an interruption survives a failed ownership scan (worker: ${worker}, descendant: ${nested})`, async () => {
    let key = "", failures = 0
    const { h, create, read } = await setup({ failStorageScan: () => {
      if (failures === 2 || (h.storageData.get(key) as any)?.status !== "paused") return false
      failures++
      return true
    } })
    try {
      const p = await create(), c = await create(p.id), leaf = nested && await create(c.id)
      if (worker) {
        h.sessions.set("ses_worker", { id: "ses_worker", title: "Work", projectID: c.projectID, parentID: c.sessionID })
        await h.callTool("mission_task", { action: "create", key: "t", status: "running", sessionID: "ses_worker" }, c.sessionID)
      }
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID)
      assert.equal(wait.waitingForChildren, true)
      key = [...h.storageData.keys()].find(k => k.endsWith(`/${c.id}`))!
      const revision = (await read(c.id)).revision
      await h.emitUserInterrupt(c.sessionID)
      await waitUntil(() => failures === 2)
      await setImmediate()
      assert.equal((await read(c.id)).autonomy.phase, "interrupted")
      const parent = await read(p.id)
      assert.deepEqual([parent.nodes[0].status, parent.autonomy.phase, parent.autonomy.turns], ["blocked", "working", 1])
      assert.ok(h.rpcEvents.some(e => (e.data as any).missionID === c.id && (e.data as any).revision > revision))
      if (leaf) assert.equal((await read(leaf.id)).status, "paused")
      assert.deepEqual(h.interruptedSessions, leaf ? [leaf.sessionID] : [])
      await h.emitUserInterrupt(c.sessionID)
      await setImmediate()
      assert.equal(h.prompts.filter(row => row.sessionID === p.sessionID).length, 2)
    } finally { await h.dispose() }
  })
}

for (const fault of ["first read", "update read", "publication unavailable"]) {
  it(`results: an autonomous blocker pauses descendants independently of parent publication (${fault})`, async () => {
    let parentKey = "", childKey = "", reads = 0
    const { h, create, read } = await setup({ failStorageGet: key => {
      if (key !== parentKey || (h.storageData.get(childKey) as any)?.autonomy?.phase !== "blocked") return false
      reads++
      return fault === "publication unavailable" ? reads <= 2 : reads === (fault === "first read" ? 1 : 2)
    } })
    try {
      const sid = "ses_adopted"
      h.sessions.set(sid, { id: sid, title: "Parent", projectID: "prj_demo" })
      const p = await h.callRpc("create", { title: "Parent", objective: "Check", sessionID: sid })
      const c = await create(p.id)
      const leaf = await create(c.id)
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
      assert.equal(wait.waitingForChildren, true)
      parentKey = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
      childKey = [...h.storageData.keys()].find(k => k.endsWith(`/${c.id}`))!
      const report = h.callTool("mission_report", { outcome: "blocked", summary: "Need access" }, c.sessionID)
      if (fault === "publication unavailable") await report.catch(() => undefined)
      else await report
      await waitUntil(() => h.interruptedSessions.includes(leaf.sessionID), 600)
      assert.equal((await read(leaf.id)).status, "paused")
      assert.equal((await read(c.id)).reports.length, 1)
      assert.equal(h.interruptedSessions.filter(id => id === leaf.sessionID).length, 1)
      if (fault !== "publication unavailable") {
        await waitUntil(() => h.goals.get(sid)?.status === "active", 600)
        assert.equal((await read(p.id)).nodes[0].status, "blocked")
        assert.equal(h.commands.filter(cmd => cmd.sessionID === sid && cmd.text === "resume").length, 1)
      }
    } finally { await h.dispose() }
  })
}

it("receipts: a blocked report during child resume pauses the resumed branch after replay", async () => {
  const { h, create, read } = await setup()
  try {
    const p = await create()
    const c = await create(p.id)
    const leaf = await create(c.id)
    await h.callRpc("control", { missionID: p.id, action: "pause" })
    h.interruptedSessions.length = 0
    const { prompt } = h.ctx.session
    let reported = false
    Object.assign(h.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
      input.sessionID !== c.sessionID ? prompt(input) : Effect.promise(async () => {
        await h.callTool("mission_report", { outcome: "blocked", summary: "Need access" }, p.sessionID)
        reported = true
      }).pipe(Effect.andThen(prompt(input))) })
    await h.callRpc("control", { missionID: p.id, action: "resume" })
    assert.ok(reported)
    const blocked = await read(p.id)
    assert.deepEqual([blocked.status, blocked.autonomy.phase, blocked.reports.length], ["paused", "blocked", 1])
    await waitUntil(() => h.interruptedSessions.includes(leaf.sessionID), 650)
    for (const child of [c, leaf]) {
      assert.equal((await read(child.id)).status, "paused")
      assert.equal(h.interruptedSessions.filter(id => id === child.sessionID).length, 1)
    }
  } finally { await h.dispose() }
})

for (const budget of [0, 100, 10]) {
  it(`joint: keeps parent idle and usage while a descendant resumes (budget: ${budget})`, async () => {
    const { h, create, read, idle } = await setup()
    try {
      const p = await h.callRpc("create", { title: "Work", objective: "Check", ...(budget ? { tokenBudget: budget } : {}) })
      const c = await create(p.id)
      const control = (action: string) => h.callRpc("control", { missionID: p.id, action })
      await control("pause")
      const { prompt } = h.ctx.session
      Object.assign(h.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
        input.sessionID !== c.sessionID ? prompt(input) : Effect.promise(async () => {
          if (budget) {
            await Effect.runPromise(h.contextHooks[0]!({ sessionID: p.sessionID, system: [] }))
            await h.emitSessionEvent("session.step.ended", { sessionID: p.sessionID, cost: 0.1,
              tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
            await setImmediate()
          }
          await idle(p.sessionID)
          await idle(p.sessionID)
        }).pipe(Effect.andThen(prompt(input))) })
      await control("resume")
      const phase = budget === 10 ? "budget" : "children"
      await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.id === p.id
        && (d as any).autonomy.phase === phase && (d as any).status === (budget === 10 ? "paused" : "running")), 700)
      const parent = await read(p.id)
      assert.equal(parent.runs.at(-1).id, p.runs.at(-1).id)
      assert.equal(parent.autonomy.tokens, budget ? 10 : 0)
      assert.equal(parent.autonomy.cost, budget ? 0.1 : 0)
      if (budget !== 10) await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
      assert.equal(h.prompts.filter(row => row.sessionID === p.sessionID).length, budget === 10 ? 2 : 3)
    } finally { await h.dispose() }
  })
}

for (const action of ["detach", "delete"]) for (const read of ["parent", "child"]) {
  it(`joint: retries a lost ${read} read after the last child leaves (${action})`, async () => {
    let failed = false, parentKey = "", childKey = ""
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
      failStorageGet: key => {
        if (failed || !parentKey || key !== (read === "parent" ? parentKey : childKey)) return false
        return failed = (h.storageData.get(parentKey) as any).nodes.length === 0
      } })
    try {
      const p = await h.callRpc("create", { title: "Parent", objective: "Check" })
      const c = await h.callRpc("create", { title: "Child", objective: "Work", parentID: p.id })
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      childKey = [...h.storageData.keys()].find(k => k.endsWith(`/${c.id}`))!
      parentKey = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
      if (action === "detach") await h.callRpc("update", { missionID: c.id, parentID: null })
      else await h.callRpc("delete", { missionID: c.id })
      await waitUntil(() => h.prompts.length > 2, 600)
      assert.ok(failed)
      assert.deepEqual(h.prompts.slice(2).map(p => p.sessionID), [p.sessionID])
    } finally { await h.dispose() }
  })
}

for (const stage of ["child read", "descendant resume"]) {
  it(`join: user interruption during ${stage} keeps authority over the same parent pass`, async () => {
    const { h, create, read, idle } = await setup()
    try {
      const p = await create()
      const c = await h.callRpc("create", { parentID: p.id, title: "Child", objective: "Check", start: stage !== "child read" })
      const control = (action: string) => h.callRpc("control", { missionID: p.id, action })
      let interrupted = false
      const interrupt = async () => {
        interrupted = true
        await h.emitUserInterrupt(p.sessionID)
        await setImmediate()
      }
      if (stage === "child read") {
        const { get } = h.ctx.storage
        Object.assign(h.ctx.storage, { get: (key: string) => {
          if (!key.endsWith(`/${c.id}`) || interrupted) return get(key)
          return Effect.promise(interrupt).pipe(Effect.andThen(get(key)))
        } })
        await idle(p.sessionID)
        if (!interrupted) throw new Error("Missing child read")
      } else {
        await control("pause")
        const { prompt } = h.ctx.session
        Object.assign(h.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
          input.sessionID === c.sessionID ? Effect.promise(interrupt).pipe(Effect.andThen(prompt(input))) : prompt(input) })
        await control("resume")
      }
      assert.ok(interrupted)
      await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.id === p.id && (d as any).autonomy.phase === "interrupted"), 600)
      const saved = await read(p.id)
      assert.equal(saved.status, "paused")
      assert.equal(saved.runs.at(-1).id, p.runs.at(-1).id)
      assert.equal(h.prompts.filter(row => row.sessionID === p.sessionID).length, stage === "child read" ? 1 : 2)
    } finally { await h.dispose() }
  })
}

it("review: a user interrupt during final wake verification revokes synthetic delivery", async () => {
  let target = ""
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
    beforeGoalRead: async sid => {
      if (sid !== target) return
      target = ""
      await h.emitUserInterrupt(sid)
      await setImmediate()
    } })
  try {
    const m = await h.callRpc("create", { title: "Work", objective: "Check" })
    target = m.sessionID
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: target, background: [] }))
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.autonomy?.phase === "interrupted"))
    assert.equal(h.prompts.length, 1)
  } finally { await h.dispose() }
})

for (const fault of ["owner", "document", "persistent owner", "persistent document"]) {
  it(`verified: retries only unavailable storage reads for a single adopted Goal clear (${fault})`, async () => {
    let active = false, reads = 0, childKey = ""
    const inject = () => active && (++reads === 1 || fault.startsWith("persistent"))
    const { h, create, read, idle } = await setup({
      failStorageScan: () => fault.endsWith("owner") && inject(),
      failStorageGet: key => fault.endsWith("document") && key === childKey && inject(),
    })
    try {
      const parent = await create()
      const sid = "ses_adopted"
      h.sessions.set(sid, { id: sid, title: "Child", projectID: parent.projectID })
      const c = await h.callRpc("create", { parentID: parent.id, title: "Child", objective: "Check", sessionID: sid })
      const leaf = await create(c.id)
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
      assert.equal(wait.waitingForChildren, true)
      await idle(parent.sessionID)
      assert.equal((await read(parent.id)).autonomy.phase, "children")
      const commands = h.commands.length, prompts = h.prompts.length
      childKey = [...h.storageData.keys()].find(k => k.endsWith(`/${c.id}`))!
      active = true
      await h.emitGoalChanged(sid, null)
      active = false
      const persistent = fault.startsWith("persistent")
      assert.equal(!!(await read(c.id)).goal.childWait.interrupted, !persistent)
      if (persistent) assert.equal(reads, 2)
      assert.deepEqual(h.prompts.slice(prompts).map(p => p.sessionID), persistent ? [] : [parent.sessionID])
      await h.emitGoalChanged(sid, null)
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, leaf.sessionID)
      assert.deepEqual(h.prompts.slice(prompts).map(p => p.sessionID), [parent.sessionID])
      assert.equal(h.commands.length, commands)
    } finally { await h.dispose() }
  })
}

for (const [group, reason] of [
  ["review", "interruption"], ["joint", "manual pause"], ["engine", "clear"],
  ["engine", "startup pause"], ["engine", "startup clear"],
  ["integration", "replacement"], ["integration", "startup replacement"],
  ["combined", "one unavailable read then clear"], ["combined", "persistent clear"],
  ["combined", "changed pass clear"], ["combined", "changed receipt clear"],
] as const) it(`${group}: ${reason} during an adopted child's native wait releases only its autonomous parent`, async () => {
  let target = "", reads = 0, key = ""
  const { h, create, read, idle } = await setup({
    failGoalRead: id => {
      if (id !== target) return false
      if (++reads === 2 && reason.startsWith("changed")) {
        const doc = structuredClone(h.storageData.get(key)) as any
        if (reason === "changed pass clear") doc.runs.at(-1).id = "replacement"
        else doc.goal.childWait.pausedAt++
        h.storageData.set(key, doc)
      }
      return reads === 1 || reason === "persistent clear"
    },
  })
  let host = h
  try {
    const p = await create()
    const sid = "ses_adopted"
    h.sessions.set(sid, { id: sid, title: "Adopted", projectID: p.projectID })
    const child = await h.callRpc("create", { parentID: p.id, title: "Child", objective: "Check", sessionID: sid })
    const leaf = await create(child.id)
    const result = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
    assert.equal(result.waitingForChildren, true)
    await idle(p.sessionID)
    assert.equal((await read(p.id)).autonomy.phase, "children")
    const startup = reason.startsWith("startup")
    const replacement = reason.endsWith("replacement")
    const foreign = { ...h.goals.get(sid)!, status: "active" as const, id: "different", objective: "Independent" }
    const prompts = startup ? 0 : h.prompts.length, commands = startup ? 0 : h.commands.length
    if (group === "combined") {
      target = sid
      key = [...h.storageData.keys()].find(k => k.endsWith(`/${child.id}`))!
    }
    if (reason === "interruption") await h.emitUserInterrupt(sid)
    else {
      const paused = h.goals.get(sid)!
      const live = replacement ? foreign : reason.endsWith("clear") ? null : { ...paused, updatedAt: paused.updatedAt + 1 }
      if (startup) {
        await h.dispose()
        h.goals.set(sid, live)
        host = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions, goals: h.goals })
      } else await h.emitGoalChanged(sid, live)
    }
    if (group === "combined") {
      assert.equal(reads, 2)
      if (reason !== "one unavailable read then clear") {
        assert.ok(!(await read(child.id)).goal.childWait.interrupted)
        assert.equal((await read(p.id)).autonomy.phase, "children")
        assert.deepEqual([h.commands.length, h.prompts.length], [commands, prompts])
        return
      }
    }
    await waitUntil(() => host.prompts.some((row, i) => i >= prompts && row.sessionID === p.sessionID), 600)
    assert.equal((await host.callRpc("document", { missionID: child.id })).mission.goal.childWait.interrupted, true)
    await host.callTool("mission_report", { outcome: "completed", summary: "Done" }, leaf.sessionID)
    assert.deepEqual(host.prompts.slice(prompts).map(p => p.sessionID), [p.sessionID])
    assert.equal(host.commands.length, commands)
    if (replacement) assert.deepEqual(host.goals.get(sid), foreign)
    else assert.equal(host.goals.get(sid)?.status, reason.endsWith("clear") ? undefined : "paused")
  } finally { await host.dispose() }
})

it("engine: a quiet adopted child publishes progress after a blocker without forwarding either summary", async () => {
  const { h, create, read } = await setup()
  try {
    const parent = await create()
    const sid = "ses_quiet"
    h.sessions.set(sid, { id: sid, title: "Quiet", projectID: parent.projectID })
    await h.callRpc("create", { parentID: parent.id, title: "Quiet", objective: "Verify", sessionID: sid, autoReport: false })
    const prompts = h.prompts.length
    for (const outcome of ["blocked", "progress"]) {
      const report = await h.callTool("mission_report", { outcome, summary: "Private" }, sid)
      const [node] = (await read(parent.id)).nodes
      assert.deepEqual([node.status, node.summary, report.notifiedParent, h.prompts.length],
        [outcome === "blocked" ? "blocked" : "running", undefined, false, prompts])
    }
  } finally { await h.dispose() }
})

for (const autonomous of [true, false]) for (const fault of ["one read", "persistent", "switch"]) {
  it(`engine: enforces the edited coordinator profile before opening (${fault}, autonomous: ${autonomous})`, async () => {
    let target = "", reads = 0
    const h = await createMockPluginHarness({ autonomous, skipStartupReconcile: true,
      failSessionGet: id => id === target && (++reads === 1 && fault === "one read" || fault === "persistent") })
    try {
      const m = await h.callRpc("create", { title: "Draft", objective: "Work", start: false, profiles: { coordinator: { agent: "plan" } } })
      await h.callRpc("update", { missionID: m.id, profiles: { coordinator: { agent: "build" } } })
      target = m.sessionID
      const { prompt, command } = h.ctx.session
      const agents: Array<string | undefined> = []
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => { agents.push(h.sessions.get(target)?.agent); return prompt(i) },
        command: (i: Parameters<typeof command>[0]) => { agents.push(h.sessions.get(target)?.agent); return command(i) },
        ...(fault === "switch" ? { switchAgent: () => Effect.fail(new Error("refused")) } : {}),
      })
      const result = await h.callRpc("control", { missionID: m.id, action: "start" })
      const ok = fault === "one read"
      assert.deepEqual(agents, ok ? (autonomous ? ["build"] : ["build", "build"]) : [])
      assert.equal(result.mission.runs.at(-1).status, ok ? "running" : "failed")
      assert.ok(reads <= 3)
    } finally { await h.dispose() }
  })
}

for (const state of ["working", "waiting", "paused", "deferred"]) {
  it(`review: reports actual autonomous parent delivery (${state})`, async () => {
    const { h, create, idle } = await setup()
    try {
      const p = await create()
      const c = await create(p.id)
      if (state !== "working") await idle(p.sessionID)
      if (state === "paused") {
        const key = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
        h.storageData.set(key, { ...(h.storageData.get(key) as object), status: "paused" })
      }
      if (state === "deferred") await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [{ sessionID: p.sessionID }] }))
      const before = h.prompts.length
      const receipt = await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
      assert.equal(receipt.notifiedParent, state === "waiting")
      assert.equal(h.prompts.length - before, Number(state === "waiting"))
    } finally { await h.dispose() }
  })
}

it("continues past 50 advancing turns, then stops repeated activity without a native goal", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const m = await create()
    for (let i = 0; i < 60; i++) {
      await h.callTool("mission_task", { action: "create", key: `unit-${i}`, status: "completed", summary: `verified ${i}` }, m.sessionID)
      await idle(m.sessionID)
    }
    assert.equal((await read(m.id)).autonomy.turns, 60)
    assert.equal(h.commands.length, 0)
    for (let i = 0; i < 7; i++) {
      if (i < 5) await h.callTool("mission_report", { outcome: "progress", summary: `Checking again ${i}` }, m.sessionID)
      await idle(m.sessionID)
    }
    assert.equal((await read(m.id)).autonomy.phase, "stalled")
    assert.equal((await read(m.id)).status, "paused")
    assert.equal(h.prompts.length, 65)
  } finally { await h.dispose() }
})

for (const fault of ["child", "parent", "lost reply"]) {
  it(`charges both pass budgets once across a failed write (${fault})`, async () => {
    const { h, idle } = await setup()
    try {
      const input = { title: "Budget", objective: "Check", start: true, tokenBudget: 10, schedules: [calendarRule] }
      const root = await h.callRpc("create", input)
      const child = await h.callRpc("create", { ...input, parentID: root.id })
      const stored = (id: string) => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const { sessionID } = child
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      const { set } = h.ctx.storage
      let failed = false
      Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
        if (failed || !args[0].endsWith(`/${fault === "child" ? child.id : root.id}`)) return set(...args)
        failed = true
        const error = Effect.fail(new Error("charge unavailable"))
        return fault === "lost reply" ? set(...args).pipe(Effect.andThen(error)) : error
      } })
      await h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
        tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
      await waitUntil(() => failed)
      await waitUntil(() => h.automations.size === 0, 500)
      await idle(sessionID)
      for (const { id } of [root, child]) {
        const { status, autonomy } = stored(id)
        assert.deepEqual([status, autonomy.phase, autonomy.tokens, autonomy.cost], ["paused", "budget", 10, 0.1])
      }
      assert.equal(h.prompts.length, 2)
    } finally { await h.dispose() }
  })
}

for (const stage of ["report", "partial", "active", "child", "ancestor", "lost reply", "unread reply",
  "persistent", "persistent partial", "reloaded", "two peers", "next pass", "new coordinator", "later charge",
  "late report", "late partial", "manual pause", "later idle"]) {
  it(`settles only the missing budget charge after two refused writes (${stage})`, async () => {
    let time = Date.now(), writes = 0, unread = 0
    const now = () => ++time
    const { h, idle } = await setup({ now })
    const peers = [h]
    const queue = await holdAccounting(h)
    const input = { title: "Budget", objective: "Check", start: true, tokenBudget: 10, schedules: [calendarRule] }
    const ancestor = stage === "ancestor" && await h.callRpc("create", input)
    const parent = await h.callRpc("create", { ...input, parentID: ancestor ? ancestor.id : undefined })
    const late = stage === "late report" || stage === "late partial"
    const child = await h.callRpc("create", { ...input, parentID: parent.id, tokenBudget: late ? 100 : 10 })
    const target = stage === "child" ? child : parent
    const stored = (id: string) => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const state = () => stored(parent.id)
    const sent = () => peers.flatMap(p => p.prompts).filter(p => p.sessionID === parent.sessionID).length
    const partial = stage.endsWith("partial") || stage === "later charge"
    const persistent = stage.startsWith("persistent") || late ||
      ["reloaded", "two peers", "next pass", "new coordinator", "later charge", "manual pause", "later idle"].includes(stage)
    const report = !late && !["active", "child", "reloaded", "two peers", "later charge"].includes(stage)
    const { get, set } = h.ctx.storage
    let refuse = true
    try {
      await idle(parent.sessionID)
      assert.equal(state().autonomy.phase, "children")
      const { sessionID } = child
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      await queue.charge(sessionID, partial ? 2 : 8)
      await setImmediate()
      if (report) await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      assert.equal(sent(), 1)
      Object.assign(h.ctx.storage, {
        get: (...args: Parameters<typeof get>) => unread && args[0].endsWith("/" + target.id)
          ? Effect.suspend(() => { unread--; return Effect.fail(new Error("Lost readback")) }) : get(...args),
        set: (...args: Parameters<typeof set>) => {
          if (!refuse || !args[0].endsWith("/" + target.id) || !(args[1] as any).autonomy.tokens) return set(...args)
          if (!persistent && writes >= 2) return set(...args)
          writes++
          const error = Effect.fail(new Error("Charge refused"))
          if (writes === 2 && stage.endsWith("reply")) {
            if (stage === "unread reply") unread = 2
            return set(...args).pipe(Effect.andThen(error))
          }
          return error
        },
      })
      await queue.drain()
      if (persistent) {
        assert.equal(sent(), 1)
        assert.equal(state().autonomy.turns, 0)
        assert.equal(state().autonomy.tokens, 0)
        assert.ok(writes >= 2 && writes <= 3)
        if (stage === "persistent" || stage === "persistent partial") {
          const before = writes
          await idle(parent.sessionID)
          await setImmediate()
          assert.ok(writes <= before + 1)
          assert.equal(sent(), 1)
        }
        refuse = false
        if (stage === "next pass" || stage === "new coordinator") {
          if (stage === "next pass") state().runs[0].id = "run_successor"
          else state().sessionID = "ses_replacement"
          state().autonomy.phase = "working"
          delete state().autonomy.waiting
        }
        if (stage === "late report") {
          await assert.rejects(h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID), /budget exhausted/)
        } else if (stage === "late partial") {
          await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        } else if (stage === "manual pause") {
          await h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
        } else if (stage === "later idle") {
          await idle(parent.sessionID)
        } else if (stage === "later charge") {
          await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
          await queue.charge(sessionID, 4)
        } else {
          await h.dispose()
          const options = { autonomous: true, now, storageData: h.storageData, sessions: h.sessions }
          peers.push(...await Promise.all(Array.from({ length: stage === "two peers" ? 2 : 1 }, () => createMockPluginHarness(options))))
        }
      }
      if (stage === "next pass" || stage === "new coordinator") {
        await setImmediate()
        await setImmediate()
        assert.equal(state().autonomy.tokens, 0)
        assert.equal(state().status, "running")
        return
      }
      const below = partial && stage !== "later charge"
      await waitUntil(() => below ? state().autonomy.turns === 1 : state().status === "paused", 900)
      await setImmediate()
      const expected = below ? 4 : 10
      for (const m of [parent, child, ...(ancestor ? [ancestor] : [])]) {
        const doc = stored(m.id)
        assert.equal(doc.autonomy.tokens, expected)
        assert.equal(doc.autonomy.cost, stage === "later charge" ? 0.2 : 0.1)
        if (!below && (m !== child || (!report && !late))) assert.deepEqual([doc.status, doc.autonomy.phase], ["paused", "budget"])
      }
      assert.equal(state().autonomy.turns, Number(below))
      assert.equal(sent(), below ? 2 : 1)
      if (stage === "late report") assert.equal(stored(child.id).status, "paused")
      if (!below) assert.ok(!state().schedules[0].automationID)
    } finally { queue.release(); for (const peer of peers) await peer.dispose() }
  })
}

for (const exhausted of [false, true]) for (const stage of [
  "provider", "inactivity", "quota", "last quota", "user", "idle", "watched", "timer", "mixed", "parent", "peer", "persistent",
  "report", "opening", "persistent quota", "persistent user", "persistent inactivity",
]) {
  it(`preserves the unconfirmed charge before settling the pass (${stage}, exhausted: ${exhausted})`, async () => {
    let time = Date.now(), writes = 0, target = "", armed = false
    const now = () => ++time
    const persistent = stage.startsWith("persistent")
    const { h, idle } = await setup({ now, failStorageSet: key =>
      armed && key.endsWith("/" + target) && (++writes <= 3 || persistent) })
    const peers = [h]
    let release!: () => void, entered = false
    const gate = new Promise<void>(resolve => { release = resolve })
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Budget", objective: "Verify",
        tokenBudget: 10, schedules: stage === "mixed"
          ? [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] : [calendarRule] })
      target = id
      const fire = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const stored = (key = id) => [...h.storageData.values()].find(d => (d as any)?.id === key) as any
      if (stage === "opening") Object.assign(h.ctx.session, {
        prompt: () => Effect.promise(async () => { entered = true; await gate }).pipe(Effect.andThen(Effect.fail(new Error("Refused")))),
      })
      const tick = fire()
      if (stage === "opening") await waitUntil(() => entered)
      else await tick
      const runID = stored().runs[0].id
      const child = stage === "parent" && await h.callRpc("create", { title: "Child", objective: "Verify", parentID: id })
      if (child) await idle(sessionID)
      if (stage === "mixed") appendCompletedShell(stored(), true, now())
      if (stage === "last quota") stored().autonomy.attempts = 3
      const session = h.sessions.get(sessionID)!
      const sid = child ? child.sessionID : sessionID
      const options = { autonomous: true, now, storageData: h.storageData, sessions: h.sessions }
      if (stage === "watched" || stage === "timer") {
        if (stage === "watched") session.time = { busy: DateTime.makeUnsafe(now()) }
        else Object.assign(stored().autonomy, { phase: "quota", attempts: 1, retryAt: now() + 180 })
        let observed = false
        const peer = await createMockPluginHarness({ ...options, failSessionGet: key => {
          if (key === sessionID) observed = true
          return false
        } })
        peers.push(peer)
        if (stage === "watched") await waitUntil(() => observed)
        await waitUntil(() => peer.automations.size === 1)
        await setImmediate()
      }
      const prompts = () => peers.flatMap(p => p.prompts).filter(p => p.sessionID === sessionID).length
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      armed = true
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.1,
        tokens: { input: exhausted ? 8 : 2, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
      await waitUntil(() => writes === 3)
      await setImmediate()
      assert.equal(stored().autonomy.tokens, 0)
      if (stage === "peer") peers.push(await createMockPluginHarness({ ...options, skipStartupReconcile: true }))
      const actor = peers.at(-1)!
      if (stage === "opening") { release(); await tick }
      else if (stage === "report") {
        const report = h.callTool("mission_report", { outcome: "failed", summary: "Specific failure" }, sessionID)
        if (exhausted) await assert.rejects(report, /budget exhausted/)
        else await report
      } else if (stage.endsWith("user")) await actor.emitUserInterrupt(sessionID)
      else if (stage.endsWith("inactivity")) await actor.emitSessionEvent("session.execution.interrupted", { sessionID, reason: "inactivity" })
      else if (stage === "idle") await idle(sessionID)
      else if (stage === "watched") {
        session.time!.idle = DateTime.makeUnsafe(now())
        session.outcome = "failed"
        await actor.emitSessionIdle(sessionID)
      } else if (stage === "timer") time += 200
      else await actor.emitSessionEvent("session.execution.failed", {
        sessionID, error: { status: stage.endsWith("quota") ? 429 : 400, message: "Specific failure" },
      })
      if (persistent) {
        await waitUntil(() => writes > 3)
        await setImmediate()
        assert.ok(writes <= 5)
        assert.equal(stored().status, "running")
        assert.equal(prompts(), 1)
        armed = false
        await h.dispose()
        peers.push(await createMockPluginHarness(options))
      }
      const pause = exhausted || stage.endsWith("user")
      const continued = !exhausted && (stage === "idle" || stage === "timer")
      const failed = !pause && !continued && stage !== "quota" && stage !== "persistent quota"
      await waitUntil(() => pause ? stored().status === "paused" : continued ? stored().autonomy.turns === 1 :
        failed ? stored().status === "idle" : stored().autonomy.phase === "quota", 900)
      await setImmediate()
      const doc = stored()
      const expected = exhausted ? 10 : 4
      assert.deepEqual([doc.autonomy.tokens, doc.autonomy.cost], [expected, 0.1])
      assert.deepEqual([doc.runs[0].id, doc.runs[0].status], [runID, failed ? "failed" : "running"])
      assert.equal(doc.autonomy.turns, Number(continued))
      assert.equal(prompts(), Number(stage !== "opening") + Number(continued))
      if (pause) {
        assert.equal(doc.autonomy.phase, exhausted ? "budget" : "interrupted")
        assert.equal(doc.schedules[0].automationID, undefined)
        if (peers.length === 1) assert.equal((await fire()).outcome, "skipped")
      } else if (stage === "quota" || stage === "persistent quota") {
        assert.equal(doc.autonomy.attempts, 1)
        assert.ok(doc.autonomy.retryAt > time)
      } else if (failed && !stage.endsWith("inactivity") && !["watched", "opening"].includes(stage)) assert.equal(doc.runs[0].summary, "Specific failure")
      if (stage === "mixed") assert.equal(doc.runs[1].status, "completed")
      if (child) assert.deepEqual([stored(child.id).autonomy.tokens, stored(child.id).autonomy.cost], [expected, 0.1])
    } finally { release(); for (const peer of peers) await peer.dispose() }
  })
}

function openingDispatch(runID: string) {
  const scope = globalThis as Record<symbol, Map<string, number | { at?: number }> | undefined>
  const map = scope[Symbol.for("codenomad.missions.opening-dispatches.v2")]
    ?? scope[Symbol.for("codenomad.missions.opening-dispatches.v1")]
  const entry = map?.get(runID)
  return typeof entry === "number" ? entry : entry?.at
}

for (const stage of ["dispose", "cancelled", "settle-abort", "settle-error"]) {
  it(`clears a fresh opening reservation on premature exit (${stage})`, async () => {
    let time = Date.now(), target = "", failSet = false, triggered = false, injectGoal = false
    const now = () => ++time
    const peers: Array<Awaited<ReturnType<typeof createMockPluginHarness>>> = []
    let h!: Awaited<ReturnType<typeof createMockPluginHarness>>
    let failGoal = false
    h = await createMockPluginHarness({
      autonomous: true, skipStartupReconcile: true, now,
      failStorageSet: key => failSet && key.endsWith("/" + target),
      failGoalRead: () => failGoal,
      beforeGoalRead: async sid => {
        if (triggered || !target) return
        if (stage === "dispose") {
          triggered = true
          failSet = true
          await h.dispose()
        } else if (stage === "settle-abort") {
          triggered = true
          injectGoal = true
          h.goals.set(sid, { id: "gol_manual", status: "active", createdAt: now(), updatedAt: now() } as any)
        } else if (stage === "settle-error") {
          triggered = true
          failGoal = true
          failSet = true
        }
      },
    })
    peers.push(h)
    const { scan } = h.ctx.storage
    let settleRead = 0
    if (stage === "cancelled") {
      Object.assign(h.ctx.storage, {
        scan: (input: any) => Effect.promise(async () => {
          const result = await Effect.runPromise(scan(input))
          if (!triggered && target && result.entries.some(e => (e.value as any)?.id === target && (e.value as any)?.status === "running")) {
            triggered = true
            const owner = result.entries.find(e => (e.value as any)?.id === target)!
            return {
              ...result,
              entries: [...result.entries, {
                key: owner.key.slice(0, owner.key.lastIndexOf("/") + 1) + "msn_conflict_probe",
                value: { ...(owner.value as any), id: "msn_conflict_probe" },
              }],
            }
          }
          return result
        }),
      })
    } else if (stage === "settle-abort") {
      const { get } = h.ctx.storage
      Object.assign(h.ctx.storage, {
        get: (key: string) => Effect.promise(async () => {
          if (triggered && target && key.endsWith("/" + target) && ++settleRead === 1) {
            // Keep Infinity while settlement runs so manual-goal signals cannot slip in.
            assert.equal(openingDispatch(stored().runs[0].id), Infinity)
            await h.dispose()
          }
          return Effect.runPromise(get(key))
        }),
      })
    }
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === target) as any
    try {
      const created = await h.callRpc("create", { title: "Fresh", objective: "Verify", schedules: [calendarRule] })
      target = created.id
      const { sessionID } = created
      if (stage === "settle-abort") {
        await h.callRpc("control", { missionID: target, action: "start" })
      } else {
        const tick = await h.callTool("codenomad_mission_tick", { missionID: target, scheduleID: calendarRule.id }, sessionID)
          .catch(error => { if (stage === "settle-error") return { outcome: "failed" }; throw error })
        if (stage !== "settle-error") assert.equal(tick.outcome, "fired")
      }
      const runID = stored().runs[0].id
      await waitUntil(() => triggered, 500)
      await setImmediate()
      // No leaked Infinity sentinel after premature exit.
      assert.equal(openingDispatch(runID), undefined)
      assert.equal(h.prompts.filter(p => p.sessionID === sessionID).length, 0)
      assert.equal(stored().status, "running")
      // A replacement instance in the same process must not be wedged by Infinity.
      failSet = false
      failGoal = false
      if (injectGoal) h.goals.delete(sessionID)
      const h2 = await createMockPluginHarness({
        autonomous: true, now, storageData: h.storageData, sessions: h.sessions, goals: h.goals,
      })
      peers.push(h2)
      await Effect.runPromise(h2.contextHooks[0]!({ sessionID, system: [] }))
      await h2.emitSessionEvent("session.step.ended", {
        sessionID, cost: 0.05, tokens: { input: 3, output: 2, reasoning: 0, cache: { read: 0, write: 0 } },
      })
      await waitUntil(() => stored().autonomy.tokens === 5, 500)
      await h2.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Recovered error" } })
      await waitUntil(() => stored().status === "idle", 500)
      assert.deepEqual([stored().runs[0].id, stored().runs[0].status, stored().autonomy.tokens], [runID, "failed", 5])
    } finally {
      for (const peer of peers) await peer.dispose()
    }
  })
}

for (const rollback of [true, false]) {
  it(`keeps the pre-dispatch reservation while tree control defers a fresh opening (rollback: ${rollback})`, async () => {
    let time = Date.now(), target = "", pauseHolding = false, syncEntered = false
    let releaseSync!: () => void, releasePause!: () => void
    const syncGate = new Promise<void>(resolve => { releaseSync = resolve })
    const pauseGate = new Promise<void>(resolve => { releasePause = resolve })
    const now = () => ++time
    const { h, idle } = await setup({ now })
    const { create: createAutomation } = h.ctx.experimental.automation
    const { interrupt: sessionInterrupt } = h.ctx.session
    let armedPause = false
    Object.assign(h.ctx.experimental.automation, {
      create: (input: any) => Effect.promise(async () => {
        const res = await Effect.runPromise(createAutomation(input))
        if (!syncEntered) {
          syncEntered = true
          await syncGate
        }
        return res
      }),
    })
    Object.assign(h.ctx.session, {
      interrupt: (input: any) => armedPause && !pauseHolding
        ? Effect.tryPromise({
          try: async () => {
            pauseHolding = true
            await pauseGate
            if (rollback) throw new Error("interrupt refused")
            return await Effect.runPromise(sessionInterrupt(input))
          },
          catch: e => e as Error,
        })
        : sessionInterrupt(input),
    })
    try {
      const createPromise = h.callRpc("create", { title: "Defer", objective: "Verify", start: true, schedules: [calendarRule] })
      await waitUntil(() => syncEntered, 500)
      const doc = [...h.storageData.values()].find((d: any) => d?.title === "Defer") as any
      target = doc.id
      const { sessionID } = doc
      const runID = doc.runs[0].id
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === target) as any
      assert.equal(openingDispatch(runID), Infinity)
      // Queue tree control behind withLaunchLock so it acquires control before promptMission runs.
      armedPause = true
      const pausePromise = h.callRpc("control", { missionID: target, action: "pause", mode: "interrupt" }).catch(() => undefined)
      await setImmediate()
      releaseSync()
      await waitUntil(() => pauseHolding, 500)
      // Allow promptMission to hit duringControl -> deferForTree while pause holds the tree.
      await setImmediate()
      await setImmediate()
      assert.equal(openingDispatch(runID), Infinity)
      // Pre-opening activity while deferred must not be attributed to the unsent pass.
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      await h.emitSessionEvent("session.step.ended", {
        sessionID, cost: 0.1, tokens: { input: 4, output: 1, reasoning: 0, cache: { read: 0, write: 0 } },
      })
      await setImmediate()
      assert.equal(stored().autonomy.tokens, 0)
      assert.equal(h.prompts.filter(p => p.sessionID === sessionID).length, 0)
      releasePause()
      await pausePromise
      await createPromise
      await setImmediate()
      if (rollback) {
        assert.equal(stored().status, "running")
        assert.equal(h.prompts.filter(p => p.sessionID === sessionID).length, 1)
        assert.ok(Number.isFinite(openingDispatch(runID)), "deferred send replaced Infinity with finite dispatch time")
        await idle(sessionID)
        await waitUntil(() => stored().autonomy.turns === 1, 500)
      } else {
        assert.equal(stored().status, "paused")
        assert.equal(h.prompts.filter(p => p.sessionID === sessionID).length, 0)
        assert.equal(openingDispatch(runID), undefined)
      }
    } finally {
      releaseSync?.()
      releasePause?.()
      await h.dispose()
    }
  })
}

for (const marked of [false, true]) {
  it(`clears a finished coordinator opening timestamp in mixed history (marked: ${marked})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h } = await setup({ now })
    try {
      const { id, sessionID } = await h.callRpc("create", {
        title: "Mixed", objective: "Verify",
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }],
      })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const tick = await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      assert.equal(tick.outcome, "fired")
      const runID = stored().runs[0].id
      assert.ok(Number.isFinite(openingDispatch(runID)), "dispatch timestamp recorded")
      appendCompletedShell(stored(), marked, now())
      await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Mixed failure" } })
      await waitUntil(() => stored().status === "idle", 500)
      assert.equal(stored().runs[0].status, "failed")
      assert.equal(stored().runs[1].status, "completed")
      assert.equal(openingDispatch(runID), undefined)
    } finally { await h.dispose() }
  })
}

it("charges a child once against its root budget and pauses both", async () => {
  const { h, create, read } = await setup()
  try {
    const root = await h.callRpc("create", { title: "Budget", objective: "Check", tokenBudget: 100, start: true,
      schedules: [{ id: "s", enabled: true, name: "Job", kind: "mission", trigger: { type: "every", every: "1 hour" } }] })
    h.sessions.set("ses_adopted", { id: "ses_adopted", title: "Adopted", projectID: "prj_demo" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Child", objective: "Check", sessionID: "ses_adopted" })
    h.sessions.set("ses_worker", { id: "ses_worker", title: "Worker", projectID: root.projectID, parentID: root.sessionID })
    await h.callTool("mission_task", { action: "create", key: "t", status: "running", sessionID: "ses_worker" }, root.sessionID)
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: child.sessionID, system: [] }))
    await h.emitSessionEvent("session.step.ended", { sessionID: child.sessionID, cost: 0.1,
      tokens: { input: 80, output: 20, reasoning: 0, cache: { read: 0, write: 0 } } })
    await waitUntil(() => h.interruptedSessions.includes(child.sessionID))
    const result = await read(root.id)
    assert.equal(result.autonomy.tokens, 100)
    assert.equal(result.autonomy.phase, "budget")
    assert.ok(h.interruptedSessions.includes("ses_worker"))
    assert.equal(h.automations.size, 0)
    assert.equal((await read(child.id)).status, "paused")
  } finally { await h.dispose() }
})

it("detaching a child releases the wait, and inactivity pauses rather than stranding the coordinator", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const root = await create()
    const child = await create(root.id)
    await idle(root.sessionID)
    await h.callRpc("update", { missionID: child.id, parentID: null })
    assert.equal((await read(root.id)).autonomy.turns, 1)
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: root.sessionID, reason: "inactivity" })
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.autonomy?.phase === "interrupted"))
    assert.equal((await read(root.id)).status, "paused")
  } finally { await h.dispose() }
})

it("accounts for the reporting step after the pass closes without reopening it", async () => {
  const { h, read } = await setup()
  try {
    const m = await h.callRpc("create", { title: "Budget", objective: "Check", tokenBudget: 10 })
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: m.sessionID, system: [] }))
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID)
    await h.emitSessionEvent("session.step.ended", { sessionID: m.sessionID, cost: 0.1,
      tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.autonomy?.tokens === 10))
    const done = await read(m.id)
    assert.equal(done.status, "completed")
    assert.equal(done.autonomy.phase, "finished")
    assert.equal(done.autonomy.cost, 0.1)
  } finally { await h.dispose() }
})

it("restores a quota retry despite an earlier background wait but never restarts a user-paused Mission", async () => {
  const now = Date.now()
  const h = await createMockPluginHarness({ autonomous: true, now: () => now, skipStartupReconcile: true })
  const first = await h.callRpc("create", { title: "Quota", objective: "Check" })
  const second = await h.callRpc("create", { title: "Stopped", objective: "Check" })
  try {
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: first.sessionID, background: [{ sessionID: first.sessionID, kind: "shell" }] }))
    await h.emitSessionEvent("session.execution.failed", { sessionID: first.sessionID, error: { status: 429 } })
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: second.sessionID, reason: "user" })
    await waitUntil(() => h.rpcEvents.filter(e => (e.data as any).missionID === second.id).length > 1)
    assert.equal((await h.callRpc("document", { missionID: first.id })).mission.autonomy.phase, "quota")
  } finally { await h.dispose() }
  // Expire the deadline without moving this process's boot time past the background notice.
  for (const doc of h.storageData.values()) {
    if ((doc as any)?.id === first.id) (doc as any).autonomy.retryAt = now - 1
  }
  const restored = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => now })
  try {
    await waitUntil(() => restored.prompts.length > 0)
    assert.deepEqual(restored.prompts.map(p => p.sessionID), [first.sessionID])
    assert.equal((await restored.callRpc("document", { missionID: second.id })).mission.status, "paused")
  } finally { await restored.dispose() }
})

it("waits without polling across three levels and never wakes a stopped parent", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const root = await create()
    const middle = await create(root.id)
    const leaf = await create(middle.id)
    const waiting = await h.callTool("mission_report", { outcome: "progress", summary: "Delegated", waitForChildren: true }, root.sessionID)
    assert.equal(waiting.waitingForChildren, true)
    await idle(middle.sessionID)
    for (let i = 0; i < 60; i++) await idle(root.sessionID)
    assert.equal(h.prompts.length, 3)
    assert.equal((await read(root.id)).autonomy.phase, "children")
    await assert.rejects(h.callTool("mission_report", { outcome: "completed", summary: "early" }, root.sessionID))
    await h.callTool("mission_report", { outcome: "completed", summary: "done" }, leaf.sessionID)
    assert.equal(h.prompts.length, 4)
    assert.equal(h.prompts.at(-1)?.sessionID, middle.sessionID)
    await h.callTool("mission_report", { outcome: "completed", summary: "done" }, middle.sessionID)
    assert.equal(h.prompts.length, 5)
    assert.equal(h.prompts.at(-1)?.sessionID, root.sessionID)
    const second = await create(root.id)
    await idle(root.sessionID)
    await h.callRpc("control", { missionID: root.id, action: "stop" })
    await assert.rejects(h.callTool("mission_report", { outcome: "completed", summary: "late" }, second.sessionID))
    assert.equal(h.prompts.length, 6)
  } finally { await h.dispose() }
})

it("interrupting a waiting root pauses the independent child and grandchild too", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const root = await create()
    const child = await create(root.id)
    const leaf = await create(child.id)
    await idle(root.sessionID)
    await idle(child.sessionID)
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: root.sessionID, reason: "user" })
    await waitUntil(() => h.interruptedSessions.includes(leaf.sessionID))
    for (const m of [root, child, leaf]) assert.equal((await read(m.id)).status, "paused")
    assert.equal(h.prompts.length, 3)
  } finally { await h.dispose() }
})

for (const fault of ["none", "parent", "goal", "old idle"]) {
  it(`goal-order: an adopted one-shot publishes its paused pass before waking the parent (${fault})`, async () => {
    let now = 1_760_000_000_000, childKey = "", parentKey = "", failures = 0
    const sid = "ses_adopted"
    const { h, create, read } = await setup({
      now: () => now,
      failStorageGet: key => {
        if (fault !== "parent" || key !== parentKey || failures >= 2
          || (h.storageData.get(childKey) as any)?.goal?.status !== "paused") return false
        failures++
        return true
      },
      failGoalRead: id => {
        if (fault !== "goal" || id !== sid || !childKey || failures) return false
        failures++
        return true
      },
    })
    try {
      const p = await create()
      h.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
      const once = { ...calendarRule, trigger: { type: "at", at: "in 1 minute" } }
      const c = await h.callRpc("create", { parentID: p.id, title: "Native", objective: "Check", sessionID: sid, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      now += 60_000
      h.automations.delete(id)
      const pass = await h.callTool("codenomad_mission_tick", args, sid, id)
      assert.equal(pass.outcome, "fired")
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID)
      assert.equal(wait.waitingForChildren, true)
      const visible: string[][] = [], { synthetic } = h.ctx.session
      Object.assign(h.ctx.session, { synthetic: (input: Parameters<typeof synthetic>[0]) => {
        const child = h.storageData.get(childKey) as any, parent = h.storageData.get(parentKey) as any
        visible.push([input.sessionID, child.runs.at(-1).status, parent.nodes[0].status])
        return synthetic(input)
      } })
      const active = h.goals.get(sid)!, old = fault === "old idle"
      h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now + (old ? -1 : 1)) }
      now += 2
      const paused = { ...active, status: "paused" as const, reason: "No progress", updatedAt: now }
      childKey = [...h.storageData.keys()].find(k => k.endsWith(`/${c.id}`))!
      parentKey = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
      await h.emitGoalChanged(sid, paused)
      const saved = await read(c.id), run = saved.runs.at(-1)
      const status = old ? "running" : "failed"
      assert.deepEqual([run.id, run.status, run.summary, saved.launches], [pass.runID, status, old ? undefined : paused.reason, 1])
      assert.deepEqual(visible, [[p.sessionID, status, status]])
      assert.equal(failures, fault === "parent" ? 2 : fault === "goal" ? 1 : 0)
      await h.emitGoalChanged(sid, paused)
      assert.equal((await read(p.id)).autonomy.turns, 1)
      assert.equal(visible.length, 1)
      assert.equal(h.commands.filter(cmd => cmd.text === "clear").length, old ? 0 : 1)
      if (!old) await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, p.sessionID)
    } finally { await h.dispose() }
  })
}

for (const failures of [0, 1, 2]) {
  it(`publication: a native pause without a wait survives a failed goal snapshot read (${failures})`, async () => {
    let key = "", reads = 0
    const { h, create, read, idle } = await setup({
      failStorageGet: k => k === key && ++reads > 1 && reads <= 1 + failures,
    })
    try {
      const p = await create()
      const sid = "ses_adopted"
      h.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
      const child = await h.callRpc("create", { parentID: p.id, title: "Native", objective: "Check", sessionID: sid })
      await idle(p.sessionID)
      assert.equal((await read(p.id)).autonomy.phase, "children")
      assert.equal((await read(child.id)).goal.childWait, undefined)
      const commands = h.commands.length, prompts = h.prompts.length
      const goal = h.goals.get(sid)!
      const paused = { ...goal, status: "paused" as const, reason: "Paused by the user", updatedAt: goal.updatedAt + 1 }
      key = [...h.storageData.keys()].find(k => k.endsWith(`/${child.id}`))!
      await h.emitGoalChanged(sid, paused)
      key = ""
      assert.equal((await read(child.id)).goal.status, failures === 2 ? "active" : "paused")
      if (failures === 2) assert.equal(reads, 3)
      assert.equal(h.prompts.length, prompts + Number(failures < 2))
      await h.emitGoalChanged(sid, paused)
      assert.deepEqual(h.prompts.slice(prompts).map(p => p.sessionID), [p.sessionID])
      assert.equal(h.commands.length, commands)
    } finally { await h.dispose() }
  })
}

for (const level of ["root", "nested"]) for (const failures of [0, 1, 2]) {
  it(`publication: exhausted coordinator scans after a child leave a resumable parent (${level}, ${failures})`, async () => {
    let parentKey = "", childID = "", attempts = 0
    const { h, create, read, idle } = await setup({ failStorageScan: () => {
      if (!parentKey) return false
      const parent = h.storageData.get(parentKey) as MissionDocV3
      return parent.status === "running" && parent.nodes.some(n =>
        n.kind === "mission" && n.childMissionID === childID && n.status === "completed") && ++attempts <= failures
    } })
    try {
      const p = await create(level === "nested" ? (await create()).id : undefined)
      const child = await create(p.id)
      await idle(p.sessionID)
      assert.equal((await read(p.id)).autonomy.phase, "children")
      childID = child.id
      parentKey = [...h.storageData.keys()].find(key => key.endsWith(`/${p.id}`))!
      const prompts = h.prompts.length
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
      parentKey = ""
      const saved = await read(p.id)
      assert.equal(attempts, failures === 0 ? 1 : 2)
      assert.deepEqual([saved.status, saved.autonomy.phase, saved.autonomy.turns],
        failures === 2 ? ["paused", "blocked", 0] : ["running", "working", 1])
      assert.equal(h.prompts.length, prompts + Number(failures < 2))
      if (failures === 2) {
        // The asynchronous pause cascade still holds the subtree on return.
        await setImmediate()
        await h.callRpc("control", { missionID: p.id, action: "resume" })
        assert.equal(h.prompts.length, prompts + 1)
      }
      await h.emitToolSuccess(child.sessionID)
      await setImmediate()
      assert.deepEqual(h.prompts.slice(prompts).map(p => p.sessionID), [p.sessionID])
      const after = await read(p.id)
      assert.deepEqual([after.status, after.autonomy.phase, after.runs.at(-1).id], ["running", "working", p.runs.at(-1).id])
    } finally { await h.dispose() }
  })
}

it("a native child paused without a report releases its waiting parent", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const root = await create()
    h.sessions.set("ses_native", { id: "ses_native", title: "Native", projectID: "prj_demo" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Native", objective: "Check", sessionID: "ses_native" })
    await idle(root.sessionID)
    assert.equal((await read(root.id)).autonomy.phase, "children")
    await h.emitGoalChanged(child.sessionID, { ...h.goals.get(child.sessionID)!, status: "paused", reason: "Stopped by the user" })
    assert.equal((await read(root.id)).autonomy.turns, 1)
  } finally { await h.dispose() }
})

it("projection: startup releases a waiting parent when its adopted child was paused offline", async () => {
  const { h, create, read, idle } = await setup()
  const p = await create()
  const sid = "ses_offline"
  h.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
  const child = await h.callRpc("create", { parentID: p.id, title: "Native", objective: "Check", sessionID: sid })
  await idle(p.sessionID)
  assert.equal((await read(p.id)).autonomy.phase, "children")
  assert.equal((await read(child.id)).goal.childWait, undefined)
  await h.dispose()
  const active = h.goals.get(sid)!
  h.goals.set(sid, { ...active, status: "paused", reason: "Paused by the user", updatedAt: active.updatedAt + 1 })
  const next = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions, goals: h.goals })
  try {
    await waitUntil(() => next.prompts.length > 0, 600)
    assert.deepEqual(next.prompts.map(row => row.sessionID), [p.sessionID])
    assert.equal(next.commands.length, 0)
    assert.equal(next.goals.get(sid)?.status, "paused")
  } finally { await next.dispose() }
})

it("quiet children release a waiting parent without forwarding the report", async () => {
  const { h, create, read, idle } = await setup()
  try {
    const root = await create()
    const child = await h.callRpc("create", { parentID: root.id, title: "Quiet", objective: "Check", autoReport: false })
    for (let i = 0; i < 10; i++) await idle(root.sessionID)
    assert.equal(h.prompts.length, 2)
    await h.callTool("mission_report", { outcome: "completed", summary: "Private" }, child.sessionID)
    assert.equal((await read(root.id)).nodes[0].status, "completed")
    assert.equal((await read(root.id)).nodes[0].summary, undefined)
    assert.equal(h.prompts.length, 3)
    assert.equal(h.prompts.at(-1)?.sessionID, root.sessionID)
    assert.ok(!h.prompts.at(-1)?.text.includes("Private"))
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, root.sessionID)
    assert.equal((await read(root.id)).status, "completed")
  } finally { await h.dispose() }
})

it("a failed Automation registration never puts the parent into an indefinite wait", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, failAutomation: true })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    await h.callRpc("create", { parentID: root.id, title: "Periodic", objective: "Check", schedules: [
      { id: "s", enabled: true, name: "Job", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: root.sessionID, background: [] }))
    assert.equal(h.automations.size, 0)
    assert.equal((await h.callRpc("document", { missionID: root.id })).mission.autonomy.turns, 1)
  } finally { await h.dispose() }
})

it("a second Location recovers missed idle work but leaves an owned background job alone", async () => {
  const h = await createMockPluginHarness({ autonomous: true, now: Date.now, skipStartupReconcile: true })
  try {
    const first = await h.callRpc("create", { title: "Shell", objective: "Check" })
    const second = await h.callRpc("create", { title: "Idle", objective: "Check" })
    const sessionID = first.sessionID
    await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [{ kind: "shell", sessionID }] }))
    for (const s of h.sessions.values()) s.time = { idle: DateTime.makeUnsafe(Date.now() + 1) }
    const other = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions, now: Date.now })
    try {
      await waitUntil(() => other.prompts.length > 0)
      assert.deepEqual(other.prompts.map(p => p.sessionID), [second.sessionID])
      await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
      assert.equal(h.prompts.length, 3)
      assert.equal(h.prompts.at(-1)?.sessionID, sessionID)
    } finally { await other.dispose() }
  } finally { await h.dispose() }
})

it("keeps a scheduled pass open without a Goal until its report and resets the next pass", async () => {
  const { h, read, idle } = await setup()
  try {
    const root = await h.callRpc("create", { title: "Parent", objective: "Wait for scheduled result" })
    const m = await h.callRpc("create", { parentID: root.id, title: "Periodic", objective: "Check", schedules: [
      { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)
    for (let i = 0; i < 10; i++) await idle(root.sessionID)
    assert.equal((await read(root.id)).autonomy.phase, "children")
    assert.equal(h.automations.size, 1)
    assert.equal((await tick()).outcome, "fired")
    await idle(m.sessionID)
    assert.equal((await tick()).outcome, "skipped")
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID)
    assert.equal((await read(m.id)).status, "idle")
    assert.equal((await read(root.id)).autonomy.turns, 1)
    assert.equal((await tick()).outcome, "fired")
    assert.equal((await read(m.id)).autonomy.turns, 0)
    assert.equal(h.commands.length, 0)
  } finally { await h.dispose() }
})

it("a blocked coordinator interrupts its assigned workers", async () => {
  const { h, create, read } = await setup()
  try {
    const m = await create()
    h.sessions.set("ses_worker", { id: "ses_worker", title: "Worker", projectID: m.projectID, parentID: m.sessionID })
    await h.callTool("mission_task", { action: "create", key: "t", status: "running", sessionID: "ses_worker" }, m.sessionID)
    await h.callTool("mission_report", { outcome: "blocked", summary: "Need access" }, m.sessionID)
    assert.equal((await read(m.id)).status, "paused")
    assert.ok(h.interruptedSessions.includes("ses_worker"))
  } finally { await h.dispose() }
})

it("the owning Location can interrupt a pass started by another plugin instance before its first step", async () => {
  const { h, create, read } = await setup()
  const other = await createMockPluginHarness({ autonomous: true, storageData: h.storageData,
    skipStartupReconcile: true, now: () => Date.now() })
  try {
    const m = await create()
    await other.emitSessionEvent("session.execution.interrupted", { sessionID: m.sessionID, reason: "user" })
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.autonomy?.phase === "interrupted"))
    assert.equal((await read(m.id)).status, "paused")
  } finally { await other.dispose(); await h.dispose() }
})

for (const outcome of ["waiting", "unread"]) {
  it(`invariants: a one-shot without a launch preserves a completed dependency (${outcome})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now,
      runGit: async () => {
        if (outcome === "unread") throw new Error("offline")
        return "a".repeat(40)
      } })
    try {
      const brief = { title: "Work", objective: "Check" }
      const p = await h.callRpc("create", brief)
      const c = await h.callRpc("create", { ...brief, parentID: p.id, start: true, schedules: [
        { ...calendarRule, trigger: { type: "at", at: "in 1 minute" }, conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] },
      ] })
      const read = async () => (await h.callRpc("document", { missionID: p.id })).mission
      const key = (await read()).nodes[0].key
      await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [key] }, p.sessionID)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
      const before = await read()
      assert.deepEqual(before.nodes.map((n: { status: string }) => n.status), ["completed", "ready"])
      now += 60_000
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: c.id, scheduleID: calendarRule.id }, c.sessionID)
      assert.equal((await tick()).outcome, outcome)
      assert.equal((await tick()).reason, "already-consumed")
      const after = await read()
      assert.deepEqual(after.nodes, before.nodes)
      assert.equal(after.autonomy.turns, 1)
      assert.equal((await h.callRpc("document", { missionID: c.id })).mission.launches, 1)
    } finally { await h.dispose() }
  })
}

for (const failure of ["first read", "update read", "none"]) {
  it(`invariants: a committed autonomous interruption releases its waiting Goal parent once (${failure})`, async () => {
    let parentKey = "", childKey = "", reads = 0, injected = false
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
      failStorageGet: key => {
        if (key !== parentKey || (h.storageData.get(childKey) as any)?.status !== "paused") return false
        reads++
        if (reads !== (failure === "first read" ? 1 : failure === "update read" ? 2 : 0)) return false
        injected = true
        return true
      } })
    try {
      const sid = "ses_adopted"
      const brief = { title: "Work", objective: "Check" }
      h.sessions.set(sid, { id: sid, title: "Parent", projectID: "prj_demo" })
      const p = await h.callRpc("create", { ...brief, sessionID: sid })
      const c = await h.callRpc("create", { ...brief, parentID: p.id })
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
      assert.equal(wait.waitingForChildren, true)
      parentKey = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
      childKey = [...h.storageData.keys()].find(k => k.endsWith(`/${c.id}`))!
      await h.emitUserInterrupt(c.sessionID)
      const resumes = () => h.commands.filter(cmd => cmd.sessionID === sid && cmd.text === "resume").length
      await waitUntil(() => resumes() === 1, 650)
      await h.emitUserInterrupt(c.sessionID)
      await setImmediate()
      assert.equal((h.storageData.get(childKey) as any).autonomy.phase, "interrupted")
      assert.equal((h.storageData.get(parentKey) as any).nodes[0].status, "blocked")
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.equal(injected, failure !== "none")
      assert.equal(resumes(), 1)
    } finally { await h.dispose() }
  })
}

it("a baseline-only one-shot tick releases the waiting parent", async () => {
  let now = Date.parse("2030-01-01T00:00:00Z") - 1
  const h = await createMockPluginHarness({ autonomous: true, now: () => now, skipStartupReconcile: true, runGit: async () => "a".repeat(40) })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    const child = await h.callRpc("create", { parentID: root.id, title: "Once", objective: "Check", schedules: [
      { id: "once", enabled: true, name: "Once", kind: "mission", trigger: { type: "at", at: "2030-01-01T00:00:00Z" },
        conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] },
    ] })
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: root.sessionID, background: [] }))
    const fire = () => h.callTool("codenomad_mission_tick", { missionID: child.id, scheduleID: "once" }, child.sessionID)
    assert.equal((await fire()).reason, "not-due")
    now++
    const tick = await fire()
    assert.equal(tick.outcome, "waiting")
    const result = (await h.callRpc("document", { missionID: root.id })).mission
    assert.equal(result.nodes[0].status, "failed")
    assert.equal(result.autonomy.turns, 1)
  } finally { await h.dispose() }
})

it("failed one-shot delivery wakes the parent and a rejected resume keeps its subtree paused", async () => {
  let refuse = false
  let now = Date.parse("2030-01-01T00:00:00Z") - 1
  const h = await createMockPluginHarness({ autonomous: true, now: () => now, skipStartupReconcile: true, failPrompt: () => refuse })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    const child = await h.callRpc("create", { parentID: root.id, title: "One shot", objective: "Check", schedules: [
      { id: "once", enabled: true, name: "Once", kind: "mission", trigger: { type: "at", at: "2030-01-01T00:00:00Z" } },
    ] })
    await Effect.runPromise(h.idleHooks[0]!({ sessionID: root.sessionID, background: [] }))
    refuse = true
    const fire = () => h.callTool("codenomad_mission_tick", { missionID: child.id, scheduleID: "once" }, child.sessionID)
    assert.equal((await fire()).reason, "not-due")
    now++
    const tick = await fire()
    assert.equal(tick.outcome, "failed")
    const after = (await h.callRpc("document", { missionID: root.id })).mission
    assert.equal(after.nodes[0].status, "failed")
    assert.equal(after.autonomy.turns, 1)
    refuse = false
    const other = await h.callRpc("create", { parentID: root.id, title: "Other", objective: "Check" })
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: other.sessionID, reason: "user" })
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.id === root.id && (d as any).nodes[1]?.status === "blocked"))
    await h.callRpc("control", { missionID: root.id, action: "pause" })
    refuse = true
    await assert.rejects(h.callRpc("control", { missionID: root.id, action: "resume" }))
    assert.equal((await h.callRpc("document", { missionID: child.id })).mission.status, "paused")
    assert.equal((await h.callRpc("document", { missionID: other.id })).mission.status, "paused")
  } finally { await h.dispose() }
})

for (const refusal of ["goal", "recognized goal", "profile", "prompt", "none"]) {
  it(`resumes a pending opening before its paused descendants (${refusal})`, async () => {
    let entered = false, hold = false, reject = false
    const { h, read } = await setup({ failPrompt: () => {
      if (hold) { entered = true; return "hang" }
      return reject
    } })
    try {
      const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
      const root = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule],
        profiles: { coordinator: { agent: "plan" } } })
      const child = await h.callRpc("create", { title: "Child", objective: "Verify", parentID: root.id, start: true, schedules: [calendarRule] })
      const control = (action: string) => h.callRpc("control", { missionID: root.id, action })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === root.id) as any
      hold = true
      const ticking = h.callTool("codenomad_mission_tick", { missionID: root.id, scheduleID: rule.id }, root.sessionID)
      await waitUntil(() => entered)
      await control("pause")
      await ticking
      hold = false
      const before = await read(child.id)
      const receipt = stored().pendingInstruction
      assert.equal(before.status, "paused")
      assert.ok(receipt)
      assert.equal(h.automations.size, 0)
      const offset = h.prompts.length
      const manual = { id: "independent", objective: "Manual", status: "active" as const, updatedAt: Date.now(), boot: "manual", rounds: 0, maxRounds: 10 }
      h.sessions.get(root.sessionID)!.agent = "build"
      if (refusal.endsWith("goal")) h.goals.set(root.sessionID, manual)
      const { context } = h.ctx.session
      if (refusal === "recognized goal") Object.assign(h.ctx.session, { context: () => Effect.succeed([{ id: receipt.messageID, type: "user" }]) })
      if (refusal === "profile") Object.assign(h.ctx.session, { switchAgent: () => Effect.fail(new Error("refused")) })
      reject = refusal === "prompt"
      if (refusal !== "none") {
        await assert.rejects(control("resume"), { data: { code: "conflict" } })
        assert.deepEqual(await read(child.id), before)
        assert.equal(h.prompts.length, offset)
        assert.equal([...h.automations.values()].some(a => a.sessionID === child.sessionID), false)
        if (!refusal.endsWith("goal")) {
          assert.equal(stored().runs[0].status, "failed")
          return
        }
        assert.deepEqual(h.goals.get(root.sessionID), manual)
        assert.deepEqual(stored().pendingInstruction, receipt)
        assert.equal(h.sessions.get(root.sessionID)!.agent, "build")
        assert.equal(stored().status, "paused")
        assert.equal(h.automations.size, 0)
        h.goals.delete(root.sessionID)
        if (refusal === "recognized goal") {
          await control("resume")
          assert.deepEqual(h.prompts.slice(offset).map(p => p.sessionID), [child.sessionID])
          assert.equal(stored().pendingInstruction, undefined)
          assert.equal((await read(child.id)).status, "running")
          return
        }
        Object.assign(h.ctx.session, { context })
      }
      await control("resume")
      assert.deepEqual(h.prompts.slice(offset).map(p => p.sessionID), [root.sessionID, child.sessionID])
      assert.equal(h.prompts[offset].text, rule.prompt)
      assert.equal(stored().pendingInstruction, undefined)
      assert.equal((await read(child.id)).status, "running")
      assert.equal(h.automations.size, 2)
    } finally { await h.dispose() }
  })
}

for (const stage of ["before opening", "after agent switch"]) for (const previousFailure of [false, true]) {
  it(`protects an independent Goal on the next scheduled opening (${stage}, previous failure: ${previousFailure})`, async () => {
    const { h } = await setup({ now: Date.now })
    try {
      const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule],
        profiles: { coordinator: { agent: "plan", model: { providerID: "demo", id: "work" } } } })
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      if (previousFailure) {
        await tick()
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Rejected" } })
        await waitUntil(() => stored().status === "idle")
      }
      const before = h.prompts.length
      const registration = stored().schedules[0].automationID
      const manual = { id: "independent", objective: "Manual", status: "active" as const, updatedAt: Date.now(), boot: "manual", rounds: 0, maxRounds: 10 }
      const session = h.sessions.get(sessionID)!
      session.agent = "build"
      session.model = { providerID: "demo", id: "other" }
      const { switchAgent } = h.ctx.session
      if (stage === "before opening") h.goals.set(sessionID, manual)
      else Object.assign(h.ctx.session, { switchAgent: (input: Parameters<typeof switchAgent>[0]) =>
        switchAgent(input).pipe(Effect.tap(() => Effect.sync(() => { h.goals.set(sessionID, manual) }))) })
      const result = await tick()
      assert.equal(h.prompts.length, before)
      if (stage === "before opening") assert.equal(session.agent, "build")
      assert.equal(session.model.id, "other")
      assert.deepEqual(h.goals.get(sessionID), manual)
      assert.equal(h.commands.length, 0)
      assert.equal(h.interruptedSessions.length, 0)
      assert.deepEqual([result.outcome, result.reason], ["failed", "not-delivered"])
      assert.equal(stored().runs.at(-1).id, result.runID)
      assert.equal(stored().runs.at(-1).status, "failed")
      assert.equal(stored().schedules[0].lastOutcome, "failed")
      assert.equal(stored().status, "idle")
      assert.equal(stored().pendingInstruction, undefined)
      assert.deepEqual([...h.automations.keys()], [registration])
      Object.assign(h.ctx.session, { switchAgent })
      h.goals.delete(sessionID)
      assert.equal((await tick()).outcome, "fired")
      assert.deepEqual(h.prompts.slice(before).map(p => p.text), [rule.prompt])
      assert.equal(stored().runs.length, before + 2)
      assert.equal(stored().runs.at(-1).status, "running")
      assert.equal(session.model.id, "work")
    } finally { await h.dispose() }
  })
}

for (const deferred of [false, true]) {
  it(`consumes only the one-shot blocked by a manual Goal (deferred: ${deferred})`, async () => {
    let now = Date.now()
    const { h } = await setup({ now: () => now })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Verify", schedules: [calendarRule] })
      const once = { ...calendarRule, id: "once", kind: "prompt", prompt: "Check now", trigger: { type: "at", at: "in 1 minute" } }
      const child = await h.callRpc("create", { title: "Child", objective: "Verify", parentID: parent.id,
        schedules: [once, calendarRule], profiles: { coordinator: { agent: "plan" } } })
      const sid = child.sessionID
      const [first, daily] = child.schedules
      const args = tickArgs(h, first.automationID)
      const tick = () => h.callTool("codenomad_mission_tick", args, sid, first.automationID)
      const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: parent.id, scheduleEnabled })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === child.id) as any
      if (deferred) await edit(false)
      now += 60_000
      h.automations.delete(first.automationID)
      if (deferred) assert.equal((await tick()).reason, "calendar-suspended")
      h.sessions.get(sid)!.agent = "build"
      const manual = { id: "independent", objective: "Manual", status: "active" as const, updatedAt: now, boot: "manual", rounds: 0, maxRounds: 10 }
      h.goals.set(sid, manual)
      if (deferred) await edit(true)
      else assert.equal((await tick()).outcome, "failed")
      await waitUntil(() => stored().runs[0]?.status === "failed" || stored().status === "paused", 600)
      assert.equal(stored().runs[0].status, "failed")
      assert.equal(stored().status, "idle")
      assert.equal(stored().pendingInstruction, undefined)
      assert.equal(stored().deferredTicks, undefined)
      assert.equal(h.sessions.get(sid)!.agent, "build")
      assert.deepEqual(h.goals.get(sid), manual)
      assert.equal(h.prompts.length, 0)
      assert.equal((await tick()).reason, "already-consumed")
      assert.ok(h.automations.has(daily.automationID))
      h.goals.delete(sid)
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, daily.automationID), sid, daily.automationID)).outcome, "fired")
      assert.deepEqual(h.prompts.map(p => p.sessionID), [sid])
    } finally { await h.dispose() }
  })
}

it("a stalled scheduled pass fails the run, keeps schedules active, notifies its parent and runs the next tick", async () => {
  const { h, read, idle } = await setup()
  try {
    const root = await h.callRpc("create", { title: "Parent", objective: "Watch scheduled child" })
    const m = await h.callRpc("create", { parentID: root.id, title: "Periodic", objective: "Check", schedules: [
      { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)
    await idle(root.sessionID)
    assert.equal((await read(root.id)).autonomy.phase, "children")
    assert.equal((await tick()).outcome, "fired")
    h.sessions.set("ses_worker", { id: "ses_worker", title: "Worker", projectID: m.projectID, parentID: m.sessionID })
    h.sessions.set("ses_foreign", { id: "ses_foreign", title: "Other", projectID: m.projectID, parentID: root.sessionID })
    await h.callTool("mission_task", { action: "create", key: "w", status: "running", sessionID: "ses_worker" }, m.sessionID)
    await h.callTool("mission_task", { action: "create", key: "other", status: "running", sessionID: "ses_foreign" }, m.sessionID)
    for (let i = 0; i < 6; i++) await idle(m.sessionID)
    const afterStall = await read(m.id)
    assert.equal(afterStall.status, "idle")
    assert.equal(afterStall.autonomy.phase, "stalled")
    assert.equal(afterStall.runs.at(-1).status, "failed")
    assert.ok(afterStall.runs.at(-1).endedAt)
    assert.ok(afterStall.runs.at(-1).summary)
    assert.equal(h.automations.size, 1)
    assert.ok(h.interruptedSessions.includes("ses_worker"))
    assert.ok(!h.interruptedSessions.includes("ses_foreign"))
    assert.equal(afterStall.nodes[0].status, "cancelled")
    const parentAfter = await read(root.id)
    assert.equal(parentAfter.nodes[0].status, "failed")
    assert.equal(parentAfter.autonomy.turns, 1)
    assert.equal((await tick()).outcome, "fired")
    const nextPass = await read(m.id)
    assert.equal(nextPass.status, "running")
    assert.equal(nextPass.autonomy.stalls, 0)
    assert.equal(nextPass.autonomy.turns, 0)
    assert.equal(nextPass.runs.length, 2)
    await h.callTool("mission_report", { outcome: "completed", summary: "Pass 2 ok" }, m.sessionID)
    assert.equal((await read(m.id)).status, "idle")
    assert.equal((await read(m.id)).runs.at(-1).status, "completed")
  } finally { await h.dispose() }
})

for (const goal of [false, true]) for (const end of ["provider", "stall", "report", "clear", "complete", ...goal ? [] : ["quiet", "other child"]]) {
  it(`publishes the second scheduled result before waking its parent (Goal: ${goal}, ${end})`, async () => {
    let time = Date.now()
    const { h, create, read, idle } = await setup({ now: () => ++time })
    try {
      const adopt = (id: string) => {
        h.sessions.set(id, { id, title: id, projectID: "prj_demo" })
        return id
      }
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check", sessionID: goal ? adopt("ses_parent") : undefined })
      const sid = parent.sessionID
      const empty = end === "clear" || end === "complete"
      const { id, sessionID } = await h.callRpc("create", { parentID: parent.id, title: "Periodic", objective: "Verify",
        sessionID: empty ? adopt("ses_child") : undefined, schedules: [calendarRule], autoReport: end !== "quiet" })
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const report = (summary: string) => h.callTool("mission_report", { outcome: "completed", summary }, sessionID)
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === parent.id) as any
      const link = () => stored().nodes.find((n: any) => n.childMissionID === id)
      const wait = () => h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
      await tick()
      await report("Previous: passed")
      assert.equal(link().summary, end === "quiet" ? undefined : "Previous: passed")
      if (end === "other child") {
        const other = await create(parent.id)
        await wait()
        assert.deepEqual(stored().autonomy.waiting, [other.id])
      }
      assert.equal((await tick()).outcome, "fired")
      if (end !== "other child") {
        if (end === "stall" && !goal) await idle(sid)
        else await wait()
        if (goal) assert.equal(h.goals.get(sid)?.status, "paused")
        else assert.deepEqual(stored().autonomy.waiting, [id])
      }
      const wakes: unknown[] = []
      const { synthetic, command } = h.ctx.session
      const observe = () => wakes.push([link().status, link().summary])
      Object.assign(h.ctx.session, {
        synthetic: (input: Parameters<typeof synthetic>[0]) => {
          if (input.sessionID === sid) observe()
          return synthetic(input)
        },
        command: (input: Parameters<typeof command>[0]) => {
          if (input.sessionID === sid && input.text === "resume") observe()
          return command(input)
        },
      })
      if (end === "report") await report("Currently passed")
      else if (end === "stall") for (let i = 0; i < 6; i++) await idle(sessionID)
      else if (empty) {
        h.goals.set(sessionID, end === "clear" ? null : { ...h.goals.get(sessionID)!, status: "complete" })
        await idle(sessionID)
      } else {
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Currently rejected" } })
      }
      await waitUntil(() => end === "other child" ? link().status === "failed" : wakes.length > 0)
      await h.emitToolSuccess(sessionID)
      await setImmediate()
      const child = await read(id)
      const status = empty || end === "report" ? "completed" : "failed"
      const summary = empty ? undefined : end === "report" ? "Currently passed"
        : end === "stall" ? "Stopped after five turns without task progress" : "Currently rejected"
      assert.equal(child.status, "idle")
      assert.deepEqual(child.runs.map((r: any) => [r.status, r.summary]), [["completed", "Previous: passed"], [status, summary]])
      if (end === "other child") {
        assert.deepEqual(wakes, [])
        assert.equal(stored().autonomy.phase, "children")
        assert.notEqual(link().summary, summary)
        return
      }
      const expected = [status, end === "quiet" ? undefined : summary]
      assert.deepEqual(wakes, [expected])
      assert.deepEqual([link().status, link().summary], expected)
      if (goal) assert.equal(h.goals.get(sid)?.status, "active")
      else assert.equal(stored().autonomy.turns, 1)
    } finally { await h.dispose() }
  })
}

it("provider errors, exhausted quota retries, inactivity and undelivered continuations fail scheduled passes without pausing future launches", async () => {
  let refuseSynthetic = false
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, failSynthetic: () => refuseSynthetic })
  const read = async (id: string) => (await h.callRpc("document", { missionID: id })).mission
  const idle = (sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
  try {
    const m = await h.callRpc("create", { title: "Periodic", objective: "Check", schedules: [
      { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    // 1. Provider rejection (non-429)
    assert.equal((await tick()).outcome, "fired")
    await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 400, type: "invalid_request_error", message: "Bad prompt" } })
    await waitUntil(() => stored()?.status === "idle")
    let doc = await read(m.id)
    assert.equal(doc.autonomy.phase, "error")
    assert.equal(doc.runs.at(-1).status, "failed")
    assert.equal(doc.runs.at(-1).summary, "Bad prompt")
    assert.equal(h.automations.size, 1)
    // 2. Exhausted quota retries (attempts === 3)
    assert.equal((await tick()).outcome, "fired")
    stored().autonomy.attempts = 3
    await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 429, type: "provider.quota", message: "Quota full" } })
    await waitUntil(() => stored()?.status === "idle")
    doc = await read(m.id)
    assert.equal(doc.runs.length, 2)
    assert.equal(doc.runs.at(-1).status, "failed")
    assert.equal(doc.runs.at(-1).summary, "Quota full")
    assert.equal(h.automations.size, 1)
    // 3. Inactivity timeout
    assert.equal((await tick()).outcome, "fired")
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: m.sessionID, reason: "inactivity" })
    await waitUntil(() => stored()?.status === "idle")
    doc = await read(m.id)
    assert.equal(doc.runs.length, 3)
    assert.equal(doc.runs.at(-1).status, "failed")
    assert.equal(h.automations.size, 1)
    // 4. Synthetic continuation delivery failure
    assert.equal((await tick()).outcome, "fired")
    refuseSynthetic = true
    await idle(m.sessionID)
    refuseSynthetic = false
    doc = await read(m.id)
    assert.equal(doc.status, "idle")
    assert.equal(doc.autonomy.phase, "error")
    assert.equal(doc.runs.length, 4)
    assert.equal(doc.runs.at(-1).status, "failed")
    assert.equal(h.automations.size, 1)
    // 5. Explicit user interruption still pauses the scheduled Mission and removes its Automation
    assert.equal((await tick()).outcome, "fired")
    await h.emitSessionEvent("session.execution.interrupted", { sessionID: m.sessionID, reason: "user" })
    await waitUntil(() => stored()?.status === "paused")
    doc = await read(m.id)
    assert.equal(doc.autonomy.phase, "interrupted")
    assert.equal(doc.runs.at(-1).status, "running")
    assert.equal(h.automations.size, 0)
  } finally { await h.dispose() }
})

it("a scheduled pass whose last schedule was disabled mid-run finishes failed rather than paused", async () => {
  const { h, read, idle } = await setup()
  try {
    const m = await h.callRpc("create", { title: "Disabled mid-run", objective: "Check", schedules: [
      { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)
    assert.equal((await tick()).outcome, "fired")
    await h.callRpc("update", { missionID: m.id, schedules: [
      { id: "check", enabled: false, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    for (let i = 0; i < 6; i++) await idle(m.sessionID)
    const after = await read(m.id)
    assert.equal(after.status, "failed")
    assert.equal(after.autonomy.phase, "stalled")
    assert.equal(after.runs.at(-1).status, "failed")
    assert.equal(h.automations.size, 0)
  } finally { await h.dispose() }
})

it("a manual Goal fails only the current scheduled opening and leaves the next tick available", async () => {
  const { h, read } = await setup()
  try {
    const { id, sessionID } = await h.callRpc("create", { title: "Periodic", objective: "Check", schedules: [calendarRule] })
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
    h.goals.set(sessionID, {
      id: "independent", objective: "Manual", status: "active", updatedAt: Date.now(), boot: "manual", rounds: 0, maxRounds: 10,
    })
    const result = await tick()
    assert.deepEqual([result.outcome, result.reason], ["failed", "not-delivered"])
    const saved = await read(id)
    assert.deepEqual([saved.status, saved.schedules[0].lastOutcome, saved.pendingInstruction], ["idle", "failed", undefined])
    assert.equal(h.prompts.length, 0)
    h.goals.delete(sessionID)
    assert.equal((await tick()).outcome, "fired")
    assert.equal(h.prompts.length, 1)
  } finally { await h.dispose() }
})

it("disposing the plugin mid-wake or mid-launch leaves a running scheduled pass intact for recovery", async () => {
  for (const stage of ["goal", "synthetic", "launch goal", "launch", "accepted"] as const) {
    let entered = false
    let deliveredMessageID: string | undefined
    const opening = stage === "launch goal" || stage === "launch" || stage === "accepted"
    let hangGoalRead = stage === "launch goal"
    let now = Date.now()
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => now,
      failGoalRead: () => {
        if (!hangGoalRead) return false
        entered = true
        return "hang"
      },
      failSynthetic: stage === "synthetic" ? () => { entered = true; return "hang" } : undefined,
      failPrompt: stage === "launch" ? () => { entered = true; return "hang" } : undefined,
    })
    try {
      const m = await h.callRpc("create", { title: `Abort ${stage}`, objective: "Check", schedules: [
        opening
          ? { id: "check", enabled: true, name: "Check", kind: "prompt", prompt: "Check staging logs", trigger: { type: "every", every: "1 hour" } }
          : { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
      ] })
      if (opening) {
        if (stage === "accepted") {
          const { prompt } = h.ctx.session
          Object.assign(h.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
            prompt(input).pipe(Effect.tap(() => Effect.sync(() => { deliveredMessageID = input.id; entered = true })), Effect.andThen(Effect.never)) })
        }
        const ticking = h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)
        await waitUntil(() => entered)
        await h.dispose()
        await ticking
        const stored = [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
        assert.equal(stored.status, "running")
        assert.equal(stored.autonomy.phase, "working")
        assert.equal(stored.pendingInstruction.text, "Check staging logs")
        assert.equal(stored.pendingInstruction.runID, stored.runs.at(-1).id)
        if (stage === "accepted") assert.equal(stored.pendingInstruction.messageID, deliveredMessageID)
        assert.equal(stored.runs.at(-1).status, "running")
        assert.equal(stored.schedules[0].lastOutcome, "fired")
      } else {
        assert.equal((await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "check" }, m.sessionID)).outcome, "fired")
        now += 10
        h.sessions.get(m.sessionID)!.time = { idle: DateTime.makeUnsafe(now) }
        now += 10
        hangGoalRead = stage === "goal"
        const waking = Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
        await waitUntil(() => entered)
        await h.dispose()
        await waking
        const stored = [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
        assert.equal(stored.status, "running", `stage=${stage}`)
        assert.equal(stored.autonomy.phase, "working", `stage=${stage}`)
        assert.equal(stored.autonomy.turns, 0, `stage=${stage}`)
        assert.equal(stored.runs.at(-1).status, "running", `stage=${stage}`)
      }
      // An in-process Location reload must recover the interrupted launch/wake once without stranding.
      const replacement = await createMockPluginHarness({
        autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => now, deliveredMessageID,
      })
      try {
        await waitUntil(() => opening
          ? [...h.storageData.values()].some(d => (d as any)?.id === m.id && !(d as any).pendingInstruction)
          : replacement.prompts.length === 1)
        const recovered = (await replacement.callRpc("document", { missionID: m.id })).mission
        if (opening) {
          assert.deepEqual([...h.prompts, ...replacement.prompts].map(p => p.text), ["Check staging logs"])
          assert.equal(recovered.autonomy.turns, 0)
          assert.equal(recovered.runs.length, 1)
        } else {
          assert.equal(recovered.autonomy.turns, 1, `stage=${stage}`)
        }
        assert.equal(recovered.autonomy.stalls, 0, `stage=${stage}`)
      } finally { await replacement.dispose() }
    } finally { await h.dispose() }
  }
})

for (const mode of ["refused", "refused then write failed", "superseded", "already idle", "still busy", "failed", "interrupted",
  "early idle", "late publication", "early failure", "previous failure", "idle after acknowledgement"]) {
  it(`reconciles an interrupted opening on the first reload (${mode})`, async () => {
    let now = Date.now(), entered = false, attempts = 0, writes = 0
    const { h } = await setup({ now: () => now, failPrompt: () => { entered = true; return "hang" } })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const m = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
    const args = { missionID: m.id, scheduleID: rule.id }
    const ticking = h.callTool("codenomad_mission_tick", args, m.sessionID)
    try { await waitUntil(() => entered) } finally { await h.dispose() }
    const { runID } = await ticking
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    const receipt = stored().pendingInstruction
    assert.equal(receipt.runID, runID)
    const abnormal = mode === "failed" || mode === "interrupted"
    const requeued = ["early idle", "late publication", "early failure", "previous failure", "idle after acknowledgement"].includes(mode)
    const accepted = mode === "already idle" || mode === "still busy" || abnormal
    const busy = DateTime.makeUnsafe(++now)
    const session = h.sessions.get(m.sessionID)!
    if (accepted) session.time = mode === "still busy" ? { busy } : { busy, idle: DateTime.makeUnsafe(++now) }
    if (abnormal) session.outcome = mode
    if (mode === "previous failure") {
      session.time = { busy, idle: DateTime.makeUnsafe(++now) }
      session.outcome = "failed"
    }
    now++
    const next = await createMockPluginHarness({
      autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => now,
      deliveredMessageID: accepted ? receipt.messageID : undefined,
      failStorageSet: key => mode === "refused then write failed" && attempts > 0 && key.endsWith(`/${m.id}`) && ++writes === 1,
      failPrompt: () => {
        if (mode === "superseded") stored().pendingInstruction = { ...receipt, messageID: "msg_successor" }
        return ++attempts === 1 && !requeued
      },
    })
    try {
      if (requeued && mode !== "previous failure") {
        const { prompt } = next.ctx.session
        Object.assign(next.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
          prompt(input).pipe(Effect.tap(() => Effect.promise(async () => {
            session.time = { busy: DateTime.makeUnsafe(++now) }
            if (mode === "idle after acknowledgement") return
            await Effect.runPromise(next.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
            if (mode === "early failure") session.outcome = "failed"
            const publish = () => { session.time!.idle = DateTime.makeUnsafe(++now) }
            if (mode === "late publication") setTimeout(publish, 50)
            else publish()
          }))) })
      }
      await waitUntil(() => accepted ? !stored().pendingInstruction : attempts > 0)
      if (mode === "superseded") {
        await setImmediate()
        assert.equal(stored().pendingInstruction.messageID, "msg_successor")
        assert.equal(stored().runs[0].status, "running")
        assert.equal(attempts, 1)
        return
      }
      if (mode === "previous failure") {
        await setImmediate()
        assert.equal(stored().status, "running")
        assert.equal(stored().autonomy.turns, 0)
        assert.equal(next.prompts.length, 1)
      } else if (mode === "early failure") {
        await waitUntil(() => stored().status === "idle", 600)
        assert.equal(stored().runs[0].status, "failed")
        assert.equal(next.prompts.length, 1)
      } else if (abnormal) {
        await waitUntil(() => stored().status !== "running" || next.prompts.length > 0, 600)
        assert.equal(next.prompts.length, 0)
        assert.equal(stored().status, mode === "failed" ? "idle" : "paused")
        assert.equal(stored().runs[0].status, mode === "failed" ? "failed" : "running")
        assert.equal(next.automations.size, mode === "failed" ? 1 : 0)
      } else if (requeued) {
        if (mode === "idle after acknowledgement") {
          await Effect.runPromise(next.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
          session.time!.idle = DateTime.makeUnsafe(++now)
          await next.emitSessionIdle(m.sessionID)
          await new Promise(resolve => setTimeout(resolve, 70))
          assert.equal(stored().autonomy.turns, 1)
        }
        await waitUntil(() => stored().autonomy.turns === 1, 600)
        assert.equal(attempts, 1)
        assert.equal(next.prompts.length, 2)
        assert.equal(next.prompts[0].text, rule.prompt)
        assert.notEqual(next.prompts[1].text, rule.prompt)
      } else if (mode.startsWith("refused")) {
        const tick = await next.callTool("codenomad_mission_tick", args, m.sessionID)
        assert.equal(tick.outcome, "fired")
        if (mode === "refused then write failed") assert.ok(writes >= 2)
        assert.deepEqual(stored().runs.map((r: any) => [r.id, r.status]), [[runID, "failed"], [tick.runID, "running"]])
        assert.equal(attempts, 2)
        assert.deepEqual(next.prompts.map(p => p.text), [rule.prompt])
      } else {
        if (mode === "already idle") await waitUntil(() => stored().autonomy.turns === 1, 600)
        await setImmediate()
        assert.equal(attempts, 0)
        assert.equal(next.prompts.length, mode === "already idle" ? 1 : 0)
        assert.equal(stored().autonomy.turns, next.prompts.length)
        assert.equal(stored().runs[0].id, runID)
        assert.equal(stored().runs.length, 1)
      }
      assert.equal(stored().pendingInstruction, undefined)
    } finally { await next.dispose() }
  })
}

async function holdAccounting(h: Awaited<ReturnType<typeof createMockPluginHarness>>) {
  const other = await h.callRpc("create", { title: "Other", objective: "Check" })
  const { get } = h.ctx.session
  let release!: () => void, held = false
  const gate = new Promise<void>(resolve => { release = resolve })
  Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
    if (i.sessionID !== other.sessionID || held) return get(i)
    held = true
    return Effect.promise(() => gate).pipe(Effect.andThen(get(i)))
  } })
  const charge = (sessionID: string, input = 8) => h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
    tokens: { input, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
  await Effect.runPromise(h.contextHooks[0]!({ sessionID: other.sessionID, system: [] }))
  await waitUntil(() => held)
  await charge(other.sessionID)
  return { release, charge, drain: async () => {
    await charge(other.sessionID)
    release()
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.id === other.id && (d as any).autonomy.tokens === 20))
    await setImmediate()
  } }
}

for (const turns of [0, 1]) for (const stage of ["same", "replacement", "failed", "interrupted", "success", "budget", "foreign", "during admission"]) {
  it(`rechecks the ordinary idle execution after accounting (${turns}, ${stage})`, async () => {
    let time = Date.now(), admitting = false
    const now = () => ++time
    const { h, idle, read } = await setup({ now, beforeGoalRead: async sid => {
      if (!admitting || sid !== sessionID) return
      admitting = false
      await queue.charge(sessionID)
      await setImmediate()
    } })
    const queue = await holdAccounting(h)
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify",
      schedules: [calendarRule], tokenBudget: stage === "budget" ? 10 : 100 })
    try {
      const { runID } = await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const session = h.sessions.get(sessionID)!
      session.time = { busy: DateTime.makeUnsafe(now()) }
      if (turns) await idle(sessionID)
      const sends = () => h.prompts.filter(p => p.sessionID === sessionID).length
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      admitting = stage === "during admission"
      if (!admitting) await queue.charge(sessionID)
      await setImmediate()
      await idle(sessionID)
      assert.equal(sends(), turns + 1)
      if (stage === "replacement" || stage === "during admission") session.time = { busy: DateTime.makeUnsafe(now()) }
      if (stage === "foreign") session.metadata = { "codenomad.mission": { missionID: "msn_other" } }
      if (stage === "failed" || stage === "interrupted" || stage === "success") {
        session.time.idle = DateTime.makeUnsafe(now())
        session.outcome = stage === "success" ? "succeeded" : stage
      }
      await queue.drain()
      const doc = await read(id)
      const extra = Number(stage === "same" || stage === "success")
      assert.equal(doc.autonomy.tokens, 10)
      assert.equal(sends(), turns + 1 + extra)
      assert.equal(doc.autonomy.turns, turns + extra)
      assert.equal(doc.status, stage === "failed" ? "idle" : stage === "interrupted" || stage === "budget" ? "paused" : "running")
      assert.deepEqual(doc.runs.map((r: any) => [r.id, r.status]), [[runID, stage === "failed" ? "failed" : "running"]])
    } finally { queue.release(); await h.dispose() }
  })
}

for (const timing of ["before dispatch", "before execution", "current error", "current quota", "paused", "new pass", "peer"]) {
  it(`rechecks a valid idle behind queued execution events (${timing})`, async () => {
    let time = Date.now(), entered = false, target = "", admit!: () => void
    const now = () => ++time
    const gate = new Promise<void>(resolve => { admit = resolve })
    const { h, idle, read } = await setup({ now, beforeGoalRead: async sid => {
      if (sid !== target || entered) return
      entered = true
      await gate
    } })
    const queue = await holdAccounting(h)
    const peer = timing === "peer" ? await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
      sessions: h.sessions, storageData: h.storageData, now }) : undefined
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
      target = sessionID
      const session = h.sessions.get(sessionID)!
      const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      await waitUntil(() => entered)
      if (timing !== "before dispatch") { admit(); await tick }
      session.time = { busy: DateTime.makeUnsafe(now()) }
      await h.emitSessionEvent("session.execution.failed", { sessionID, error: {
        status: timing === "current quota" ? 429 : 400, message: "Rejected",
      } })
      await setImmediate()
      admit()
      const { runID } = await tick
      if (!timing.startsWith("current")) session.time = { busy: DateTime.makeUnsafe(now()) }
      await idle(sessionID)
      if (peer) await Effect.runPromise(peer.idleHooks[0]!({ sessionID, background: [] }))
      if (timing === "paused") await h.callRpc("control", { missionID: id, action: "pause", graceful: true })
      if (timing === "new pass") {
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        assert.equal((await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)).outcome, "fired")
      }
      session.time.idle = DateTime.makeUnsafe(now())
      await h.emitSessionIdle(sessionID)
      await queue.drain()
      const doc = await read(id)
      const expected = timing.startsWith("before") || peer ? 1 : 0
      assert.equal(doc.autonomy.turns, expected)
      const prompts = [...h.prompts, ...(peer?.prompts ?? [])].filter(p => p.sessionID === sessionID)
      assert.equal(prompts.length, expected + (timing === "new pass" ? 2 : 1))
      assert.equal(doc.runs[0].id, runID)
      if (timing === "current error") assert.equal(doc.runs[0].summary, "Rejected")
      if (timing === "current quota") assert.equal(doc.autonomy.phase, "quota")
      if (timing === "paused") assert.equal(doc.status, "paused")
    } finally { admit(); queue.release(); await peer?.dispose(); await h.dispose() }
  })
}

for (const exhausted of [false, true]) {
  it(`rechecks a published idle behind queued execution usage on another Location (exhausted: ${exhausted})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, read } = await setup({ now })
    const queue = await holdAccounting(h)
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, tokenBudget: 10 })
    const session = h.sessions.get(sessionID)!
    session.time = { busy: DateTime.makeUnsafe(now()) }
    const peer = await createMockPluginHarness({ autonomous: true, sessions: h.sessions, storageData: h.storageData, now })
    try {
      let watched = false
      const { get } = peer.ctx.session
      Object.assign(peer.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
        if (i.sessionID === sessionID) watched = true
        return get(i)
      } })
      await waitUntil(() => watched)
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      await queue.charge(sessionID, exhausted ? 8 : 2)
      await setImmediate()
      session.time.idle = DateTime.makeUnsafe(now())
      session.outcome = "succeeded"
      watched = false
      await peer.emitSessionIdle(sessionID)
      await waitUntil(() => watched)
      await setImmediate()
      assert.equal(peer.prompts.length, 0)
      await queue.drain()
      const after = await read(id)
      assert.equal(after.autonomy.tokens, exhausted ? 10 : 4)
      assert.equal(after.autonomy.turns, exhausted ? 0 : 1)
      assert.equal(after.status, exhausted ? "paused" : "running")
      assert.equal(peer.prompts.length, exhausted ? 0 : 1)
    } finally { queue.release(); await peer.dispose(); await h.dispose() }
  })
}

for (const source of ["idle", "child"]) for (const decision of ["budget", "below budget", "child usage", "interrupted", "failed", "success", "earlier interruption", "budget during check"]) {
  if (source === "idle" && decision === "child usage") continue
  it(`honors the coordinator decision before the fifth stall (${source}, ${decision})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, idle, read } = await setup({ now })
    const queue = await holdAccounting(h)
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Parent", objective: "Check", tokenBudget: 10, schedules: [calendarRule] })
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const { runID } = await tick()
      const session = h.sessions.get(sessionID)!
      session.time = { busy: DateTime.makeUnsafe(now()) }
      for (let i = 0; i < 5; i++) await idle(sessionID)
      const child = source === "child" && await h.callRpc("create", { title: "Child", objective: "Check", parentID: id })
      if (child) await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sessionID)
      const before = await read(id)
      assert.equal(before.autonomy.stalls, 4)
      const budget = decision.startsWith("budget") || decision === "child usage"
      const usage = budget || decision === "below budget"
      if (usage) {
        const sid = decision === "child usage" ? child.sessionID : sessionID
        await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
        if (decision === "budget during check") {
          const { get } = h.ctx.session
          Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
            if (i.sessionID !== sessionID) return get(i)
            Object.assign(h.ctx.session, { get })
            return Effect.promise(async () => { await queue.charge(sid); await setImmediate() }).pipe(Effect.andThen(get(i)))
          } })
        } else {
          await queue.charge(sid, budget ? 8 : 2)
          await setImmediate()
        }
      } else {
        session.time.idle = DateTime.makeUnsafe(decision === "earlier interruption" ? Number(before.autonomy.since) : now())
        session.outcome = decision === "success" ? "succeeded" : decision === "failed" ? "failed" : "interrupted"
      }
      if (child) await h.callTool("mission_report", { outcome: "failed", summary: "Child failed" }, child.sessionID)
      else await idle(sessionID)
      if (usage) assert.equal((await read(id)).runs[0].status, "running")
      await queue.drain()
      const suspended = budget || decision === "interrupted"
      const after = await read(id)
      assert.equal(after.status, suspended ? "paused" : "idle")
      assert.equal(after.runs[0].id, runID)
      assert.equal(after.runs[0].status, suspended ? "running" : "failed")
      assert.equal(after.autonomy.phase, budget ? "budget" : suspended ? "interrupted" : decision === "failed" ? "error" : "stalled")
      assert.equal(after.autonomy.tokens, budget ? 10 : usage ? 4 : 0)
      assert.equal(after.autonomy.stalls, suspended || decision === "failed" ? 4 : 5)
      assert.equal(h.prompts.filter(p => p.sessionID === sessionID).length, 6)
      assert.equal(h.automations.size, suspended ? 0 : 1)
      assert.equal((await tick()).outcome, suspended ? "skipped" : "fired")
    } finally { queue.release(); await h.dispose() }
  })
}

it("keeps the original instruction when another session delays an admission interrupt", async () => {
  let time = Date.now(), entered = false, target = "", admit!: () => void
  const admission = new Promise<void>(resolve => { admit = resolve })
  const { h } = await setup({ now: () => ++time, beforeGoalRead: async sid => {
    if (sid !== target || entered) return
    entered = true
    await admission
  } })
  const queue = await holdAccounting(h)
  try {
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
    target = sessionID
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    await waitUntil(() => entered)
    const { prompt } = h.ctx.session
    const ids: Array<string | undefined> = []
    Object.assign(h.ctx.session, {
      prompt: (i: Parameters<typeof prompt>[0]) => { ids.push(i.id); return prompt(i) },
    })
    await h.emitUserInterrupt(sessionID)
    await setImmediate()
    admit()
    const result = await tick
    queue.release()
    await waitUntil(() => stored().status === "paused" && !h.automations.size)
    const receipt = stored().pendingInstruction
    assert.equal(receipt?.text, rule.prompt)
    assert.equal(receipt.runID, result.runID)
    assert.deepEqual(ids, [])
    await h.callRpc("control", { missionID: id, action: "resume" })
    assert.deepEqual(ids, [receipt.messageID])
    assert.deepEqual(h.prompts.filter(p => p.sessionID === sessionID).map(p => p.text), [rule.prompt])
    assert.equal(stored().pendingInstruction, undefined)
    assert.equal(stored().runs[0].id, result.runID)
  } finally { admit(); queue.release(); await h.dispose() }
})

for (const timing of ["earlier", "current", "unavailable"]) for (const reason of ["failure", "quota", "inactivity", "idle"]) {
  it(`rechecks the opening execution after two unavailable reads (${timing}, ${reason})`, async () => {
    let time = Date.now(), target = "", reads = 0, armed = false
    const now = () => ++time
    const { h, idle } = await setup({ now, failSessionGet: sid => armed && sid === target && (++reads <= 2 || timing === "unavailable"),
      beforeGoalRead: async sid => {
        if (sid === target && !armed && timing !== "current") h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()) }
      } })
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
      target = sessionID
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const session = h.sessions.get(sessionID)!
      if (timing === "current") session.time = { busy: DateTime.makeUnsafe(now()) }
      armed = true
      if (reason === "idle") await idle(sessionID)
      else {
        session.time!.idle = DateTime.makeUnsafe(now())
        session.outcome = reason === "inactivity" ? "interrupted" : "failed"
        if (reason === "inactivity") await h.emitSessionEvent("session.execution.interrupted", { sessionID, reason })
        else await h.emitSessionEvent("session.execution.failed", { sessionID, error: {
          status: reason === "quota" ? 429 : 400, message: "Rejected",
        } })
      }
      await waitUntil(() => reads >= 2)
      await setImmediate()
      await setImmediate()
      if (timing === "current") {
        await waitUntil(() => stored().autonomy.turns || stored().autonomy.phase !== "working", 700)
        if (reason === "idle") assert.equal(stored().autonomy.turns, 1)
        else if (reason === "quota") assert.equal(stored().autonomy.attempts, 1)
        else {
          assert.equal(stored().runs[0].status, "failed")
          if (reason === "failure") assert.equal(stored().runs[0].summary, "Rejected")
        }
      } else {
        assert.equal(stored().runs[0].status, "running")
        assert.equal(stored().autonomy.attempts, 0)
        assert.equal(stored().autonomy.turns, 0)
        assert.equal(h.prompts.length, 1)
        assert.ok(reads <= 5)
        if (timing === "earlier") {
          session.time = { busy: DateTime.makeUnsafe(now()) }
          await idle(sessionID)
          assert.equal(stored().autonomy.turns, 1)
        }
      }
    } finally { await h.dispose() }
  })
}

for (const timing of ["before", "after", "late publication", "second reload", "interrupted Resume"]) {
  for (const outcome of ["failed", "interrupted", "succeeded"] as const) {
    it(`preserves the dispatch boundary of a recognized opening (${timing}, ${outcome})`, async () => {
      let time = Date.now(), sent = 0, accepted: string | undefined
      const now = () => ++time
      const { h } = await setup({ now, beforeGoalRead: async sid => {
        if (timing !== "after") mark(sid)
      } })
      const mark = (sid: string) => {
        const session = h.sessions.get(sid)!
        session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
        session.outcome = outcome
      }
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const options = { autonomous: true, now, storageData: h.storageData, sessions: h.sessions }
      const intercept = (target: typeof h) => {
        const { prompt } = target.ctx.session
        Object.assign(target.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
          sent = now()
          return prompt(i).pipe(Effect.tap(() => Effect.sync(() => {
            accepted = i.id
            if (timing === "after") mark(sessionID)
            if (timing === "late publication") h.sessions.get(sessionID)!.time!.idle = DateTime.makeUnsafe(now())
          })), Effect.andThen(Effect.never))
        } })
      }
      intercept(h)
      const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      try { await waitUntil(() => !!accepted) } finally { await h.dispose() }
      await tick
      const original = accepted
      if (timing === "second reload" || timing === "interrupted Resume") {
        accepted = undefined
        const resume = timing === "interrupted Resume"
        const retry = await createMockPluginHarness({ ...options, skipStartupReconcile: resume })
        if (resume) await retry.callRpc("control", { missionID: id, action: "pause", graceful: true })
        mark(sessionID)
        intercept(retry)
        const pending = resume && assert.rejects(retry.callRpc("control", { missionID: id, action: "resume" }))
        try { await waitUntil(() => !!accepted) } finally { await retry.dispose() }
        await pending
        assert.equal(accepted, original)
      }
      assert.equal(stored().pendingInstruction.messageID, accepted)
      const next = await createMockPluginHarness({ ...options, deliveredMessageID: accepted })
      try {
        if (timing === "interrupted Resume") await next.callRpc("control", { missionID: id, action: "resume" })
        await waitUntil(() => !stored().pendingInstruction)
        await setImmediate()
        await setImmediate()
        if (timing !== "after") {
          assert.equal(stored().status, "running")
          assert.equal(stored().autonomy.turns, 0)
          assert.equal(next.prompts.length, 0)
          assert.equal(stored().autonomy.openingSince ?? stored().autonomy.since, sent - 1)
          h.sessions.get(sessionID)!.time = { busy: DateTime.makeUnsafe(now()) }
          await Effect.runPromise(next.idleHooks[0]!({ sessionID, background: [] }))
          assert.equal(stored().autonomy.turns, 1)
        } else {
          await waitUntil(() => stored().status !== "running" || stored().autonomy.turns === 1, 600)
          assert.equal(stored().status, outcome === "failed" ? "idle" : outcome === "interrupted" ? "paused" : "running")
          assert.equal(next.prompts.length, outcome === "succeeded" ? 1 : 0)
        }
      } finally { await next.dispose() }
    })
  }
}

for (const timing of ["before reload", "after reload", "child first"]) for (const outcome of ["failed", "interrupted", "succeeded"] as const) {
  it(`settles the coordinator outcome before releasing a restored child wait (${timing}, ${outcome})`, async () => {
    let time = Date.now(), accepted: string | undefined
    const now = () => ++time
    const { h } = await setup({ now })
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
    const child = await h.callRpc("create", { title: "Child", objective: "Check", parentID: id })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(
      Effect.tap(() => Effect.sync(() => { accepted = i.id })), Effect.andThen(Effect.never)) })
    const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
    const session = h.sessions.get(sessionID)!
    const finish = () => {
      session.time!.idle = DateTime.makeUnsafe(now())
      session.outcome = outcome
    }
    try {
      await waitUntil(() => !!accepted)
      session.time = { busy: DateTime.makeUnsafe(now()) }
      await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sessionID)
      assert.equal(stored().autonomy.phase, "children")
    } finally { await h.dispose() }
    await tick
    if (timing === "before reload") finish()
    const next = await createMockPluginHarness({ autonomous: true, now, sessions: h.sessions,
      storageData: h.storageData, deliveredMessageID: accepted })
    try {
      await waitUntil(() => !stored().pendingInstruction)
      await setImmediate()
      if (timing !== "before reload") finish()
      if (timing === "after reload") await next.emitSessionIdle(sessionID, outcome)
      if (timing !== "child first" && outcome !== "succeeded") await waitUntil(() => stored().status !== "running", 500)
      if (stored().status === "running") await next.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
      await setImmediate()
      assert.equal(stored().status, outcome === "failed" ? "idle" : outcome === "interrupted" ? "paused" : "running")
      assert.equal(stored().runs[0].status, outcome === "failed" ? "failed" : "running")
      assert.equal(next.prompts.filter(p => p.sessionID === sessionID).length, outcome === "succeeded" ? 1 : 0)
      if (outcome === "failed") assert.equal((await next.callTool("codenomad_mission_tick",
        { missionID: id, scheduleID: calendarRule.id }, sessionID)).outcome, "fired")
    } finally { await next.dispose() }
  })
}

for (const timing of ["after recognition", "during recognition", "before reload", "independent Goal"]) {
  it(`acknowledges a scheduled opening across a child wake (${timing})`, async () => {
    let time = Date.now(), accepted: string | undefined
    const now = () => ++time
    const { h } = await setup({ now })
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
    const child = await h.callRpc("create", { title: "Child", objective: "Check", parentID: id })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(
      Effect.tap(() => Effect.sync(() => { accepted = i.id })), Effect.andThen(Effect.never)) })
    const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
    const finish = (target: typeof h) => target.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
    try {
      await waitUntil(() => !!accepted)
      h.sessions.get(sessionID)!.time = { busy: DateTime.makeUnsafe(now()) }
      await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sessionID)
      assert.deepEqual(stored().autonomy.waiting, [child.id])
      if (timing === "before reload") await finish(h)
    } finally { await h.dispose() }
    const { runID } = await tick
    assert.equal(stored().pendingInstruction.messageID, accepted)
    const state = structuredClone(stored().autonomy)
    if (timing === "independent Goal") h.goals.set(sessionID, {
      id: "manual", objective: "Manual", status: "active", updatedAt: now(), boot: "manual", rounds: 0, maxRounds: 10,
    })
    let release!: () => void, entered = false
    const gate = new Promise<void>(resolve => { release = resolve })
    const next = await createMockPluginHarness({ autonomous: true, now, storageData: h.storageData, sessions: h.sessions, goals: h.goals,
      deliveredMessageID: accepted, beforeGoalRead: async sid => {
        if (timing === "during recognition" && !entered && sid === sessionID) { entered = true; await gate }
      } })
    try {
      if (timing === "independent Goal") {
        await waitUntil(() => stored().status === "paused", 500)
        assert.equal(stored().pendingInstruction.messageID, accepted)
        assert.equal(next.prompts.length, 0)
        next.goals.delete(sessionID)
        await next.callRpc("control", { missionID: id, action: "resume" })
      }
      if (timing === "during recognition") {
        await waitUntil(() => entered)
        await finish(next)
        release()
      }
      await waitUntil(() => !stored().pendingInstruction, 500)
      if (timing === "after recognition" || timing === "independent Goal") {
        if (timing === "after recognition") assert.deepEqual(stored().autonomy, state)
        assert.equal(stored().autonomy.phase, "children")
        assert.deepEqual(stored().autonomy.waiting, [child.id])
        assert.equal(next.prompts.length, 0)
        await finish(next)
      }
      await waitUntil(() => stored().autonomy.turns === 1)
      await Effect.runPromise(next.idleHooks[0]!({ sessionID, background: [] }))
      assert.equal(stored().autonomy.turns, 2)
      assert.equal(stored().runs[0].id, runID)
      const sent = [...h.prompts, ...next.prompts].filter(p => p.sessionID === sessionID)
      assert.deepEqual(sent.map(p => p.delivery), ["queue", undefined, undefined])
      assert.match(sent[1].text, /Sub-Mission state changed/)
    } finally { release(); await next.dispose() }
  })
}

for (const shared of [false, true]) for (const outcome of ["failed", "interrupted", "succeeded"] as const) {
  it(`recovers the end of a synthetic turn (shared: ${shared}, ${outcome})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, idle } = await setup({ now })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
    const tick = (target: typeof h) => target.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const session = h.sessions.get(sessionID)!
    try {
      await tick(h)
      session.time = { busy: DateTime.makeUnsafe(now()) }
      await idle(sessionID)
      assert.equal(stored().autonomy.turns, 1)
      if (!shared) session.time.busy = DateTime.makeUnsafe(now())
    } finally { await h.dispose() }
    const run = stored().runs[0].id
    session.time!.idle = DateTime.makeUnsafe(now())
    session.outcome = outcome
    const options = { autonomous: true, now, storageData: h.storageData, sessions: h.sessions }
    const next = await createMockPluginHarness(options)
    try {
      await waitUntil(() => stored().status !== "running" || stored().autonomy.turns === 2, 500)
      assert.equal(stored().runs[0].id, run)
      assert.equal(stored().runs[0].status, outcome === "failed" ? "failed" : "running")
      assert.equal(stored().status, outcome === "failed" ? "idle" : outcome === "interrupted" ? "paused" : "running")
      if (outcome === "interrupted") {
        await waitUntil(() => next.automations.size === 0)
        assert.equal((await tick(next)).reason, "mission-paused")
        await next.callRpc("control", { missionID: id, action: "resume" })
        assert.equal(stored().runs[0].id, run)
        assert.equal(next.prompts.length, 1)
      } else if (outcome === "failed") {
        assert.equal((await tick(next)).outcome, "fired")
        assert.notEqual(stored().runs[1].id, run)
        assert.deepEqual(next.prompts.map(p => p.text), [rule.prompt])
      } else {
        assert.equal((await tick(next)).reason, "already-running")
        assert.deepEqual(next.prompts.map(p => (p as any).metadata), [{ missionID: id, runID: run, turn: 2 }])
      }
    } finally { await next.dispose() }
    const peer = await createMockPluginHarness(options)
    try {
      await waitUntil(() => peer.automations.size === 1)
      await setImmediate()
      assert.equal(peer.prompts.length, 0)
    } finally { await peer.dispose() }
  })
}

for (const manual of [true, false]) for (const signal of ["idle", "failure", "quota", "inactivity", "usage", "user", "late idle", "late quota"]) {
  it(`guards a fresh opening before dispatch (manual: ${manual}, ${signal})`, async () => {
    let time = Date.now(), entered = false, release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    const now = () => ++time
    const { h, idle } = await setup({ now, beforeGoalRead: async () => {
      if (!entered) { entered = true; await gate }
    } })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule], tokenBudget: 10 })
    const charge = () => h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
      tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    const ids: Array<string | undefined> = []
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => { ids.push(i.id); return prompt(i) } })
    const pending = tick()
    try {
      await waitUntil(() => entered)
      const session = h.sessions.get(sessionID)!
      const goal = { id: "manual", objective: "Manual", status: "active" as const, updatedAt: now(), boot: "manual", rounds: 0, maxRounds: 10 }
      if (manual) h.goals.set(sessionID, goal)
      session.time = { busy: DateTime.makeUnsafe(now()) }
      if (signal === "idle") await idle(sessionID)
      if (signal === "usage") await charge()
      if (signal === "user") await h.emitUserInterrupt(sessionID)
      if (signal === "inactivity") await h.emitSessionEvent("session.execution.interrupted", { sessionID, reason: signal })
      if (signal === "failure" || signal === "quota") await h.emitSessionEvent("session.execution.failed", {
        sessionID, error: { status: signal === "quota" ? 429 : 400, message: "Other execution" },
      })
      await setImmediate()
      await setImmediate()
      assert.equal(h.prompts.length, 0)
      release()
      const result = await pending
      if (signal === "user") {
        await waitUntil(() => stored().status === "paused" && !h.automations.size)
        assert.equal(stored().autonomy.phase, "interrupted")
        assert.equal(h.prompts.length, 0)
        const receipt = stored().pendingInstruction
        assert.equal(receipt.runID, result.runID)
        h.goals.delete(sessionID)
        await h.callRpc("control", { missionID: id, action: "resume" })
        assert.equal(stored().pendingInstruction, undefined)
        assert.deepEqual(ids, [receipt.messageID])
        assert.deepEqual(h.prompts.map(p => p.text), [rule.prompt])
        return
      }
      if (manual) {
        assert.equal(result.outcome, "failed")
        assert.equal(stored().runs[0].status, "failed")
        assert.notEqual(stored().runs[0].summary, "Other execution")
        assert.equal(stored().status, "idle")
        assert.equal(stored().pendingInstruction, undefined)
        assert.deepEqual(h.goals.get(sessionID), goal)
        assert.equal(ids.length, 0)
        assert.equal(h.automations.size, 1)
        h.goals.delete(sessionID)
        assert.equal((await tick()).outcome, "fired")
      } else assert.equal(result.outcome, "fired")
      if (signal === "late idle") await idle(sessionID)
      if (signal === "late quota") {
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
        await setImmediate()
        await setImmediate()
      }
      assert.equal(stored().autonomy.phase, "working")
      assert.equal(stored().autonomy.turns, 0)
      assert.deepEqual(h.prompts.map(p => p.text), [rule.prompt])
      assert.ok(ids.length === 1 && ids[0])
      session.time = { busy: DateTime.makeUnsafe(now()) }
      if (signal === "usage") {
        assert.equal(stored().autonomy.tokens, 0)
        await charge()
        await waitUntil(() => stored().status === "paused")
        assert.equal(stored().autonomy.phase, "budget")
        assert.equal(stored().autonomy.tokens, 10)
        return
      }
      await idle(sessionID)
      assert.equal(stored().autonomy.turns, 1)
      assert.equal(h.prompts.length, 2)
    } finally { release(); await pending; await h.dispose() }
  })
}

for (const trigger of ["create", "start", "tick", "prompt"]) for (const timing of ["early", "late end", "peer", "during send", "after send"]) {
  it(`binds the budget at dispatch across calendar synchronization (${trigger}, ${timing})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h } = await setup({ now })
    const parent = await h.callRpc("create", { title: "Parent", objective: "Verify", tokenBudget: 100 })
    const rule = trigger === "prompt" ? { ...calendarRule, kind: "prompt", prompt: "Check staging" } : calendarRule
    const input = { title: "Child", objective: "Verify", parentID: parent.id, schedules: [rule], tokenBudget: 10 }
    const scheduled = trigger === "tick" || trigger === "prompt"
    const stored = (id?: string) => [...h.storageData.values()].find((d: any) => id ? d?.id === id : d?.parentID === parent.id) as any
    if (trigger !== "create") {
      await h.callRpc("create", input)
      if (scheduled) stored().launchLimit = 1
    }
    const peer = timing === "peer" ? (await setup({ now, sessions: h.sessions, storageData: h.storageData })).h : h
    const api = h.ctx.experimental.automation
    const { list, create } = api
    let entered = false, release!: () => void, sending = false, accept!: () => void
    const gate = new Promise<void>(r => { release = r })
    const ack = new Promise<void>(r => { accept = r })
    const hold = () => Effect.promise(async () => { entered = true; await gate })
    Object.assign(api, {
      list: (...args: Parameters<typeof list>) => !entered && stored()?.status === "running"
        ? hold().pipe(Effect.andThen(list(...args))) : list(...args),
      create: (...args: Parameters<typeof create>) => trigger === "create" && !entered
        ? hold().pipe(Effect.andThen(create(...args))) : create(...args),
    })
    const { prompt } = h.ctx.session
    if (timing === "during send") Object.assign(h.ctx.session, {
      prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.tap(() => Effect.promise(async () => { sending = true; await ack }))),
    })
    const opening = trigger === "create" ? h.callRpc("create", { ...input, start: true })
      : scheduled ? h.callTool("codenomad_mission_tick", { missionID: stored().id, scheduleID: rule.id }, stored().sessionID)
      : h.callRpc("control", { missionID: stored().id, action: "start" })
    try {
      await waitUntil(() => entered)
      const { sessionID } = stored()
      const session = h.sessions.get(sessionID)!
      const bind = async () => {
        session.time = { busy: DateTime.makeUnsafe(now()) }
        await Effect.runPromise(peer.contextHooks[0]!({ sessionID, system: [] }))
        await setImmediate()
      }
      const charge = async () => {
        await peer.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
          tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
        await setImmediate()
      }
      const sent = () => h.prompts.filter(p => p.sessionID === sessionID)
      assert.equal(sent().length, 0)
      const owned = timing === "during send" || timing === "after send"
      if (!owned) {
        await bind()
        if (timing !== "late end") await charge()
        session.time!.idle = DateTime.makeUnsafe(now())
      }
      release()
      if (timing === "during send") await waitUntil(() => sending)
      else await opening
      if (!owned) {
        if (timing === "late end") {
          session.time = { busy: DateTime.makeUnsafe(now()) }
          await charge()
        }
        await setImmediate()
        assert.deepEqual([stored().status, stored().autonomy.tokens, stored().autonomy.cost, stored(parent.id).autonomy.tokens],
          ["running", 0, 0, 0])
        assert.equal(sent().length, 1)
      }
      await bind()
      await charge()
      accept()
      await opening
      await waitUntil(() => stored().status === "paused" && stored(parent.id).autonomy.tokens === 10)
      assert.deepEqual([stored().autonomy.phase, stored().autonomy.tokens, stored().autonomy.cost], ["budget", 10, 0.1])
      assert.equal(sent().length, 1)
      if (trigger === "prompt") assert.equal(sent()[0]!.text, "Check staging")
    } finally {
      release()
      accept()
      await opening
      if (peer !== h) await peer.dispose()
      await h.dispose()
    }
  })
}

async function interruptedOpening(tree = false) {
  let now = Date.now(), entered = false, hold = false
  const { h } = await setup({ now: () => ++now, failPrompt: () => {
    if (!hold) return false
    entered = true
    return "hang"
  } })
  const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
  const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
  const child = tree && await h.callRpc("create", { parentID: id, title: "Child", objective: "Verify", start: true, schedules: [calendarRule] })
  hold = true
  const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
  try { await waitUntil(() => entered) } finally { await h.dispose() }
  await tick
  const stored = (target = id) => [...h.storageData.values()].find(d => (d as any)?.id === target) as any
  const receipt = stored().pendingInstruction
  assert.ok(receipt)
  return { id, sessionID, child, stored, receipt, options: {
    autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => ++now,
  }, advance: (delta: number) => { now += delta } }
}

for (const stage of ["missing", "manual", "recognized manual", "recognized", "requeued", "late", "unbound", "after report", "after turn"]) {
  it(`binds usage to the opening execution instead of the step end (${stage})`, async () => {
    const { sessionID, stored, receipt, options } = await interruptedOpening()
    const session = options.sessions.get(sessionID)!
    const manual = stage.includes("manual")
    const recognized = stage.startsWith("recognized")
    const owned = stage === "recognized" || stage === "requeued" || stage.startsWith("after")
    stored().autonomy.tokenBudget = 10
    session.time = { busy: DateTime.makeUnsafe(options.now()) }
    let entered = false, release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    const h = await createMockPluginHarness({ ...options, deliveredMessageID: recognized ? receipt.messageID : undefined,
      beforeGoalRead: async () => {
        if (!entered) { entered = true; await gate }
      } })
    const bind = () => Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
    const charge = () => h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
      tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
    const goal = { id: "independent", objective: "Manual", status: "active" as const, updatedAt: options.now(), boot: "manual", rounds: 0, maxRounds: 10 }
    if (manual) h.goals.set(sessionID, goal)
    try {
      await waitUntil(() => entered)
      if (stage !== "requeued" && !stage.startsWith("after") && stage !== "unbound") await bind()
      if (stage === "late" || stage === "unbound" || stage === "requeued" || stage.startsWith("after")) {
        release()
        await waitUntil(() => !stored().pendingInstruction)
        if (stage !== "unbound") session.time = { busy: DateTime.makeUnsafe(options.now()) }
        if (owned) await bind()
        if (stage === "late") await h.callTool("mission_read", {}, sessionID)
        if (stage === "after report") await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        if (stage === "after turn") {
          await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
          assert.equal(stored().autonomy.turns, 1)
        }
      }
      await charge()
      await setImmediate()
      await setImmediate()
      release()
      if (owned) {
        await waitUntil(() => stored().autonomy.tokens === 10)
        assert.equal(stored().autonomy.cost, 0.1)
        if (stage === "after report") assert.equal(stored().status, "idle")
        else await waitUntil(() => stored().status === "paused" && stored().autonomy.phase === "budget")
      } else {
        await waitUntil(() => stored().status === "paused" || !stored().pendingInstruction)
        await setImmediate()
        assert.deepEqual([stored().autonomy.tokens, stored().autonomy.cost], [0, 0])
        assert.equal(stored().autonomy.phase, manual ? "blocked" : "working")
        assert.deepEqual(h.interruptedSessions, [])
        if (manual) {
          assert.deepEqual(h.goals.get(sessionID), goal)
          assert.deepEqual(stored().pendingInstruction, receipt)
          assert.equal(h.prompts.length, 0)
        } else {
          assert.deepEqual(h.prompts.map(p => p.text), [receipt.text])
          session.time = { busy: DateTime.makeUnsafe(options.now()) }
          await bind()
          await charge()
          await waitUntil(() => stored().status === "paused")
          assert.equal(stored().autonomy.tokens, 10)
        }
      }
    } finally { release(); await h.dispose() }
  })
}

it("keeps an earlier coordinator step off both budgets when its context outlives dispatch", async () => {
  let time = Date.now(), entered = false, release!: () => void, target = ""
  const gate = new Promise<void>(resolve => { release = resolve })
  const now = () => ++time
  const { h } = await setup({ now, beforeGoalRead: async sid => {
    if (sid === target && !entered) { entered = true; await gate }
  } })
  const parent = await h.callRpc("create", { title: "Parent", objective: "Verify", tokenBudget: 10 })
  const { id, sessionID } = await h.callRpc("create", { title: "Child", objective: "Verify",
    parentID: parent.id, tokenBudget: 10, schedules: [calendarRule] })
  target = sessionID
  const stored = (key: string) => [...h.storageData.values()].find(d => (d as any)?.id === key) as any
  const bind = () => Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
  const charge = () => h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
    tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
  const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
  try {
    await waitUntil(() => entered)
    const session = h.sessions.get(sessionID)!
    session.time = { busy: DateTime.makeUnsafe(now()) }
    await bind()
    release()
    await tick
    session.time = { busy: DateTime.makeUnsafe(now()) }
    await charge()
    await setImmediate()
    await setImmediate()
    for (const key of [id, parent.id]) assert.equal(stored(key).autonomy.tokens, 0)
    assert.deepEqual(h.interruptedSessions, [])
    await bind()
    await charge()
    await waitUntil(() => stored(parent.id).status === "paused" && stored(id).status === "paused")
    for (const key of [id, parent.id]) assert.equal(stored(key).autonomy.tokens, 10)
  } finally { release(); await tick; await h.dispose() }
})

for (const before of [1, 3]) for (const stage of ["success", "failed", "interrupted", "quota", "earlier end", "new turn", "new execution"]) {
  it(`confirms only the watched synthetic turn after reload (${before}, ${stage})`, async () => {
    let time = Date.now(), attempts = 0
    const now = () => ++time
    const { h, idle } = await setup({ now, failSynthetic: () => ++attempts > before ? "hang" : false })
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const session = h.sessions.get(sessionID)!
    const args = { missionID: id, scheduleID: calendarRule.id }
    try {
      await h.callTool("codenomad_mission_tick", args, sessionID)
      session.time = { busy: DateTime.makeUnsafe(now()) }
      for (let i = 0; i < before; i++) await idle(sessionID)
      const sending = idle(sessionID)
      await waitUntil(() => attempts > before)
      await h.dispose()
      await sending
    } finally { await h.dispose() }
    const runID = stored().runs[0].id
    assert.equal(stored().autonomy.turns, before)
    const options = { autonomous: true, now, storageData: h.storageData, sessions: h.sessions }
    const peers = await Promise.all([0, 1].map(() => createMockPluginHarness(options)))
    try {
      await waitUntil(() => peers.every(p => p.automations.size === 1))
      await setImmediate()
      const first = peers[0]!
      if (stage === "new turn") await Effect.runPromise(first.idleHooks[0]!({ sessionID, background: [] }))
      if (stage === "new execution") session.time = { busy: DateTime.makeUnsafe(now()) }
      session.time!.idle = DateTime.makeUnsafe(stage === "earlier end" ? Number(stored().autonomy.since) : now())
      session.outcome = stage === "failed" || stage === "quota" ? "failed" : stage === "interrupted" ? stage : "succeeded"
      if (stage === "quota") await first.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
      else for (const p of peers) await p.emitSessionIdle(sessionID, session.outcome)
      if (stage === "success") await waitUntil(() => stored().autonomy.turns > before, 600)
      if (stage === "failed" || stage === "interrupted" || stage === "quota") {
        await waitUntil(() => stored().autonomy.phase !== "working", 600)
      }
      await new Promise(resolve => setTimeout(resolve, 55))
      const sent = peers.flatMap(p => p.prompts)
      const advanced = stage === "new turn" || stage === "success"
      assert.equal(stored().autonomy.turns, before + Number(advanced))
      assert.deepEqual(sent.map(p => (p as any).metadata), advanced ? [{ missionID: id, runID, turn: before + 1 }] : [])
      if (stage === "failed") {
        assert.equal(stored().runs[0].status, "failed")
        assert.equal((await first.callTool("codenomad_mission_tick", args, sessionID)).outcome, "fired")
      } else if (stage === "interrupted") assert.equal(stored().status, "paused")
      else if (stage === "quota") assert.equal(stored().autonomy.phase, "quota")
      else if (advanced) {
        await first.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        assert.equal((await first.callTool("codenomad_mission_tick", args, sessionID)).outcome, "fired")
        assert.notEqual(stored().runs.at(-1).id, runID)
      }
    } finally { for (const p of peers) await p.dispose() }
  })
}

for (const stage of ["context", "goal"]) {
  it(`keeps the branch paused when Resume collides with startup ${stage} verification`, async () => {
    const { id, sessionID, child, stored, receipt, options } = await interruptedOpening(true)
    let entered = false, release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    const h = await createMockPluginHarness({ ...options, beforeGoalRead: async sid => {
      if (stage === "goal" && sid === sessionID && !entered) { entered = true; await gate }
    } })
    const { context } = h.ctx.session
    if (stage === "context") Object.assign(h.ctx.session, { context: (i: Parameters<typeof context>[0]) => {
      if (entered || i.sessionID !== sessionID) return context(i)
      entered = true
      return Effect.promise(() => gate).pipe(Effect.andThen(context(i)))
    } })
    const resume = () => h.callRpc("control", { missionID: id, action: "resume" })
    try {
      await waitUntil(() => entered)
      await h.callRpc("control", { missionID: id, action: "pause", graceful: true })
      const paused = structuredClone(stored(child.id))
      await assert.rejects(resume(), { data: { code: "conflict" } })
      assert.equal(stored().status, "paused")
      assert.equal(stored().gracefulPause, true)
      release()
      await setImmediate()
      await setImmediate()
      h.goals.set(sessionID, { id: "independent", objective: "Manual", status: "active", updatedAt: options.now(), boot: "manual", rounds: 0, maxRounds: 10 })
      await assert.rejects(resume(), { data: { code: "conflict" } })
      assert.deepEqual(stored().pendingInstruction, receipt)
      assert.deepEqual(stored(child.id), paused)
      assert.equal(h.automations.size, 0)
      assert.equal(h.prompts.length, 0)
      h.goals.delete(sessionID)
      await resume()
      assert.deepEqual(h.prompts.map(p => p.sessionID), [sessionID, child.sessionID])
      assert.equal(h.prompts[0].text, receipt.text)
      assert.equal(h.automations.size, 2)
    } finally { release(); await h.dispose() }
  })
}

for (const retry of ["direct", "reload", "independent Goal"]) {
  it(`rolls back a rejected Resume after receipt read errors (${retry})`, async () => {
    const { id, sessionID, child, stored, receipt, options } = await interruptedOpening(true)
    let armed = false, failures = 0
    let h = await createMockPluginHarness({ ...options, skipStartupReconcile: true,
      failStorageGet: key => armed && key.endsWith(`/${id}`) && stored().status === "running" && ++failures <= 2 })
    const resume = () => h.callRpc("control", { missionID: id, action: "resume" })
    try {
      await h.callRpc("control", { missionID: id, action: "pause", graceful: true })
      const paused = structuredClone(stored())
      const descendant = structuredClone(stored(child.id))
      armed = true
      await assert.rejects(resume())
      armed = false
      assert.ok(failures >= 2)
      assert.equal(stored().status, "paused")
      assert.equal(stored().gracefulPause, true)
      assert.deepEqual(stored().autonomy, paused.autonomy)
      assert.deepEqual(stored().schedules, paused.schedules)
      if (retry === "reload") {
        await h.dispose()
        h = await createMockPluginHarness(options)
        await setImmediate()
      } else if (retry === "independent Goal") {
        h.goals.set(sessionID, { id: "manual", objective: "Manual", status: "active", updatedAt: options.now(), boot: "manual", rounds: 0, maxRounds: 10 })
        await assert.rejects(resume(), { data: { code: "conflict" } })
        h.goals.delete(sessionID)
      }
      assert.deepEqual(stored().pendingInstruction, receipt)
      assert.deepEqual(stored(child.id), descendant)
      assert.equal(h.automations.size, 0)
      assert.equal(h.prompts.length, 0)
      await resume()
      assert.deepEqual(h.prompts.map(p => p.sessionID), [sessionID, child.sessionID])
      assert.equal(h.prompts[0].text, receipt.text)
      assert.equal(h.automations.size, 2)
    } finally { await h.dispose() }
  })
}

for (const stage of ["recognized", "requeued", "interrupted acknowledgement", "stored quota"]) {
  it(`rearms one quota retry when the opening receipt races the event (${stage})`, async () => {
    const { sessionID, stored, receipt, options, advance } = await interruptedOpening()
    let entered = false
    if (stage === "stored quota") Object.assign(stored().autonomy, { phase: "quota", attempts: 1, retryAt: options.now() + 60_000 })
    const quota = async () => {
      await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429, message: "Quota" } })
      await waitUntil(() => stored().autonomy.phase === "quota")
      entered = true
    }
    const recognized = stage === "recognized" || stage === "stored quota"
    const h = await createMockPluginHarness({ ...options, deliveredMessageID: recognized ? receipt.messageID : undefined,
      beforeGoalRead: async () => {
        if (stage !== "recognized" || entered) return
        entered = true
        await quota()
      } })
    try {
      if (!recognized) {
        const { prompt } = h.ctx.session
        Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(
          Effect.tap(() => Effect.promise(quota)), Effect.andThen(stage === "interrupted acknowledgement" ? Effect.never : Effect.void)) })
      }
      if (stage !== "stored quota") await waitUntil(() => entered && stored().autonomy.phase === "quota")
      await setImmediate()
      assert.equal(stored().autonomy.attempts, 1)
      assert.equal(h.prompts.length, recognized ? 0 : 1)
    } finally { await h.dispose() }
    advance(61_000)
    const peers = await Promise.all([0, 1].map(() => createMockPluginHarness({ ...options, deliveredMessageID: receipt.messageID })))
    try {
      await waitUntil(() => stored().autonomy.turns === 1, 700)
      await setImmediate()
      const messages = peers.flatMap(p => p.prompts)
      assert.equal(messages.length, 1)
      assert.match(messages[0].text, /cooldown/)
      assert.equal(stored().pendingInstruction, undefined)
      assert.equal(stored().autonomy.phase, "working")
      assert.equal(stored().autonomy.attempts, 1)
      assert.equal(stored().autonomy.retryAt, undefined)
      assert.equal(stored().runs[0].id, receipt.runID)
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const timing of ["before dispatch", "delayed publication", "new execution"]) {
  it(`dates a restored prompt at dispatch and fences old idle (${timing})`, async () => {
    const { sessionID, stored, receipt, options } = await interruptedOpening()
    const session = options.sessions.get(sessionID)!
    const old = DateTime.makeUnsafe(options.now())
    let checked = false, dispatched = 0
    const h = await createMockPluginHarness({ ...options, beforeGoalRead: async () => {
      if (checked) return
      checked = true
      session.time = { busy: old, idle: DateTime.makeUnsafe(options.now()) }
    } })
    try {
      const { prompt } = h.ctx.session
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
        dispatched = options.now()
        if (timing === "delayed publication") session.time = { busy: old, idle: DateTime.makeUnsafe(options.now()) }
        if (timing === "new execution") session.time = { busy: DateTime.makeUnsafe(options.now()), idle: DateTime.makeUnsafe(options.now()) }
        return prompt(i)
      } })
      await waitUntil(() => !stored().pendingInstruction)
      await setImmediate()
      assert.ok(checked && dispatched)
      assert.equal(stored().autonomy.turns, timing === "new execution" ? 1 : 0)
      assert.equal(h.prompts.length, timing === "new execution" ? 2 : 1)
      assert.equal(h.prompts[0].text, receipt.text)
      if (timing !== "new execution") {
        assert.equal(stored().autonomy.since, dispatched - 1)
        await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
        assert.equal(stored().autonomy.turns, 0)
        session.time = { busy: DateTime.makeUnsafe(options.now()) }
        await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
        assert.equal(stored().autonomy.turns, 1)
      }
    } finally { await h.dispose() }
  })
}

for (const timing of ["before dispatch", "before dispatch with work", "during owner lookup", "during owner lookup with work", "after dispatch", "after dispatch with work"])
for (const failures of timing.startsWith("before") ? [0] : [2, 3])
for (const clock of failures ? ["normal", "same millisecond", "slow read"] : ["normal"]) {
  const after = timing.startsWith("after")
  const detail = failures === 3 ? " offline" : ""
  it(`dates an unreadable idle against a refused startup opening (${timing})${detail}${clock === "normal" ? "" : ` ${clock}`}`, async () => {
    const { sessionID, stored, receipt, options } = await interruptedOpening()
    let fixed: number | undefined
    let verifying = false, reads = 0, send!: () => void, finish!: () => void
    const goal = new Promise<void>(resolve => { send = resolve })
    const activity = new Promise<void>(resolve => { finish = resolve })
    const h = await createMockPluginHarness({ ...options, now: () => fixed ?? options.now(), beforeGoalRead: async () => {
      if (!verifying) { verifying = true; await goal }
    } })
    const { get, prompt, context } = h.ctx.session
    let contexts = 0
    let lookingUp = false, release!: () => void
    const owner = new Promise<void>(resolve => { release = resolve })
    const { scan } = h.ctx.storage
    if (timing.startsWith("during")) Object.assign(h.ctx.storage, { scan: (...args: Parameters<typeof scan>) => {
      if (!verifying || lookingUp) return scan(...args)
      lookingUp = true
      return Effect.promise(() => owner).pipe(Effect.andThen(scan(...args)))
    } })
    const attempts: Array<string | undefined> = []
    Object.assign(h.ctx.session, {
      context: (...args: Parameters<typeof context>) => { contexts++; return context(...args) },
      get: (input: Parameters<typeof get>[0]) => {
        if (!verifying || ++reads > failures) return get(input)
        return Effect.promise(() => activity).pipe(Effect.andThen(Effect.fail(new Error("offline"))))
      },
      prompt: (input: Parameters<typeof prompt>[0]) => {
        attempts.push(input.id)
        return Effect.fail(new Error("refused"))
      },
    })
    try {
      await waitUntil(() => verifying)
      if (clock === "same millisecond") fixed = options.now()
      const dispatch = async () => { send(); await waitUntil(() => attempts.length > 0) }
      if (after) await dispatch()
      const idle = Effect.runPromise(h.idleHooks[0]!({ sessionID, background: timing.endsWith("work") ? [{ sessionID }] : [] }))
      // An empty context can settle the hook without reading the session.
      // To span dispatch, hold the owner lookup before that context check.
      if (!failures) await idle
      else await waitUntil(() => lookingUp || reads === 1)
      if (!after) await dispatch()
      release()
      // The final publication check can finish before the idle's session read.
      if (clock === "slow read") await waitUntil(() => contexts >= 4, 600)
      finish()
      await idle
      assert.equal(reads, failures ? 3 : 0)
      await waitUntil(() => stored().status !== "running", 600)
      await setImmediate()
      assert.deepEqual(attempts, [receipt.messageID])
      assert.deepEqual([stored().runs[0].id, h.prompts.length, stored().autonomy.turns], [receipt.runID, 0, 0])
      assert.equal(stored().acknowledgedOpeningID, undefined)
      if (!after || failures === 3) assert.equal(stored().autonomy.backgroundAt, undefined)
      assert.deepEqual([stored().status, stored().runs[0].status, stored().pendingInstruction, h.automations.size],
        after ? ["paused", "running", receipt, 0] : ["idle", "failed", undefined, 1])
    } finally { send(); release(); finish(); await h.dispose() }
  })
}

for (const read of ["session", "context", "session past acknowledgement", "context past acknowledgement"])
for (const reason of ["failure", "quota", "inactivity", "idle"]) {
  it(`rejects pre-dispatch activity when ${read} spans the requeue (${reason})`, async () => {
    const { sessionID, stored, receipt, options } = await interruptedOpening()
    const session = options.sessions.get(sessionID)!
    let verifying = false, reading = false, published = false
    let send!: () => void, finishRead!: () => void, acknowledge!: () => void
    const goal = new Promise<void>(resolve => { send = resolve })
    const activity = new Promise<void>(resolve => { finishRead = resolve })
    const reply = new Promise<void>(resolve => { acknowledge = resolve })
    let scanning = false, releaseScan!: () => void, confirm!: () => void
    const ownership = new Promise<void>(resolve => { releaseScan = resolve })
    const write = new Promise<void>(resolve => { confirm = resolve })
    const h = await createMockPluginHarness({ ...options, beforeGoalRead: async () => {
      if (!verifying) { verifying = true; await goal }
    } })
    const { get, prompt } = h.ctx.session
    const hold = () => Effect.promise(async () => { reading = true; await activity })
    Object.assign(h.ctx.session, {
      get: (input: Parameters<typeof get>[0]) => verifying && !reading && read.startsWith("session")
        ? hold().pipe(Effect.andThen(get(input))) : get(input),
      context: () => Effect.suspend(() => {
        const messages = () => Effect.succeed(published ? [{ type: "user", id: receipt.messageID }] : [])
        return verifying && !reading && read.startsWith("context") ? hold().pipe(Effect.andThen(Effect.suspend(messages))) : messages()
      }),
      prompt: (input: Parameters<typeof prompt>[0]) => prompt(input).pipe(Effect.tap(() =>
        Effect.promise(async () => { published = true; await reply }))),
    })
    try {
      await waitUntil(() => verifying)
      // Hold the ownership check across dispatch. An active context read
      // would itself prevent requeue. Idle first looks up its session owner.
      const { scan, set } = h.ctx.storage
      const acknowledged = read.endsWith("acknowledgement")
      let lookup = reason === "idle"
      Object.assign(h.ctx.storage, {
        scan: (input: Parameters<typeof scan>[0]) => {
          if (lookup) { lookup = false; return scan(input) }
          if (scanning) return scan(input)
          scanning = true
          return Effect.promise(() => ownership).pipe(Effect.andThen(scan(input)))
        },
        set: (...args: Parameters<typeof set>) => acknowledged && published
          ? Effect.promise(() => write).pipe(Effect.andThen(set(...args))) : set(...args),
      })
      const busy = options.now()
      assert.ok(stored().autonomy.openingSince < busy)
      session.time = { busy: DateTime.makeUnsafe(busy), idle: DateTime.makeUnsafe(options.now()) }
      const idle = reason === "idle" && Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [{ sessionID }] }))
      if (reason === "inactivity") await h.emitSessionEvent("session.execution.interrupted", { sessionID, reason })
      else if (!idle) await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: reason === "quota" ? 429 : 400 } })
      await waitUntil(() => scanning)
      send()
      await waitUntil(() => published)
      assert.equal(reading, false)
      if (acknowledged) {
        // Queue confirmation behind the scan, then commit during the native read.
        acknowledge()
        await setImmediate()
      }
      releaseScan()
      await waitUntil(() => reading)
      assert.deepEqual(stored().pendingInstruction, receipt)
      confirm()
      if (acknowledged) {
        await waitUntil(() => !stored().pendingInstruction)
        await setImmediate()
      }
      finishRead()
      await idle
      await setImmediate()
      await setImmediate()
      assert.deepEqual([stored().status, stored().autonomy.phase, stored().autonomy.backgroundAt], ["running", "working", undefined])
      assert.deepEqual(stored().pendingInstruction, acknowledged ? undefined : receipt)
      acknowledge()
      await waitUntil(() => !stored().pendingInstruction)
      await setImmediate()
      assert.deepEqual([stored().runs[0].id, stored().autonomy.turns, h.prompts.map(p => p.text)], [receipt.runID, 0, [receipt.text]])
      assert.ok(busy < stored().autonomy.openingSince)
      session.time = { busy: DateTime.makeUnsafe(options.now()) }
      await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
      assert.equal(stored().autonomy.turns, 1)
    } finally { send(); releaseScan(); confirm(); finishRead(); acknowledge(); await h.dispose() }
  })
}

for (const stage of ["context", "verification", "acknowledgement", "delivered"]) {
  for (const reason of ["failure", "quota", "inactivity", "idle"]) {
    it(`fences earlier execution signals during restored delivery (${stage}, ${reason})`, async () => {
      const { sessionID, stored, receipt, options } = await interruptedOpening()
      const session = options.sessions.get(sessionID)!
      // Even work started after admission can predate the actual requeue.
      session.time = { busy: DateTime.makeUnsafe(options.now()) }
      let entered = false, release!: () => void
      const gate = new Promise<void>(resolve => { release = resolve })
      const hold = async () => { entered = true; await gate }
      const h = await createMockPluginHarness({ ...options, beforeGoalRead: async () => {
        if (stage === "verification" && !entered) await hold()
      } })
      const { context, prompt } = h.ctx.session
      if (stage === "context") Object.assign(h.ctx.session, { context: (i: Parameters<typeof context>[0]) =>
        entered ? context(i) : Effect.promise(hold).pipe(Effect.andThen(context(i))) })
      if (stage === "acknowledgement") Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) =>
        prompt(i).pipe(Effect.tap(() => Effect.promise(hold))) })
      const idle = (owned: boolean) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: owned ? [{ sessionID }] : [] }))
      try {
        await waitUntil(() => stage === "delivered" ? !stored().pendingInstruction : entered)
        if (reason === "idle") {
          await idle(true)
          assert.equal(stored().autonomy.backgroundAt, undefined)
          await idle(false)
        } else {
          session.time.idle = DateTime.makeUnsafe(options.now())
          if (reason === "inactivity") await h.emitSessionEvent("session.execution.interrupted", { sessionID, reason })
          else await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: reason === "quota" ? 429 : 400 } })
          await setImmediate()
          await setImmediate()
        }
        assert.equal(stored().autonomy.phase, "working")
        if (stage !== "delivered") assert.deepEqual(stored().pendingInstruction, receipt)
        release()
        await waitUntil(() => !stored().pendingInstruction)
        await setImmediate()
        assert.equal(stored().autonomy.turns, 0)
        assert.deepEqual(h.prompts.map(p => p.text), [receipt.text])
        session.time = { busy: DateTime.makeUnsafe(options.now()) }
        if (reason === "idle") {
          await idle(false)
          assert.equal(stored().autonomy.turns, 1)
        } else {
          await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "New failure" } })
          await waitUntil(() => stored().status === "idle")
          assert.equal(stored().runs[0].summary, "New failure")
        }
      } finally { release(); await h.dispose() }
    })
  }
}

for (const activity of ["busy", "idle", "failure during verification", "absent"]) {
  it(`keeps the original opening receipt on automatic reload under an independent Goal (${activity})`, async () => {
    let now = Date.now(), entered = false, checks = 0
    const { h } = await setup({ now: () => ++now })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule],
      profiles: { coordinator: { agent: "plan" } } })
    const { prompt } = h.ctx.session
    const recognized = activity !== "absent"
    Object.assign(h.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
      (recognized ? Effect.asVoid(prompt(input)) : Effect.void).pipe(Effect.tap(() => Effect.sync(() => { entered = true })), Effect.andThen(Effect.never)) })
    const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    try { await waitUntil(() => entered) } finally { await h.dispose() }
    const { runID } = await tick
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const receipt = stored().pendingInstruction
    const session = h.sessions.get(sessionID)!
    session.agent = "build"
    session.time = { busy: DateTime.makeUnsafe(++now) }
    if (activity === "idle") session.time.idle = DateTime.makeUnsafe(++now)
    const manual = { id: "independent", objective: "Manual", status: "active" as const, updatedAt: ++now, boot: "manual", rounds: 0, maxRounds: 10 }
    h.goals.set(sessionID, manual)
    const next = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions, goals: h.goals,
      deliveredMessageID: recognized ? receipt.messageID : undefined, now: () => ++now, beforeGoalRead: async () => {
        if (++checks !== 1 || activity !== "failure during verification") return
        session.time!.idle = DateTime.makeUnsafe(++now)
        session.outcome = "failed"
        await next.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "manual failure" } })
        await setImmediate()
      } })
    try {
      await waitUntil(() => stored().status === "paused" || !stored().pendingInstruction, 600)
      await setImmediate()
      assert.deepEqual(stored().pendingInstruction, receipt)
      assert.deepEqual([stored().status, stored().autonomy.phase, next.automations.size], ["paused", "blocked", 0])
      assert.ok(checks >= 1 && checks <= 2)
      assert.equal(session.agent, "build")
      assert.deepEqual(next.goals.get(sessionID), manual)
      assert.deepEqual([next.prompts.length, next.commands.length, next.interruptedSessions.length], [0, 0, 0])
      if (activity === "busy") {
        session.time.idle = DateTime.makeUnsafe(++now)
        session.outcome = "failed"
        await next.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "manual failure" } })
        await setImmediate()
        assert.equal(stored().runs[0].status, "running")
      }
      next.goals.delete(sessionID)
      const { prompt: send } = next.ctx.session
      const ids: Array<string | undefined> = []
      Object.assign(next.ctx.session, { prompt: (input: Parameters<typeof send>[0]) => { ids.push(input.id); return send(input) } })
      await next.callRpc("control", { missionID: id, action: "resume" })
      if (recognized) await waitUntil(() => stored().autonomy.turns === 1 || stored().status !== "running", 600)
      assert.equal(stored().status, "running")
      assert.equal(stored().runs[0].id, runID)
      assert.equal(stored().runs[0].status, "running")
      assert.equal(stored().pendingInstruction, undefined)
      assert.deepEqual(ids, recognized ? [] : [receipt.messageID])
      assert.equal([...h.prompts, ...next.prompts].filter(p => p.text === rule.prompt).length, 1)
      assert.equal(next.automations.size, 1)
    } finally { await next.dispose() }
  })
}

for (const fault of ["manual goal", "agent", "model", "transient goal", "unavailable goal"]) {
  it(`settles a restored opening at the admission boundary (${fault})`, async () => {
    let entered = false, switches = 0, reads = 0
    const { h } = await setup({ now: Date.now, failPrompt: () => { entered = true; return "hang" } })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule],
      profiles: { coordinator: { agent: "plan", model: { providerID: "demo", id: "work" } } } })
    const args = { missionID: id, scheduleID: rule.id }
    const pending = h.callTool("codenomad_mission_tick", args, sessionID)
    try { await waitUntil(() => entered) } finally { await h.dispose() }
    const { runID } = await pending
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const receipt = stored().pendingInstruction
    const manual = { id: "independent", objective: "Manual", status: "active" as const, updatedAt: Date.now(), boot: "manual", rounds: 0, maxRounds: 10 }
    if (fault === "manual goal") h.goals.set(sessionID, manual)
    const session = h.sessions.get(sessionID)!
    if (fault === "model") session.model = { providerID: "demo", id: "other" }
    else session.agent = "build"
    const next = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions, goals: h.goals,
      now: Date.now, failGoalRead: () => ++reads <= (fault === "unavailable goal" ? 6 : fault === "transient goal" ? 2 : 0) })
    try {
      const { switchAgent, switchModel, prompt } = next.ctx.session
      const ids: Array<string | undefined> = []
      Object.assign(next.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => { ids.push(i.id); return prompt(i) },
        switchAgent: (i: Parameters<typeof switchAgent>[0]) => {
          switches++
          return fault === "agent" ? Effect.fail(new Error("refused")) : switchAgent(i)
        },
        switchModel: () => { switches++; return Effect.fail(new Error("refused")) },
      })
      if (fault === "manual goal" || fault === "unavailable goal") {
        await waitUntil(() => stored().status === "paused", 900)
        assert.deepEqual(stored().pendingInstruction, receipt)
        assert.equal(stored().autonomy.phase, "blocked")
        assert.equal(next.automations.size, 0)
        assert.equal(switches, 0)
        assert.equal(session.agent, "build")
        if (fault === "manual goal") assert.deepEqual(next.goals.get(sessionID), manual)
        assert.equal(reads, fault === "manual goal" ? 1 : 6)
        assert.deepEqual([next.prompts.length, next.commands.length, next.interruptedSessions.length], [0, 0, 0])
        next.goals.delete(sessionID)
        await next.callRpc("control", { missionID: id, action: "resume" })
      } else if (fault !== "transient goal") {
        await waitUntil(() => stored().status === "idle", 900)
        assert.equal(switches, 1)
        assert.equal(stored().runs[0].status, "failed")
        assert.equal(stored().pendingInstruction, undefined)
        assert.deepEqual(ids, [])
        Object.assign(next.ctx.session, { switchAgent, switchModel })
        assert.equal((await next.callTool("codenomad_mission_tick", args, sessionID)).outcome, "fired")
        assert.equal(next.prompts.length, 1)
        return
      }
      await waitUntil(() => !stored().pendingInstruction)
      assert.deepEqual(ids, [receipt.messageID])
      assert.deepEqual(next.prompts.map(p => p.text), [rule.prompt])
      assert.equal(stored().runs[0].id, runID)
      assert.equal(stored().runs.length, 1)
    } finally { await next.dispose() }
  })
}

it("keeps the opening activity boundary out of public tool responses", async () => {
  const { h, create } = await setup()
  try {
    const m = await create()
    const doc = [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    doc.autonomy.openingSince = doc.autonomy.since - 10
    const result = await h.callTool("mission_read", { missionID: m.id }, m.sessionID)
    assert.equal(result.mission.autonomy.since, doc.autonomy.since)
    assert.equal(result.mission.autonomy.openingSince, undefined)
    assert.equal(result.tree[0].autonomy.openingSince, undefined)
    assert.ok(doc.autonomy.openingSince)
  } finally { await h.dispose() }
})

for (const owned of [false, true]) {
  it(`restores the idle publication watch after another reload (owned background: ${owned})`, async () => {
    let now = Date.now(), entered = false
    const { h } = await setup({ now: () => ++now, failPrompt: () => { entered = true; return "hang" } })
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
    const pending = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
    try { await waitUntil(() => entered) } finally { await h.dispose() }
    await pending
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const session = h.sessions.get(sessionID)!
    const options = { autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => ++now }
    const first = await createMockPluginHarness(options)
    try {
      const { prompt } = first.ctx.session
      Object.assign(first.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
        prompt(input).pipe(Effect.tap(() => Effect.promise(async () => {
          session.time = { busy: DateTime.makeUnsafe(++now) }
          await Effect.runPromise(first.idleHooks[0]!({ sessionID, background: owned ? [{ sessionID, kind: "shell" }] : [] }))
        }))) })
      await waitUntil(() => !stored().pendingInstruction)
      assert.equal(first.prompts.length, 1)
    } finally { await first.dispose() }
    const second = await createMockPluginHarness(options)
    try {
      await waitUntil(() => second.automations.size === 1)
      await setImmediate()
      session.time!.idle = DateTime.makeUnsafe(++now)
      session.outcome = "succeeded"
      await second.emitSessionIdle(sessionID)
      if (owned) {
        await new Promise(resolve => setTimeout(resolve, 70))
        assert.equal(second.prompts.length, 0)
        await Effect.runPromise(second.idleHooks[0]!({ sessionID, background: [] }))
      }
      await waitUntil(() => stored().autonomy.turns === 1, 700)
      assert.equal(second.prompts.length, 1)
      assert.equal(stored().runs.length, 1)
    } finally { await second.dispose() }
  })
}

for (const stage of ["pause and resume", "pause interruption", "native interruption", "new interruption", "restart and requeue", "restart with stale busy"]) {
  it(`uses the opening execution as the idle boundary after ${stage}`, async () => {
    const accepted = !stage.startsWith("restart")
    let now = Date.now(), entered = false
    const { h } = await setup({ now: () => now })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const m = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
      (accepted ? Effect.asVoid(prompt(input)) : Effect.void).pipe(Effect.tap(() => Effect.sync(() => { entered = true })), Effect.andThen(Effect.never)) })
    const ticking = h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: rule.id }, m.sessionID)
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    try {
      await waitUntil(() => entered)
      if (accepted) {
        const busy = DateTime.makeUnsafe(++now)
        if (stage !== "native interruption") await h.callRpc("control", { missionID: m.id, action: "pause" })
        h.sessions.get(m.sessionID)!.time = { busy, idle: DateTime.makeUnsafe(++now) }
        if (stage.endsWith("interruption")) h.sessions.get(m.sessionID)!.outcome = "interrupted"
        if (stage === "native interruption") {
          now += 2
          await h.emitUserInterrupt(m.sessionID)
          await waitUntil(() => stored().status === "paused")
          assert.equal(h.automations.size, 0)
        }
      }
    } finally { await h.dispose() }
    const { runID } = await ticking
    const messageID = stored().pendingInstruction.messageID
    if (stage === "restart with stale busy") h.sessions.get(m.sessionID)!.time = { busy: DateTime.makeUnsafe(++now) }
    now += accepted ? 10 : 86_400_000
    const options = { autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => now,
      deliveredMessageID: accepted ? messageID : undefined }
    const next = await createMockPluginHarness(options)
    try {
      if (stage === "new interruption") {
        const { context } = next.ctx.session
        Object.assign(next.ctx.session, { context: (input: Parameters<typeof context>[0]) => {
          h.sessions.get(m.sessionID)!.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
          return context(input)
        } })
      }
      if (accepted) await next.callRpc("control", { missionID: m.id, action: "resume" })
      await waitUntil(() => !stored().pendingInstruction)
      if (stage === "new interruption") {
        await waitUntil(() => stored().status === "paused", 600)
        assert.equal(stored().autonomy.turns, 0)
        assert.equal(next.prompts.length, 0)
        assert.equal(next.automations.size, 0)
        return
      }
      if (accepted) await waitUntil(() => stored().autonomy.turns === 1, 600)
      assert.equal(stored().status, "running")
      assert.equal(next.automations.size, 1)
      const peer = await createMockPluginHarness(options)
      try {
        await waitUntil(() => peer.automations.size === 1)
        await setImmediate()
        assert.equal(stored().autonomy.turns, accepted ? 1 : 0)
        assert.equal(peer.prompts.length, 0)
        assert.equal(stored().runs[0].id, runID)
        assert.equal(stored().runs.length, 1)
        assert.equal(next.prompts.length, 1)
        assert.equal(next.prompts[0].text === rule.prompt, !accepted)
      } finally { await peer.dispose() }
    } finally { await next.dispose() }
  })
}

for (const stage of ["opening", "preflight", "quota", "one read", "quota child"]) {
  it(`rechecks a temporarily unavailable admission inventory (${stage})`, async () => {
    let entered = false, scans = 0
    const opening = stage === "opening" || stage === "preflight"
    const { h, create } = await setup({ now: Date.now, failPrompt: () => { entered = true; return opening ? "hang" : false } })
    const parentID = stage === "quota child" ? (await create()).id : undefined
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID, schedules: [rule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    try {
      await waitUntil(() => entered)
      if (!opening) {
        await tick
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429, message: "Busy" } })
        await waitUntil(() => stored().autonomy.phase === "quota")
        stored().autonomy.retryAt = Date.now() - 1
      }
    } finally { await h.dispose() }
    const { runID } = await tick
    const receipt = stored().pendingInstruction
    let armed = false
    const next = await createMockPluginHarness({ autonomous: true, storageData: h.storageData, sessions: h.sessions,
      now: Date.now, reconcileRetryDelayMs: 10, failStorageScan: () => {
        if (!armed) return false
        const skip = stage === "opening" ? 1 : 0
        return ++scans > skip && scans <= skip + (stage === "one read" ? 1 : 2)
      } })
    try {
      const { get, context, prompt } = next.ctx.session
      let sentID: string | undefined
      Object.assign(next.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => {
          if (!opening && input.sessionID === sessionID) armed = true
          return get(input)
        },
        context: (input: Parameters<typeof context>[0]) => { armed = true; return context(input) },
        prompt: (input: Parameters<typeof prompt>[0]) => { sentID = input.id; return prompt(input) },
      })
      await waitUntil(() => stored().autonomy.phase === "working" && !stored().pendingInstruction, 900)
      assert.ok(scans >= 2)
      assert.equal(stored().runs[0].id, runID)
      assert.equal(stored().autonomy.turns, opening ? 0 : 1)
      assert.equal(next.prompts.filter(p => p.sessionID === sessionID).length, 1)
      if (opening) assert.equal(sentID, receipt.messageID)
    } finally { await next.dispose() }
  })
}

for (const reason of ["inactivity", "quota", "user", "provider", "peer quota", "startup quota", "admission quota"]) {
  it(`prioritizes the detailed execution event during idle confirmation (${reason})`, async () => {
    let now = Date.now(), entered = false, reads = 0
    const { h } = await setup({ now: () => ++now })
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, schedules: [calendarRule] })
    await h.dispose()
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const session = h.sessions.get(sessionID)!
    session.time = { busy: DateTime.makeUnsafe(++now) }
    const options = { autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => ++now }
    const next = await createMockPluginHarness(options)
    const { get } = next.ctx.session
    let release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    Object.assign(next.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
      if (++reads !== (reason === "startup quota" ? 1 : reason === "admission quota" ? 3 : 2)) return get(input)
      entered = true
      return Effect.promise(() => gate).pipe(Effect.andThen(get(input)))
    } })
    const peer = reason === "peer quota" ? await createMockPluginHarness({ ...options, skipStartupReconcile: true }) : next
    try {
      if (reason === "admission quota") {
        await waitUntil(() => reads === 1)
        session.time.idle = DateTime.makeUnsafe(++now)
      }
      await waitUntil(() => entered)
      session.time.idle = DateTime.makeUnsafe(++now)
      const quota = reason.endsWith("quota")
      session.outcome = quota || reason === "provider" ? "failed" : "interrupted"
      if (session.outcome === "failed") {
        await peer.emitSessionEvent("session.execution.failed", { sessionID, error: { status: quota ? 429 : 400, message: "Rejected" } })
      } else await peer.emitSessionEvent("session.execution.interrupted", { sessionID, reason })
      await setImmediate()
      release()
      await waitUntil(() => stored().autonomy.phase !== "working")
      const doc = stored()
      assert.equal(doc.status, quota ? "running" : reason === "user" ? "paused" : "idle")
      assert.equal(doc.runs[0].status, quota || reason === "user" ? "running" : "failed")
      if (quota) assert.equal(doc.autonomy.attempts, 1)
      if (reason === "provider") assert.equal(doc.runs[0].summary, "Rejected")
      assert.equal(next.prompts.length, 0)
    } finally { release(); await next.dispose(); if (peer !== next) await peer.dispose() }
  })
}

for (const fault of ["agent", "model", "manual goal", "unavailable", "one-time"]) {
  it(`settles a refused continuation profile without overriding admission safeguards (${fault})`, async () => {
    const { h, idle, read } = await setup()
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true,
        schedules: fault === "one-time" ? [] : [calendarRule] })
      const coordinator = fault === "model" ? { model: { providerID: "demo", id: "work" } } : { agent: "build" }
      await h.callRpc("update", { missionID: id, profiles: { coordinator } })
      let attempts = 0
      const refuse = () => { attempts++; return Effect.fail(new Error("refused")) }
      const { switchAgent, switchModel } = h.ctx.session
      Object.assign(h.ctx.session, { switchAgent: refuse, switchModel: refuse })
      if (fault === "manual goal") h.goals.set(sessionID, {
        id: "independent", objective: "Manual", status: "active", updatedAt: Date.now(), boot: "manual", rounds: 0, maxRounds: 10,
      })
      if (fault === "unavailable") Object.assign(h.ctx.session, { get: () => Effect.fail(new Error("offline")) })
      await idle(sessionID)
      const doc = await read(id)
      const failed = fault === "agent" || fault === "model"
      assert.equal(doc.status, failed ? "idle" : "paused")
      assert.equal(doc.runs[0].status, failed ? "failed" : "running")
      assert.equal(attempts, failed || fault === "one-time" ? 1 : 0)
      assert.equal(h.prompts.length, 1)
      assert.equal(h.automations.size, failed ? 1 : 0)
      if (failed) {
        Object.assign(h.ctx.session, { switchAgent, switchModel })
        assert.equal((await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)).outcome, "fired")
      }
    } finally { await h.dispose() }
  })
}

for (const completion of ["before receipt", "after receipt", "another Location", "during Resume", "foreign work"]) {
  it(`preserves background ownership through opening delivery (${completion})`, async () => {
    let now = Date.now(), entered = false
    const { h } = await setup({ now: () => ++now, failPrompt: () => { entered = true; return "hang" } })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
    const ticking = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    try {
      await waitUntil(() => entered)
      if (completion === "during Resume") await h.callRpc("control", { missionID: id, action: "pause" })
    } finally { await h.dispose() }
    const { runID } = await ticking
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const options = { autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => ++now }
    const next = await createMockPluginHarness(options)
    const finish = (target: typeof next) => Effect.runPromise(target.idleHooks[0]!({ sessionID, background: [] }))
    const { prompt } = next.ctx.session
    const session = h.sessions.get(sessionID)!
    Object.assign(next.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
      prompt(input).pipe(Effect.tap(() => Effect.promise(async () => {
        session.time = { busy: DateTime.makeUnsafe(++now) }
        const background = [{ sessionID: completion === "foreign work" ? "ses_other" : sessionID, kind: "shell" }]
        await Effect.runPromise(next.idleHooks[0]!({ sessionID, background }))
        session.time.idle = DateTime.makeUnsafe(++now)
        if (completion === "before receipt") await finish(next)
      }))) })
    const peers = [next]
    try {
      if (completion === "during Resume") await next.callRpc("control", { missionID: id, action: "resume" })
      await waitUntil(() => !stored().pendingInstruction)
      if (completion !== "before receipt" && completion !== "foreign work") {
        if (completion === "another Location") peers.push(await createMockPluginHarness(options))
        await setImmediate()
        assert.ok(stored().autonomy.backgroundAt)
        assert.equal(stored().autonomy.turns, 0)
        assert.deepEqual(peers.flatMap(p => p.prompts.map(row => row.text)), [rule.prompt])
        await finish(peers.at(-1)!)
      }
      await waitUntil(() => stored().autonomy.turns === 1, 600)
      await setImmediate()
      assert.equal(stored().autonomy.backgroundAt, undefined)
      assert.equal(stored().runs[0].id, runID)
      assert.equal(stored().runs.length, 1)
      assert.equal(peers.flatMap(p => p.prompts).length, 2)
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const change of ["same execution", "new execution", "different parent", "idle", "persistent refusal"]) {
  it(`limits worker interruption recovery to the reserved execution (${change})`, async () => {
    const { h, idle, read } = await setup()
    try {
      const m = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, schedules: [calendarRule] })
      const sid = "ses_worker"
      const busy = DateTime.makeUnsafe(Date.now())
      h.sessions.set(sid, { id: sid, title: "Worker", projectID: m.projectID, parentID: m.sessionID, time: { busy } })
      await h.callTool("mission_task", { action: "create", key: "w", status: "running", sessionID: sid }, m.sessionID)
      let attempts = 0
      Object.assign(h.ctx.session, { interrupt: () => Effect.sync(() => {
        attempts++
        const worker = h.sessions.get(sid)!
        if (change === "different parent") worker.parentID = "ses_other"
        if (change === "new execution") worker.time = { busy: DateTime.makeUnsafe(Date.now() + 100) }
        if (change === "idle") worker.time = { busy, idle: DateTime.makeUnsafe(Date.now() + 100) }
        return { interrupted: change !== "persistent refusal" && attempts > 1 }
      }) })
      for (let i = 0; i < 6; i++) await idle(m.sessionID)
      const after = await read(m.id)
      assert.equal(after.status, "idle")
      assert.equal(after.nodes[0].status, "cancelled")
      assert.equal(after.runs[0].status, "failed")
      assert.equal(attempts, change === "same execution" || change === "persistent refusal" ? 2 : 1)
      assert.equal(h.automations.size, 1)
    } finally { await h.dispose() }
  })
}

for (const recognized of [false, true]) {
  it(`restores a paused branch after unloading during the Resume Goal read (recognized: ${recognized})`, async () => {
    let entered = false, resuming = false, now = Date.now()
    const { h } = await setup({ now: () => ++now, failGoalRead: () => {
      if (!resuming) return false
      entered = true
      return "hang"
    } })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const parent = await h.callRpc("create", { title: "Parent", objective: "Verify", schedules: [rule] })
    const child = await h.callRpc("create", { title: "Child", objective: "Check", parentID: parent.id, start: true, schedules: [calendarRule] })
    const stored = (id: string) => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) =>
      (recognized ? Effect.asVoid(prompt(input)) : Effect.void).pipe(Effect.tap(() => Effect.sync(() => { entered = true })), Effect.andThen(Effect.never)) })
    const tick = h.callTool("codenomad_mission_tick", { missionID: parent.id, scheduleID: rule.id }, parent.sessionID)
    await waitUntil(() => entered)
    await h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
    await tick
    const before = structuredClone(stored(parent.id)), pausedChild = structuredClone(stored(child.id))
    const receipt = before.pendingInstruction
    assert.ok(receipt)
    if (recognized) Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: receipt.messageID }]) })
    entered = false
    resuming = true
    const resume = h.callRpc("control", { missionID: parent.id, action: "resume" })
    try { await waitUntil(() => entered) } finally { await h.dispose() }
    await assert.rejects(resume, { data: { code: "conflict" } })
    const next = await createMockPluginHarness({ autonomous: true, now: () => ++now, storageData: h.storageData, sessions: h.sessions,
      deliveredMessageID: recognized ? receipt.messageID : undefined })
    try {
      await setImmediate()
      assert.equal(stored(parent.id).status, "paused")
      assert.deepEqual(stored(parent.id).autonomy, before.autonomy)
      assert.deepEqual(stored(parent.id).pendingInstruction, receipt)
      assert.deepEqual(stored(parent.id).runs, before.runs)
      assert.equal(stored(parent.id).gracefulPause, true)
      assert.deepEqual(stored(child.id), pausedChild)
      assert.equal(next.automations.size, 0)
      assert.equal(next.prompts.length, 0)
      const { prompt: send } = next.ctx.session
      const ids: Array<string | undefined> = []
      Object.assign(next.ctx.session, { prompt: (input: Parameters<typeof send>[0]) => {
        if (input.sessionID === parent.sessionID) ids.push(input.id)
        return send(input)
      } })
      await next.callRpc("control", { missionID: parent.id, action: "resume" })
      assert.deepEqual(ids, recognized ? [] : [receipt.messageID])
      assert.deepEqual(next.prompts.map(p => p.sessionID), recognized ? [child.sessionID] : [parent.sessionID, child.sessionID])
      assert.equal(stored(parent.id).pendingInstruction, undefined)
      assert.equal(stored(child.id).status, "running")
      assert.equal(next.automations.size, 2)
    } finally { await next.dispose() }
  })
}

it("disposing the plugin mid-resume restores the paused parent without mutating descendants or leaking Automations", async () => {
  let hangResume = false
  let entered = false
  const h = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    failPrompt: () => {
      if (!hangResume) return false
      entered = true
      return "hang"
    },
  })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check", start: true, schedules: [
      { id: "check", enabled: true, name: "Check", kind: "mission", trigger: { type: "every", every: "1 hour" } },
    ] })
    const child = await h.callRpc("create", { parentID: root.id, title: "Child", objective: "Check" })
    await h.callRpc("control", { missionID: root.id, action: "pause" })
    assert.equal(h.automations.size, 0)
    hangResume = true
    const resuming = h.callRpc("control", { missionID: root.id, action: "resume" })
    await waitUntil(() => entered)
    await h.dispose()
    await resuming
    const storedRoot = [...h.storageData.values()].find(d => (d as any)?.id === root.id) as any
    const storedChild = [...h.storageData.values()].find(d => (d as any)?.id === child.id) as any
    assert.equal(storedRoot.status, "paused")
    assert.equal(storedRoot.autonomy.phase, "interrupted")
    assert.equal(storedChild.status, "paused")
    assert.equal(storedChild.autonomy.phase, "interrupted")
    assert.equal(h.automations.size, 0)
  } finally { await h.dispose() }
})

for (const outcome of ["failed", "completed"]) {
  it(`serializes shells and closes the active coordinator in mixed history (${outcome})`, async () => {
    let commands = 0
    const { h, read } = await setup({ runShell: async () => { commands++; return { exitCode: 0, output: "ok" } } })
    try {
      h.sessions.set("ses_goal", { id: "ses_goal", title: "Parent", projectID: "prj_demo" })
      const parent = await h.callRpc("create", { title: "Parent", objective: "Watch", sessionID: "ses_goal" })
      const m = await h.callRpc("create", { parentID: parent.id, title: "Mixed", objective: "Check", start: true, schedules: [
        calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" },
      ] })
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sh" }, m.sessionID)
      assert.equal((await tick()).outcome, "skipped")
      assert.equal(commands, 0)
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
      // Imported history can contain a finished command after the active coordinator.
      const shell = { id: "run_shell", trigger: "schedule", scheduleID: "sh", shell: true, status: "completed",
        startedAt: m.runs[0].startedAt, endedAt: m.runs[0].startedAt, summary: "ok" }
      stored().runs.push(shell)
      if (outcome === "failed") {
        await h.callRpc("create", { parentID: parent.id, title: "Sibling", objective: "Check" })
        const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, parent.sessionID)
        assert.ok(wait.waitingForChildren)
        await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 400, message: "Rejected" } })
        await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.id === parent.id && (d as any).nodes[0].status === "failed"))
        assert.equal((await read(parent.id)).nodes[0].summary, "Rejected")
      } else {
        const api = h.ctx.experimental.automation, { list } = api
        let release!: () => void, entered = false
        const gate = new Promise<void>(resolve => { release = resolve })
        Object.assign(api, { list: (...args: Parameters<typeof list>) => {
          Object.assign(api, { list })
          entered = true
          return Effect.promise(() => gate).pipe(Effect.andThen(list(...args)))
        } })
        const pending = tick()
        try {
          await waitUntil(() => entered)
          await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID)
        } finally { release() }
        assert.equal((await pending).outcome, "skipped")
        assert.equal(commands, 0)
      }
      const after = await read(m.id)
      assert.equal(after.status, "idle")
      assert.equal(after.runs[0].status, outcome)
      assert.equal(after.runs[0].summary, outcome === "failed" ? "Rejected" : "Done")
      assert.ok(after.runs[0].endedAt)
      assert.deepEqual(after.runs[1], shell)
      assert.equal((await tick()).outcome, "fired")
      assert.equal(commands, 1)
    } finally { await h.dispose() }
  })
}

for (const failures of [1, 2]) it(`settles an overdue quota after unavailable activity reads (${failures})`, async () => {
  const { h } = await setup({ now: Date.now })
  const m = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, schedules: [calendarRule] })
  const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
  try {
    await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 429, message: "Busy" } })
    await waitUntil(() => stored().autonomy.phase === "quota")
  } finally { await h.dispose() }
  stored().autonomy.retryAt = Date.now() - 1
  let reads = 0
  const next = await createMockPluginHarness({ autonomous: true, now: Date.now, storageData: h.storageData, sessions: h.sessions,
    reconcileRetryDelayMs: 10, failSessionGet: id => id === m.sessionID && ++reads <= failures })
  try {
    await waitUntil(() => stored().status !== "running" || next.prompts.length > 0, 6500)
    if (failures === 1) {
      assert.equal(stored().autonomy.phase, "working")
      assert.equal(next.prompts.length, 1)
      assert.equal(stored().runs.length, 1)
      return
    }
    assert.equal(reads, 2)
    assert.equal(stored().status, "idle")
    assert.equal(stored().runs[0].status, "failed")
    assert.equal(next.prompts.length, 0)
    assert.equal(next.automations.size, 1)
    const tick = await next.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: calendarRule.id }, m.sessionID)
    assert.equal(tick.outcome, "fired")
    assert.equal(next.prompts.length, 1)
  } finally { await next.dispose() }
})

for (const stage of ["ready", "transient", "second hook", "session read", "persistent", "one time", "child",
  "peer", "lost receipt", "paused", "new deadline", "busy again", "stalled"]) {
  it(`rechecks an overdue quota after the busy execution returns to idle (${stage})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, create, idle } = await setup({ now })
    const parentID = stage === "child" ? (await create()).id : undefined
    const scheduled = stage !== "one time"
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID,
      start: true, schedules: scheduled ? [calendarRule] : [] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    try {
      if (stage === "stalled") for (let i = 0; i < 5; i++) await idle(sessionID)
      await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
      await waitUntil(() => stored().autonomy.phase === "quota")
    } finally { await h.dispose() }
    const before = structuredClone(stored())
    time = before.autonomy.retryAt
    const session = h.sessions.get(sessionID)!
    session.time = { busy: DateTime.makeUnsafe(now()) }
    let reads = 0, activity = 0, writes = 0, deliveries = 0
    const persistent = stage === "persistent" || stage === "one time"
    const competing = stage === "peer" || stage === "lost receipt"
    const failures = persistent || competing ? 4 : stage === "ready" || stage === "session read" ? 0 : 2
    const reload = () => createMockPluginHarness({ autonomous: true, sessions: h.sessions, storageData: h.storageData,
      now, reconcileRetryDelayMs: 40,
      failSynthetic: () => { deliveries++; return false },
      failStorageSet: key => stage === "lost receipt" && deliveries > 0 && key.endsWith("/" + id) && ++writes <= 2,
      failSessionGet: sid => sid === sessionID && ++activity > 1 && stage === "session read" && activity <= 3,
      failGoalRead: sid => sid === sessionID && ++reads <= failures })
    const next = await reload()
    const peers = [next]
    const sent = () => peers.flatMap(p => p.prompts.filter(row => row.sessionID === sessionID))
    const hook = (host = next) => Effect.runPromise(host.idleHooks[0]!({ sessionID, background: [] }))
    try {
      if (competing) peers.push(await reload())
      await waitUntil(() => activity >= peers.length && peers.every(p => p.automations.size === Number(scheduled)))
      await setImmediate()
      assert.equal(sent().length, 0)
      for (const host of peers) await hook(host)
      if (stage !== "ready") {
        assert.equal(reads, stage === "session read" ? 0 : 2 * peers.length)
        assert.equal(stored().autonomy.phase, "quota")
        assert.equal(stored().autonomy.turns, before.autonomy.turns)
        assert.equal(sent().length, 0)
      }
      session.time!.idle = DateTime.makeUnsafe(now())
      session.outcome = "succeeded"
      await next.emitSessionIdle(sessionID)
      if (stage === "paused") await next.callRpc("control", { missionID: id, action: "pause", graceful: true })
      if (stage === "new deadline") await next.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
      if (stage === "busy again") session.time = { busy: DateTime.makeUnsafe(now()) }
      if (stage === "second hook") {
        await hook()
        assert.equal(reads, 2)
        assert.equal(sent().length, 0)
      }
      if (stage === "paused" || stage === "new deadline" || stage === "busy again") {
        await new Promise(resolve => setTimeout(resolve, 95))
        assert.equal(sent().length, 0)
        assert.equal(reads, 2)
        if (stage === "paused") return assert.equal(stored().status, "paused")
        if (stage === "new deadline") return assert.ok(stored().autonomy.retryAt > time)
        await hook()
      }
      await waitUntil(() => stored().status !== "running" || stored().autonomy.phase === "working", 600)
      assert.equal(stored().runs[0].id, before.runs[0].id)
      assert.equal(stored().autonomy.attempts, 1)
      assert.equal(stored().autonomy.retryAt, undefined)
      if (persistent || stage === "stalled") {
        assert.equal(sent().length, 0)
        assert.equal(reads, persistent ? 4 : 3)
        assert.equal(stored().status, scheduled ? "idle" : "paused")
        assert.equal(stored().autonomy.phase, persistent ? "error" : "stalled")
        if (scheduled) {
          assert.equal(stored().runs[0].status, "failed")
          const tick = await next.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
          assert.equal(tick.outcome, "fired")
          assert.equal(sent().length, 1)
        }
      } else {
        if (competing) await new Promise(resolve => setTimeout(resolve, 95))
        if (stage === "lost receipt") assert.ok(writes > 2)
        assert.equal(reads, failures + 1)
        assert.equal(sent().length, 1)
        assert.equal(stored().autonomy.turns, 1)
        assert.equal(stored().autonomy.phase, "working")
      }
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const timing of ["before hook", "between", "after publication", "reload before deadline", "reload after deadline",
  "peers", "fallback", "read failed", "child", "old background", "later quota", "new deadline", "new turn",
  "new pass", "new execution", "paused", "interrupt"]) {
  it(`settles only the quota deadline that observed a busy execution (${timing})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, create, idle } = await setup({ now })
    const parentID = timing === "child" ? (await create()).id : undefined
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID,
      start: true, schedules: [calendarRule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const session = h.sessions.get(sessionID)!
    const quota = (host: typeof h) => host.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
    try {
      await idle(sessionID)
      if (timing === "old background") {
        await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [{ sessionID, kind: "shell" }] }))
      }
      await quota(h)
      await waitUntil(() => stored().autonomy.phase === "quota")
    } finally { await h.dispose() }
    const runID = stored().runs[0].id
    const deadline = stored().autonomy.retryAt
    time = deadline - 120
    session.time = { busy: DateTime.makeUnsafe(now()) }
    let reads = 0
    const peers: (typeof h)[] = []
    const reload = async () => {
      const peer = await createMockPluginHarness({ autonomous: true, sessions: h.sessions, storageData: h.storageData, now,
        failSessionGet: sid => sid === sessionID && ++reads === 2 && timing === "read failed" })
      peers.push(peer)
      await waitUntil(() => peer.automations.size === 1)
      return peer
    }
    const hook = (host: typeof h) => Effect.runPromise(host.idleHooks[0]!({ sessionID, background: [] }))
    const sent = () => peers.flatMap(p => p.prompts.filter(row => row.sessionID === sessionID))
    const publish = async (host: typeof h) => {
      session.time!.idle = DateTime.makeUnsafe(now())
      session.outcome = "succeeded"
      if (timing !== "fallback") await host.emitSessionIdle(sessionID)
    }
    try {
      let peer = await reload()
      if (timing === "peers") await reload()
      if (timing !== "before hook") await hook(peer)
      if (timing === "after publication") await publish(peer)
      assert.equal(sent().length, 0)
      time = deadline
      if (timing === "reload before deadline") {
        await peer.dispose()
        peer = await reload()
      }
      await waitUntil(() => reads >= (timing === "peers" ? 2 : 1), 600)
      await setImmediate()
      if (timing === "reload after deadline") {
        await peer.dispose()
        peer = await reload()
        await waitUntil(() => reads >= 2, 600)
      }
      if (timing === "before hook") await hook(peer)
      if (timing === "paused") await peer.callRpc("control", { missionID: id, action: "pause", graceful: true })
      if (timing === "interrupt") await peer.emitUserInterrupt(sessionID)
      if (timing === "new deadline") await quota(peer)
      if (timing === "later quota") stored().autonomy.retryAt = deadline - 1
      if (timing === "new pass") stored().runs[0].id = "replacement"
      if (timing === "new turn") stored().autonomy.turns++
      if (timing === "new execution") session.time = { busy: DateTime.makeUnsafe(now()) }
      if (timing !== "after publication") await publish(peer)
      if (timing === "peers") await publish(peers[1]!)
      if (timing.startsWith("new ") || timing === "later quota" || timing === "paused" || timing === "interrupt") {
        await new Promise(resolve => setTimeout(resolve, 70))
        assert.equal(sent().length, 0)
        if (timing === "new deadline") assert.ok(stored().autonomy.retryAt > deadline)
        if (timing === "paused" || timing === "interrupt") assert.equal(stored().status, "paused")
        return
      }
      await waitUntil(() => stored().autonomy.phase === "working", 600)
      await peer.emitSessionIdle(sessionID)
      await new Promise(resolve => setTimeout(resolve, 55))
      assert.deepEqual(sent().map(p => (p as any).metadata), [{ missionID: id, runID, turn: 2 }])
      assert.equal(stored().autonomy.retryAt, undefined)
      assert.equal(stored().autonomy.attempts, 1)
      assert.equal(stored().autonomy.turns, 2)
      await peer.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      const tick = await peer.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      assert.equal(tick.outcome, "fired")
      assert.notEqual(tick.runID, runID)
    } finally { for (const host of peers) await host.dispose() }
  })
}

for (const fault of ["lost reservation reply", "restore refused"]) {
  it(`repairs a child quota reservation without replaying delivery (${fault})`, async () => {
    const { h, create } = await setup({ now: Date.now })
    const parent = await create()
    const { sessionID, id } = await h.callRpc("create", { title: "Check", objective: "Verify",
      parentID: parent.id, start: true, schedules: [calendarRule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    try {
      await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429, message: "Busy" } })
      await waitUntil(() => stored().autonomy.phase === "quota")
    } finally { await h.dispose() }
    let failed = false, checks = 0
    stored().autonomy.retryAt = Date.now() + 50
    const options = { autonomous: true, now: Date.now, storageData: h.storageData, sessions: h.sessions, reconcileRetryDelayMs: 10 }
    const active = await createMockPluginHarness({ ...options,
      failGoalRead: sid => sid === sessionID && fault === "restore refused" && ++checks <= 2 })
    try {
      const { set } = active.ctx.storage
      Object.assign(active.ctx.storage, { set: (...args: Parameters<typeof set>) => {
        const phase = (args[1] as any)?.autonomy?.phase
        if (failed || !args[0].endsWith(`/${id}`) || (fault === "restore refused" ? !checks || phase !== "quota" : phase !== "working")) return set(...args)
        failed = true
        const error = Effect.fail(new Error("receipt unavailable"))
        return fault === "restore refused" ? error : set(...args).pipe(Effect.andThen(error))
      } })
      await waitUntil(() => failed && active.prompts.some(p => p.sessionID === sessionID), 700)
      const peer = await createMockPluginHarness(options)
      try {
        await waitUntil(() => peer.automations.size === 1)
        await setImmediate()
        assert.equal(stored().autonomy.turns, 1)
        assert.equal(stored().autonomy.retryAt, undefined)
        assert.equal([...active.prompts, ...peer.prompts].filter(p => p.sessionID === sessionID).length, 1)
      } finally { await peer.dispose() }
    } finally { await active.dispose() }
  })
}

for (const mode of ["none", "one write", "two writes", "another Location", "edited", "later idle", "child notice", "accounted"]) {
  it(`recovers an accepted ordinary continuation without another delivery (${mode})`, async () => {
    let now = Date.now(), writes = 0, deliveries = 0, armed = false
    const failures = mode === "none" ? 0 : mode === "one write" ? 1 : 2
    const options = { autonomous: true, now: () => ++now,
      failSynthetic: () => { deliveries++; return false },
      failStorageSet: (key: string) => armed && deliveries === 1 && key.endsWith(`/${id}`) && ++writes <= failures }
    const { h, idle } = await setup(options)
    const { id, sessionID, runs } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, schedules: [calendarRule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const reload = () => createMockPluginHarness({ ...options, storageData: h.storageData, sessions: h.sessions })
    const peers = [h]
    try {
      const session = h.sessions.get(sessionID)!
      if (mode === "child notice") {
        const child = await h.callRpc("create", { title: "Child", objective: "Verify", parentID: id })
        await idle(sessionID)
        armed = true
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID).catch(() => undefined)
      } else {
        session.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
        armed = true
        await idle(sessionID)
      }
      assert.equal(deliveries, 1)
      if (failures === 2) {
        assert.equal(writes, 2)
        assert.equal(stored().autonomy.turns, 0)
      }
      if (mode === "edited") await h.callRpc("update", { missionID: id, title: "Updated" })
      if (mode === "accounted") {
        await h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
          tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
        await waitUntil(() => stored().autonomy.tokens === 10)
      }
      if (mode === "later idle") session.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
      if (mode !== "another Location") await h.dispose()
      const next = await reload()
      peers.push(next)
      await waitUntil(() => next.automations.size === 1 && stored().autonomy.turns > 0, 700)
      await setImmediate()
      const expected = mode === "later idle" ? 2 : 1
      assert.equal(deliveries, expected)
      assert.equal(stored().autonomy.turns, expected)
      assert.equal(stored().autonomy.stalls, expected - 1)
      assert.ok(stored().autonomy.progress)
      if (mode === "accounted") assert.deepEqual([stored().autonomy.tokens, stored().autonomy.cost], [10, 0.1])
      assert.equal(stored().autonomy.phase, "working")
      assert.equal(stored().runs[0].id, runs[0].id)
      const turns = peers.flatMap(p => p.prompts.map(row => (row as any).metadata?.turn).filter(Boolean))
      assert.deepEqual(turns, expected === 1 ? [1] : [1, 2])
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const stage of ["busy", "one write", "two writes", "reload", "idle before repair"]) {
  it(`two quota timers deliver once despite a lost write (${stage})`, async () => {
    const { h, create } = await setup({ now: Date.now })
    const m = await create()
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    try {
      await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 429, message: "Busy" } })
      await waitUntil(() => stored().autonomy.phase === "quota")
    } finally { await h.dispose() }
    let deliveries = 0, writes = 0
    const deadline = Date.now() + 120
    stored().autonomy.retryAt = deadline
    const options: MockHarnessOptions = {
      autonomous: true, storageData: h.storageData, sessions: h.sessions, now: Date.now,
      failSynthetic: () => {
        if (stage === "busy") h.sessions.get(m.sessionID)!.time = { busy: DateTime.makeUnsafe(Date.now()) }
        deliveries++
        return false
      },
      failStorageSet: key => deliveries > 0 && key.endsWith(`/${m.id}`) && ++writes <= (stage === "one write" ? 1 : 2),
    }
    const a = await createMockPluginHarness(options)
    if (stage === "reload" || stage === "idle before repair") {
      try {
        await waitUntil(() => writes === 2)
        if (stage === "idle before repair") await Effect.runPromise(a.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
      } finally { await a.dispose() }
    }
    const b = await createMockPluginHarness(options)
    try {
      await waitUntil(() => writes > 0 && Date.now() > deadline + 60)
      assert.equal(deliveries, stage === "idle before repair" ? 2 : 1)
      assert.equal(stored().autonomy.phase, "working")
      assert.equal(stored().autonomy.turns, deliveries)
    } finally { await a.dispose(); await b.dispose() }
  })
}

for (const stage of ["failure", "quota", "inactivity", "earlier", "later", "replacement", "paused", "persistent"]) {
  it(`recovers a terminal after three failed session reads (${stage})`, async () => {
    let time = Date.now(), reads = 0, armed = false
    const now = () => ++time
    const { h, read } = await setup({ now, reconcileRetryDelayMs: 35,
      failSessionGet: () => armed && (++reads <= 3 || stage === "persistent") })
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const session = h.sessions.get(sessionID)!
      const prior = DateTime.makeUnsafe(now())
      const { runID } = await tick()
      session.time = { busy: stage === "earlier" ? prior : DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      session.outcome = stage === "inactivity" ? "interrupted" : "failed"
      armed = true
      if (stage === "inactivity") await h.emitSessionEvent("session.execution.interrupted", { sessionID, reason: stage })
      else await h.emitSessionEvent("session.execution.failed", { sessionID, error: {
        status: stage === "quota" ? 429 : 400, message: "Provider rejected",
      } })
      await waitUntil(() => reads === 3)
      if (stage === "later") session.time = { busy: DateTime.makeUnsafe(now()) }
      if (stage === "replacement") {
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        assert.equal((await tick()).outcome, "fired")
      }
      if (stage === "paused") await h.callRpc("control", { missionID: id, action: "pause", graceful: true })
      if (["failure", "quota", "inactivity"].includes(stage)) {
        await waitUntil(() => stored().autonomy.phase !== "working", 700)
        const doc = await read(id)
        assert.equal(doc.runs[0].id, runID)
        if (stage === "quota") {
          assert.equal(doc.autonomy.phase, "quota")
          assert.equal(doc.autonomy.attempts, 1)
          assert.equal(h.prompts.length, 1)
        } else {
          assert.equal(doc.status, "idle")
          assert.equal(doc.runs[0].status, "failed")
          assert.match(doc.runs[0].summary, stage === "failure" ? /Provider rejected/ : /inactivity/)
          assert.equal((await tick()).outcome, "fired")
        }
      } else {
        await new Promise(resolve => setTimeout(resolve, 155))
        assert.equal(stored().status, stage === "paused" ? "paused" : "running")
        assert.equal(stored().runs.at(-1).status, "running")
        assert.equal(stored().autonomy.turns, 0)
        if (stage === "persistent") assert.ok(reads <= 5)
      }
    } finally { await h.dispose() }
  })
}

it("retains a detailed terminal across a requeue acknowledgement and three failed reads", async () => {
  const { sessionID, stored, options } = await interruptedOpening()
  let armed = false, reads = 0
  const h = await createMockPluginHarness({ ...options, reconcileRetryDelayMs: 35, failSessionGet: () => armed && ++reads <= 3 })
  const { prompt } = h.ctx.session
  Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.tap(() => Effect.promise(async () => {
    const session = h.sessions.get(sessionID)!
    session.time = { busy: DateTime.makeUnsafe(options.now()), idle: DateTime.makeUnsafe(options.now()) }
    session.outcome = "failed"
    armed = true
    await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429, message: "Quota" } })
    await waitUntil(() => reads === 3)
  }))) })
  try {
    await waitUntil(() => !stored().pendingInstruction && stored().autonomy.phase !== "working", 700)
    assert.equal(stored().autonomy.phase, "quota")
    assert.equal(stored().autonomy.attempts, 1)
    assert.equal(stored().runs[0].status, "running")
    assert.equal(h.prompts.length, 1)
  } finally { await h.dispose() }
})

const missingProofs = ["other", "absent"]
const openingProofs = ["visible", "delayed", "unavailable once", ...missingProofs, "ack", "previous failure", "writes"]
for (const mode of ["startup", "graceful", "immediate"]) for (const proof of mode === "immediate" ? missingProofs : openingProofs) {
  const resume = mode !== "startup"
  it(`confirms a restored opening after a lost reply (Resume: ${mode === "immediate" ? mode : resume}, ${proof})`, async () => {
    const { id, sessionID, stored, receipt, options } = await interruptedOpening()
    const h = await createMockPluginHarness({ ...options, skipStartupReconcile: resume })
    try {
      const control = (action: string) => h.callRpc("control", { missionID: id, action, graceful: mode === "graceful" })
      if (resume) await control("pause")
      const session = h.sessions.get(sessionID)!
      const { prompt } = h.ctx.session
      const { set } = h.ctx.storage
      let reads = 0, writes = 0, dispatch = 0
      const attempts: Array<string | undefined> = []
      if (proof === "previous failure") {
        session.time = { busy: DateTime.makeUnsafe(options.now()), idle: DateTime.makeUnsafe(options.now()) }
        session.outcome = "failed"
      }
      Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) =>
        proof === "writes" && dispatch && args[0].endsWith("/" + id) && !(args[1] as any).pendingInstruction && writes < 2
          ? Effect.suspend(() => { writes++; return Effect.fail(new Error("Confirmation refused")) }) : set(...args) })
      Object.assign(h.ctx.session, {
        prompt: (input: Parameters<typeof prompt>[0]) => {
          attempts.push(input.id)
          dispatch = options.now() - 1
          return proof === "ack" ? prompt(input) : prompt(input).pipe(Effect.andThen(Effect.fail(new Error("Lost reply"))))
        },
        context: () => {
          if (!dispatch) return Effect.succeed([])
          reads++
          if (proof === "unavailable once" && reads === 1) return Effect.fail(new Error("Unavailable"))
          if (proof === "absent" || (proof === "delayed" && reads === 1) || (proof === "writes" && writes)) return Effect.succeed([])
          return Effect.succeed([{ type: "user", id: proof === "other" ? "msg_other" : receipt.messageID }])
        },
      })
      const missing = missingProofs.includes(proof)
      const refused = missing && mode !== "graceful"
      if (resume) {
        if (missing) await assert.rejects(control("resume"), { data: { code: "conflict" } })
        else await control("resume")
      }
      if (missing && mode === "graceful") {
        const blocked = structuredClone(stored())
        assert.equal(blocked.status, "paused")
        assert.equal(blocked.autonomy.phase, "blocked")
        assert.equal(blocked.autonomy.turns, 0)
        assert.equal(blocked.autonomy.openingSince, dispatch)
        assert.deepEqual(blocked.pendingInstruction, receipt)
        assert.equal(blocked.launches, 1)
        assert.equal(blocked.runs.length, 1)
        assert.equal(blocked.runs[0].id, receipt.runID)
        assert.equal(blocked.runs[0].status, "running")
        assert.equal(blocked.schedules[0].lastRunID, receipt.runID)
        assert.equal(blocked.schedules[0].lastOutcome, "fired")
        assert.equal(h.automations.size, 0)
        await new Promise(resolve => setTimeout(resolve, 900))
        assert.deepEqual(stored(), blocked)
        assert.equal(h.automations.size, 0)
        assert.deepEqual(attempts, [receipt.messageID])
        Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: receipt.messageID }]) })
        await control("resume")
      }
      await waitUntil(() => !stored().pendingInstruction, 900)
      await setImmediate()
      assert.deepEqual(attempts, [receipt.messageID])
      assert.equal(stored().pendingInstruction, undefined)
      assert.equal(stored().status, refused ? "idle" : "running")
      assert.equal(stored().launches, 1)
      assert.equal(stored().runs.length, 1)
      assert.equal(stored().runs[0].id, receipt.runID)
      assert.equal(stored().runs[0].status, refused ? "failed" : "running")
      assert.equal(stored().autonomy.turns, 0)
      const auto = stored().schedules[0].automationID
      const tick = () => h.callTool("codenomad_mission_tick", tickArgs(h, auto), sessionID, auto)
      if (refused) {
        assert.equal(stored().schedules[0].lastOutcome, "failed")
        Object.assign(h.ctx.session, { prompt })
        const next = await tick()
        assert.equal(next.outcome, "fired")
        assert.equal(stored().launches, 2)
        assert.equal(stored().runs.length, 2)
        assert.equal(stored().runs[0].status, "failed")
        assert.notEqual(next.runID, receipt.runID)
        assert.equal(stored().runs[1].id, next.runID)
        assert.equal(stored().runs[1].status, "running")
        return
      }
      assert.equal(stored().autonomy.openingSince ?? stored().autonomy.since, dispatch)
      if (proof === "writes") assert.equal(writes, 2)
      const skipped = await tick()
      assert.equal(skipped.outcome, "skipped")
      assert.equal(skipped.reason, "already-running")
      assert.equal(stored().launches, 1)
      assert.equal(stored().runs.length, 1)
      session.time = { busy: DateTime.makeUnsafe(options.now()), idle: DateTime.makeUnsafe(options.now()) }
      session.outcome = "succeeded"
      await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
      assert.equal(stored().autonomy.turns, 1)
      assert.equal(h.prompts.length, 2)
      assert.deepEqual(attempts, [receipt.messageID])
    } finally { await h.dispose() }
  })
}

for (const proof of ["visible", "delayed", "other message", "absent"]) {
  it(`checks a fresh autonomous opening after a lost reply (${proof})`, async () => {
    let time = Date.now(), reads = 0
    const { h, read, idle } = await setup({ now: () => ++time })
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [calendarRule] })
      const { prompt } = h.ctx.session
      const sends: Array<string | undefined> = []
      Object.assign(h.ctx.session, {
        prompt: (input: Parameters<typeof prompt>[0]) => {
          sends.push(input.id)
          return prompt(input).pipe(Effect.andThen(Effect.fail(new Error("Lost reply"))))
        },
        context: () => Effect.sync(() => {
          reads++
          if (proof === "absent" || (proof === "delayed" && reads === 1)) return []
          return [{ type: "user", id: proof === "other message" ? "msg_other" : sends[0] }]
        }),
      })
      const tick = await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      const delivered = proof === "visible" || proof === "delayed"
      assert.equal(tick.outcome, delivered ? "fired" : "failed")
      assert.equal((await read(id)).runs[0].status, delivered ? "running" : "failed")
      assert.ok(sends[0])
      assert.equal(sends.length, 1)
      if (delivered) {
        h.sessions.get(sessionID)!.time = { busy: DateTime.makeUnsafe(++time), idle: DateTime.makeUnsafe(++time) }
        await idle(sessionID)
        assert.equal((await read(id)).autonomy.turns, 1)
        assert.equal(h.prompts.length, 2)
      }
    } finally { await h.dispose() }
  })
}

for (const opening of [false, true]) for (const stage of ["attach", "reload", "move", "different owner"]) {
  it(`retains the accepted delivery across attachment (opening: ${opening}, ${stage})`, async () => {
    let time = Date.now(), writes = 0, sends = 0
    const now = () => ++time
    const { h, create, idle } = await setup({ now })
    const peers = [h]
    try {
      const target = await create()
      const parent = stage === "move" ? await create() : undefined
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify",
        parentID: parent?.id, start: true, schedules: [calendarRule] })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const runID = stored().runs[0].id
      const options = { autonomous: true, now, storageData: h.storageData, sessions: h.sessions,
        failSynthetic: () => { sends++; return false }, failPrompt: () => { sends++; return false } }
      const reload = async () => {
        await peers.at(-1)!.dispose()
        const peer = await createMockPluginHarness(options)
        peers.push(peer)
        return peer
      }
      if (opening) {
        stored().pendingInstruction = { sessionID, runID, messageID: "msg_accepted", text: "Check" }
      } else if (parent) {
        Object.assign(stored().autonomy, { since: 0, pendingPrompt: "Check" })
      } else {
        h.sessions.get(sessionID)!.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      }
      const peer = opening || parent ? await reload() : h
      if (peer === h) {
        const { synthetic } = h.ctx.session
        Object.assign(h.ctx.session, { synthetic: (i: Parameters<typeof synthetic>[0]) => { sends++; return synthetic(i) } })
      }
      const { set } = peer.ctx.storage
      Object.assign(peer.ctx.storage, { set: (...args: Parameters<typeof set>) =>
        sends === 1 && writes < 2 && args[0].endsWith("/" + id)
          ? Effect.suspend(() => { writes++; return Effect.fail(new Error("Confirmation refused")) }) : set(...args) })
      if (peer === h) await idle(sessionID)
      await waitUntil(() => writes === 2)
      if (stage === "different owner") h.sessions.get(sessionID)!.metadata = { "codenomad.mission": { missionID: "msn_other" } }
      await peer.callRpc("update", { missionID: id, parentID: target.id })
      if (stage === "reload") await reload()
      if (stage === "different owner") {
        await setImmediate()
        if (opening) assert.ok(stored().pendingInstruction)
      } else {
        await waitUntil(() => opening ? !stored().pendingInstruction :
          parent ? !stored().autonomy.pendingPrompt : stored().autonomy.turns === 1, 750)
        assert.equal(stored().autonomy.turns, opening || parent ? 0 : 1)
      }
      await setImmediate()
      assert.equal(stored().nativeParentSessionID, parent?.sessionID ?? null)
      assert.equal(stored().runs[0].id, runID)
      assert.equal(sends, 1)
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const stage of ["refused", "retained", "foreign", "provider", "recognized"]) {
  it(`isolates workers of a refused autonomous opening (${stage})`, async () => {
    let time = Date.now(), accepted = false
    const now = () => ++time
    const { h } = await setup({ now })
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const sid = "ses_worker"
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) =>
      prompt(i).pipe(Effect.tap(() => Effect.sync(() => { accepted = true })), Effect.andThen(Effect.never)) })
    const fire = (peer: typeof h) => peer.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    const tick = fire(h)
    try {
      await waitUntil(() => accepted)
      h.sessions.set(sid, { id: sid, title: "Worker", projectID: stored().projectID,
        parentID: stage === "foreign" ? "ses_other" : sessionID, time: { busy: DateTime.makeUnsafe(now()) } })
      await h.callTool("mission_task", { action: "create", key: "w", status: "running", sessionID: sid }, sessionID)
      if (stage === "retained") await h.callTool("mission_task", { action: "create", key: "next", blockedBy: ["w"] }, sessionID)
    } finally { await h.dispose() }
    const { runID } = await tick
    const receipt = stored().pendingInstruction
    assert.equal(receipt.runID, runID)
    let refused = false
    const peer = await createMockPluginHarness({ autonomous: true, now, storageData: h.storageData, sessions: h.sessions,
      deliveredMessageID: stage === "recognized" || stage === "provider" ? receipt.messageID : undefined,
      failPrompt: () => {
        if (refused || stage === "provider" || stage === "recognized") return false
        refused = true
        return true
      } })
    try {
      await waitUntil(() => !stored().pendingInstruction)
      if (stage === "recognized") {
        assert.equal(stored().nodes[0].status, "running")
        assert.deepEqual(peer.interruptedSessions, [])
        assert.equal(refused, false)
        return
      }
      if (stage === "provider") await peer.emitSessionEvent("session.execution.failed", {
        sessionID, error: { status: 400, message: "Failed" },
      })
      await waitUntil(() => stored().status === "idle")
      const failed = structuredClone(stored())
      assert.equal(failed.runs[0].status, "failed")
      assert.equal(failed.schedules[0].enabled, true)
      if (stage !== "provider") assert.equal(failed.schedules[0].lastOutcome, "failed")
      assert.equal((await fire(peer)).outcome, "fired")
      const late = peer.callTool("mission_report", { outcome: "completed", summary: "Old result" }, sid)
      if (stage === "retained") {
        assert.equal((await late).report.late, true)
        assert.equal(stored().nodes[0].status, "cancelled")
      } else {
        await assert.rejects(late)
        assert.equal(stored().nodes.length, 0)
      }
      assert.equal(failed.nodes[0].status, "cancelled")
      assert.deepEqual(peer.interruptedSessions, stage === "foreign" ? [] : [sid])
      assert.equal(stored().runs[1].status, "running")
      assert.deepEqual(stored().runs[0], failed.runs[0])
    } finally { await peer.dispose() }
  })
}

for (const stage of ["recognized", "requeued", "peer", "delayed context", "reload", "superseded", "manual", "failed", "Resume", "persistent"]) {
  it(`repairs only the accepted opening after two refused writes (${stage})`, async () => {
    const { id, sessionID, receipt, options, stored } = await interruptedOpening()
    let writes = 0
    const session = options.sessions.get(sessionID)!
    const h = await createMockPluginHarness({ ...options, skipStartupReconcile: stage === "Resume",
      deliveredMessageID: stage === "recognized" ? receipt.messageID : undefined })
    const peers = [h]
    const { prompt } = h.ctx.session
    const sent: Array<string | undefined> = []
    const { set } = h.ctx.storage
    Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
      if (args[0].endsWith("/" + id) && !(args[1] as any).pendingInstruction && (writes < 2 || stage === "persistent")) {
        return Effect.suspend(() => { writes++; return Effect.fail(new Error("Confirmation refused")) })
      }
      return set(...args)
    } })
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => { sent.push(i.id); return prompt(i) } })
    try {
      if (stage === "Resume") {
        await h.callRpc("control", { missionID: id, action: "pause", graceful: true })
      }
      const resume = stage === "Resume" ? h.callRpc("control", { missionID: id, action: "resume" }).then(() => true, () => false) : undefined
      await waitUntil(() => writes === 2)
      assert.deepEqual(stored().pendingInstruction, receipt)
      if (stage === "reload") await h.dispose()
      if (stage === "peer" || stage === "reload") peers.push(await createMockPluginHarness(options))
      if (stage === "superseded") stored().pendingInstruction = { ...receipt, messageID: "msg_successor" }
      if (stage === "manual") h.goals.set(sessionID, {
        id: "independent", objective: "Manual", status: "active", updatedAt: options.now(), boot: "manual", rounds: 0, maxRounds: 10,
      })
      if (stage !== "delayed context") Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: receipt.messageID }]) })
      session.time = { busy: DateTime.makeUnsafe(options.now()), idle: DateTime.makeUnsafe(options.now()) }
      session.outcome = stage === "failed" ? "failed" : "succeeded"
      if (resume) assert.equal(await resume, true)
      if (stage === "superseded" || stage === "manual" || stage === "persistent") {
        await new Promise(resolve => setTimeout(resolve, stage === "persistent" ? 600 : 330))
        assert.equal(stored().pendingInstruction.messageID, stage === "superseded" ? "msg_successor" : receipt.messageID)
        if (stage !== "superseded") assert.equal(stored().status, "paused")
        if (stage === "persistent") assert.ok(writes <= 6)
      } else {
        await waitUntil(() => !stored().pendingInstruction && (stored().autonomy.turns || stored().status === "idle"), 750)
        assert.equal(stored().runs[0].status, stage === "failed" ? "failed" : "running")
        assert.equal(stored().autonomy.turns, stage === "failed" ? 0 : 1)
        assert.equal(stored().runs[0].id, receipt.runID)
      }
      assert.deepEqual(sent, stage === "recognized" ? [] : [receipt.messageID])
      assert.equal(peers.flatMap(p => p.prompts).filter(p => p.text === receipt.text).length, sent.length)
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const stage of ["empty", "previous failure", "busy", "manual", "suspended", "read retry", "two Locations"]) {
  it(`hands off the stored zero-time opening without counting a turn (${stage})`, async () => {
    const { id, sessionID, stored, receipt, options } = await interruptedOpening()
    const original = stored()
    delete original.pendingInstruction
    delete original.autonomy.openingSince
    Object.assign(original.autonomy, { since: 0, pendingPrompt: receipt.text })
    if (stage === "suspended") original.status = "paused"
    const session = options.sessions.get(sessionID)!
    if (stage === "busy") session.time = { busy: DateTime.makeUnsafe(options.now()) }
    if (stage === "previous failure") {
      session.time = { busy: DateTime.makeUnsafe(options.now()), idle: DateTime.makeUnsafe(options.now()) }
      session.outcome = "failed"
    }
    let reads = 0
    const h = await createMockPluginHarness({ ...options, reconcileRetryDelayMs: 10,
      failSessionGet: () => stage === "read retry" && ++reads === 1 })
    const peers = [h]
    try {
      if (stage === "manual") h.goals.set(sessionID, {
        id: "independent", objective: "Manual", status: "active", updatedAt: options.now(), boot: "manual", rounds: 0, maxRounds: 10,
      })
      if (stage === "two Locations") peers.push(await createMockPluginHarness(options))
      const sent = () => peers.flatMap(p => p.prompts.map(row => row.text))
      if (stage === "suspended") {
        await setImmediate()
        assert.deepEqual(sent(), [])
        assert.equal(stored().autonomy.pendingPrompt, receipt.text)
        await h.callRpc("control", { missionID: id, action: "resume" })
      }
      if (stage === "manual") {
        await waitUntil(() => stored().status === "paused", 500)
        assert.deepEqual(sent(), [])
        assert.equal(h.automations.size, 0)
        h.goals.delete(sessionID)
        await h.callRpc("control", { missionID: id, action: "resume" })
      }
      if (stage === "busy") {
        await waitUntil(() => h.automations.size === 1)
        await setImmediate()
        assert.deepEqual(sent(), [])
        session.time!.idle = DateTime.makeUnsafe(options.now())
        session.outcome = "succeeded"
        await h.emitSessionIdle(sessionID)
      }
      await waitUntil(() => sent().length > 0, 500)
      await setImmediate()
      assert.deepEqual(sent(), [receipt.text])
      assert.equal(stored().autonomy.turns, 0)
      assert.equal(stored().autonomy.pendingPrompt, undefined)
      assert.equal(stored().runs[0].id, receipt.runID)
      assert.ok(stored().autonomy.since > 0)
      peers.push(await createMockPluginHarness(options))
      await setImmediate()
      assert.deepEqual(sent(), [receipt.text])
      session.time = { busy: DateTime.makeUnsafe(options.now()) }
      await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
      assert.equal(stored().autonomy.turns, 1)
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const child of [false, true]) for (const stage of ["pause", "goal", "earlier", "failure", "quota", "inactivity", "usage",
  "shared", "shared reload", "shared failure", "shared interrupt", "shared write", "shared next", "shared quota", "shared stale", "user"]) {
  it(`restores a text-only opening through its first execution (child: ${child}, ${stage})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h } = await setup({ now })
    const parentID = child ? (await h.callRpc("create", { title: "Parent", objective: "Check" })).id : undefined
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID, tokenBudget: 10, schedules: [rule] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const earlier = DateTime.makeUnsafe(now())
    const tick = await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    await h.dispose()
    const runID = `run_inherited_${tick.runID}`
    stored().runs[0].id = runID
    stored().schedules[0].lastRunID = runID
    Object.assign(stored().autonomy, { since: 0, pendingPrompt: rule.prompt })
    const session = h.sessions.get(sessionID)!
    const shared = stage.startsWith("shared")
    if (stage !== "goal") session.time = { busy: stage === "earlier" || stage === "shared next" ? earlier : DateTime.makeUnsafe(now()) }
    const goal = { id: "independent", objective: "Manual", status: "active" as const, updatedAt: now(), boot: "manual", rounds: 0, maxRounds: 10 }
    if (stage === "goal") h.goals.set(sessionID, goal)
    const options = { autonomous: true, storageData: h.storageData, sessions: h.sessions, goals: h.goals, now }
    let writes = 0, armed = false
    const first = await createMockPluginHarness({ ...options, failStorageSet: key =>
      stage === "shared write" && armed && key.endsWith("/" + id) && ++writes <= 2 })
    const peers = [first]
    const idle = (peer: typeof first) => Effect.runPromise(peer.idleHooks[0]!({ sessionID, background: [] }))
    const messages = () => peers.flatMap(p => p.prompts.filter(row => row.sessionID === sessionID))
    try {
      await waitUntil(() => stage === "goal" ? stored().status === "paused" : first.automations.size === 1)
      await setImmediate()
      assert.equal(messages().length, 0)
      if (stage === "pause" || stage === "goal" || stage === "user") {
        if (stage === "pause") await first.callRpc("control", { missionID: id, action: "pause", graceful: true })
        if (stage === "user") {
          await first.emitUserInterrupt(sessionID)
          await waitUntil(() => stored().status === "paused")
        }
        if (stage === "goal") {
          assert.deepEqual(first.goals.get(sessionID), goal)
          assert.equal(stored().pendingInstruction?.text, rule.prompt)
        }
        first.goals.set(sessionID, goal)
        const resume = () => first.callRpc("control", { missionID: id, action: "resume" })
        await assert.rejects(resume())
        assert.equal(stored().pendingInstruction?.text, rule.prompt)
        assert.equal(messages().length, 0)
        first.goals.delete(sessionID)
        await resume()
      } else if (shared) {
        armed = true
        await idle(first)
        assert.deepEqual(messages().map(p => p.text), [rule.prompt])
        if (stage === "shared write") assert.equal(writes, 2)
      } else {
        if (stage === "usage") {
          await Effect.runPromise(first.contextHooks[0]!({ sessionID, system: [] }))
          await first.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
            tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
          await setImmediate()
        }
        session.time!.idle = DateTime.makeUnsafe(now())
        session.outcome = stage === "inactivity" ? "interrupted" : stage === "earlier" || stage === "usage" ? "succeeded" : "failed"
        if (stage === "quota") await first.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
        else if (stage === "inactivity") await first.emitSessionEvent("session.execution.interrupted", { sessionID, reason: "inactivity" })
        else await first.emitSessionIdle(sessionID, session.outcome)
      }
      if (shared && stage !== "shared") {
        await first.dispose()
        peers.push(await createMockPluginHarness(options))
        await waitUntil(() => peers[1]!.automations.size === 1)
        await setImmediate()
      }
      await waitUntil(() => !stored().autonomy.pendingPrompt && messages().length > 0, 500)
      assert.deepEqual(messages().map(p => p.text), [rule.prompt])
      assert.equal(stored().pendingInstruction, undefined)
      assert.equal(stored().autonomy.turns, 0)
      assert.equal(stored().autonomy.tokens, 0)
      assert.equal(stored().autonomy.attempts, 0)
      assert.equal(stored().status, "running")
      const current = peers.at(-1)!
      if (stage === "shared quota") {
        await current.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 429 } })
        await waitUntil(() => stored().autonomy.phase === "quota", 500)
        assert.equal(stored().autonomy.attempts, 1)
        assert.equal(messages().length, 1)
        return
      }
      if (stage === "shared stale") {
        const sharedStart = session.time!.busy
        session.time = { busy: DateTime.makeUnsafe(Number(stored().autonomy.since) - 1), idle: DateTime.makeUnsafe(now()) }
        session.outcome = "failed"
        peers.push(await createMockPluginHarness(options))
        await waitUntil(() => peers.at(-1)!.automations.size === 1)
        await setImmediate()
        assert.equal(stored().status, "running")
        assert.equal(stored().autonomy.turns, 0)
        session.time = { busy: sharedStart }
        await idle(current)
      } else if (shared && stage !== "shared" && stage !== "shared next") {
        session.time!.idle = DateTime.makeUnsafe(now())
        session.outcome = stage === "shared failure" ? "failed" : stage === "shared interrupt" ? "interrupted" : "succeeded"
        await current.emitSessionIdle(sessionID, session.outcome)
        await waitUntil(() => stored().status !== "running" || stored().autonomy.turns === 1, 500)
      } else {
        if (!shared) session.time = { busy: DateTime.makeUnsafe(now()) }
        await idle(current)
      }
      const abnormal = stage === "shared failure" || stage === "shared interrupt"
      assert.equal(stored().runs[0].id, runID)
      assert.equal(stored().status, abnormal ? stage === "shared failure" ? "idle" : "paused" : "running")
      assert.equal(stored().autonomy.turns, abnormal ? 0 : 1)
      assert.equal(messages().length, abnormal ? 1 : 2)
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

for (const stage of ["startup", "missing", "recognized", "superseded", "manual", "persistent", "peer", "changed owner", "paused"]) {
  it(`bounds automatic recovery after a double receipt read failure (${stage})`, async () => {
    const { id, sessionID, stored, receipt, options } = await interruptedOpening()
    let armed = stage === "startup", reads = 0
    const h = await createMockPluginHarness({ ...options,
      deliveredMessageID: stage === "recognized" ? receipt.messageID : undefined,
      failStorageSet: key => { if (key.endsWith("/" + id)) armed = true; return false },
      failStorageGet: key => armed && key.endsWith("/" + id) && (++reads <= 2 || stage === "persistent") })
    const peers = [h]
    try {
      await waitUntil(() => reads >= 2, 500)
      if (stage === "superseded") stored().pendingInstruction = { ...receipt, messageID: "msg_successor" }
      if (stage === "paused") await h.callRpc("control", { missionID: id, action: "pause", graceful: true })
      if (stage === "changed owner") h.sessions.get(sessionID)!.metadata = { "codenomad.mission": { missionID: "msn_other" } }
      if (stage === "manual") h.goals.set(sessionID, {
        id: "independent", objective: "Manual", status: "active", updatedAt: options.now(), boot: "manual", rounds: 0, maxRounds: 10,
      })
      if (stage === "peer") peers.push(await createMockPluginHarness(options))
      if (stage === "superseded" || stage === "paused") {
        await new Promise(resolve => setTimeout(resolve, 300))
        assert.equal(stored().pendingInstruction.messageID, stage === "paused" ? receipt.messageID : "msg_successor")
        if (stage === "paused") assert.equal(stored().status, "paused")
      } else if (stage === "manual" || stage === "persistent" || stage === "changed owner") {
        await waitUntil(() => stored().status === "paused", 900)
        assert.deepEqual(stored().pendingInstruction, receipt)
        assert.equal(stored().autonomy.phase, "blocked")
        if (stage === "persistent") assert.ok(reads <= 6)
      } else {
        await waitUntil(() => !stored().pendingInstruction, 900)
        assert.equal(stored().runs[0].id, receipt.runID)
        assert.equal(stored().autonomy.turns, 0)
      }
      assert.deepEqual(peers.flatMap(p => p.prompts.map(row => row.text)),
        stage === "startup" || stage === "missing" || stage === "peer" ? [receipt.text] : [])
    } finally { for (const peer of peers) await peer.dispose() }
  })
}

function appendCompletedShell(doc: any, marked: boolean, endedAt: number) {
  // dev appends a completed command when it returns, after a manual start.
  const startedAt = doc.runs.at(-1).startedAt - 1
  doc.runs.push({ id: "run_shell", trigger: "schedule", scheduleID: "sh", ...(marked ? { shell: true } : {}),
    status: "completed", startedAt, endedAt, summary: "ok" })
  Object.assign(doc.schedules[1], { lastTickAt: startedAt, lastRunID: "run_shell", lastOutcome: "fired" })
  delete doc.launches
}

for (const action of ["attach", "remove", "expire"]) for (const history of ["dev", "marked", "inverse", "later", "skipped", "tie"]) {
  it(`uses the latest admission for calendar results (${action}, ${history})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, create } = await setup({ now, runShell: async () => ({ exitCode: 0, output: "New command" }) })
    try {
      const parent = await create()
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true,
        parentID: action === "attach" ? undefined : parent.id,
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const stored = (key = id) => [...h.storageData.values()].find(d => (d as any)?.id === key) as any
      const tick = (scheduleID: string) => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID }, sessionID)
      const doc = stored()
      if (action === "expire") doc.launchEndsAt = time + 1000
      if (history !== "later" && history !== "tie") appendCompletedShell(doc, history === "marked", now())
      if (history === "inverse") {
        doc.runs[1].status = "failed"
        await h.callTool("mission_report", { outcome: "completed", summary: "Verified" }, sessionID)
      } else {
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Rejected" } })
        await waitUntil(() => stored().status === "idle" && (action === "attach" || stored(parent.id).nodes[0].status === "failed"))
      }
      if (history === "later" || history === "tie") {
        assert.equal((await tick("sh")).outcome, "fired")
        if (history === "tie") stored().runs[1].startedAt = stored().runs[0].startedAt
      }
      if (history === "skipped") stored().runs.push({ id: "run_skip", trigger: "schedule", status: "skipped", startedAt: now() })
      const saved = structuredClone(stored().runs)
      if (action === "attach") await h.callRpc("update", { missionID: id, parentID: parent.id })
      else if (action === "remove") await h.callRpc("update", { missionID: id, schedules: [] })
      else {
        time += 2000
        assert.equal((await tick(calendarRule.id)).reason, "schedule-exhausted")
      }
      const success = ["inverse", "later", "tie"].includes(history)
      const expected = success ? "completed" : "failed"
      const link = stored(parent.id).nodes[0]
      await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [link.key] }, parent.sessionID)
      assert.equal(stored().status, action === "attach" ? "idle" : expected)
      assert.equal(link.status, expected)
      assert.equal(stored(parent.id).nodes[1].status, success ? "ready" : "pending")
      assert.deepEqual(stored().runs, saved)
      assert.equal(stored().launches, 2)
    } finally { await h.dispose() }
  })
}

function assertPassHistory(child: MissionDocV3, before: MissionDocV3) {
  assert.equal(child.launches, before.launches)
  assert.deepEqual(child.runs, before.runs)
  assert.deepEqual(child.reports, before.reports)
}

async function checkCalendarAttachment({ h, create, read }: Awaited<ReturnType<typeof setup>>,
  id: string, status: "completed" | "failed", summary?: string) {
  const before = structuredClone(await read(id))
  assert.equal(before.status, status)
  const parent = await create()
  await h.callRpc("update", { missionID: id, parentID: parent.id })
  const link = (await read(parent.id)).nodes[0]
  assert.deepEqual([link.childMissionID, link.status, link.summary], [id, status, summary])
  await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [link.key] }, parent.sessionID)
  assert.equal((await read(parent.id)).nodes[1].status, status === "completed" ? "ready" : "pending")
  const child = await read(id)
  assert.equal(child.status, status)
  assertPassHistory(child, before)
  if (!summary) {
    const system: Array<{ type: "text"; text: string }> = []
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: parent.sessionID, system }))
    assert.ok(system.some(s => s.text.includes(`[mission:${status}]`)))
    assert.ok(!system.some(s => s.text.includes("Previous result")))
    assert.ok(!h.prompts.some(p => p.sessionID === parent.sessionID && p.text.includes("Previous result")))
  }
}

for (const [name, prior, silent] of [
  ["keeps a missed one-shot distinct from the prior successful pass on attachment", "completed", false],
  ["keeps the failed pass and its summary after a missed one-shot", "failed", false],
  ["fails a missed one-shot without a prior admission", undefined, false],
  ["keeps the prior pass private on a silent move after a missed one-shot", "completed", true],
] as const) {
  it(name, async () => {
    let time = Date.now()
    const fixture = await setup({ now: () => time })
    const { h, create, read } = fixture
    try {
      const old = silent ? await create() : undefined
      const once = { ...calendarRule, trigger: { type: "at", at: new Date(time + 60_000).toISOString() } }
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: !!prior,
        parentID: old?.id, autoReport: silent ? false : undefined, schedules: [once] })
      if (prior) await h.callTool("mission_report", { outcome: prior, summary: "Previous result" }, sessionID)
      const before = structuredClone(await read(id))
      assert.equal(before.status, "idle")
      assert.equal(before.launches, prior ? 1 : 0)
      assert.equal(before.runs.length, before.launches)
      if (prior) assert.deepEqual([before.runs[0].status, before.runs[0].summary], [prior, "Previous result"])
      const native = before.schedules[0].automationID
      const stale = tickArgs(h, native)
      const { set } = h.ctx.storage
      Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
        if (!args[0].endsWith("/" + id)) return set(...args)
        Object.assign(h.ctx.storage, { set })
        assert.ok(!h.automations.has(native))
        time += 60_001
        return Effect.fail(new Error("refused edit"))
      } })
      await assert.rejects(h.callRpc("update", { missionID: id, schedules: [] }), /refused edit/)
      const retired = await read(id)
      const rule = retired.schedules[0]
      assert.deepEqual([rule.enabled, rule.automationID, rule.lastOutcome], [false, undefined, "failed"])
      assert.deepEqual([rule.lastTickAt, rule.lastRunID], [undefined, undefined])
      assertPassHistory(retired, before)
      await checkCalendarAttachment(fixture, id, prior ?? "failed", prior && !silent ? "Previous result" : undefined)
      if (old) assert.equal((await read(old.id)).nodes.length, 0)
      assert.equal((await h.callTool("codenomad_mission_tick", stale, sessionID, native)).outcome, "skipped")
      assertPassHistory(await read(id), before)
    } finally { await h.dispose() }
  })
}

for (const end of ["second pass without a reason", "mismatched terminal status"]) {
  it(`never copies a successful summary onto a failed calendar link (${end})`, async () => {
    let time = Date.now()
    const fixture = await setup({ autonomous: false, now: () => ++time })
    const { h, read, idle } = fixture
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, schedules: [calendarRule] })
      await h.callTool("mission_report", { outcome: "completed", summary: "Previous result" }, sessionID)
      if (end === "second pass without a reason") {
        await h.callRpc("control", { missionID: id, action: "start" })
        h.goals.set(sessionID, { ...h.goals.get(sessionID)!, status: "paused", reason: undefined, updatedAt: ++time })
        await idle(sessionID)
        assert.equal((await read(id)).status, "idle")
      }
      await h.callRpc("update", { missionID: id, schedules: [] })
      const child = await read(id)
      assert.equal(child.runs.length, child.launches)
      assert.deepEqual([child.runs[0].status, child.runs[0].summary], ["completed", "Previous result"])
      if (end === "mismatched terminal status") {
        assert.equal(child.launches, 1)
        assert.equal(child.status, "completed")
        const key = [...h.storageData.keys()].find(k => k.endsWith("/" + id))!
        h.storageData.set(key, { ...child, status: "failed" })
      } else {
        assert.equal(child.launches, 2)
        assert.deepEqual([child.runs[1].status, child.runs[1].summary], ["failed", undefined])
      }
      await checkCalendarAttachment(fixture, id, "failed")
    } finally { await h.dispose() }
  })
}

for (const stage of ["report", "provider", "move", "silent", "edit", "later failure", "admitted", "sibling"]) {
  it(`keeps calendar failure provenance after a failed pass (${stage})`, async () => {
    let time = Date.now()
    const { h, create, read } = await setup({ now: () => time })
    const target = await create()
    const old = stage === "move" || stage === "silent" ? await create() : undefined
    const once = { ...calendarRule, trigger: { type: "at", at: new Date(time + 60_000).toISOString() } }
    const sibling = { ...calendarRule, id: "sibling" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID: old?.id,
      autoReport: stage !== "silent", start: true, schedules: stage === "sibling" ? [once, sibling] : [once] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const fail = (text: string) => h.callTool("mission_report", { outcome: "failed", summary: text }, sessionID)
    try {
      if (stage === "provider") {
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Earlier failure" } })
        await waitUntil(() => stored().status === "idle")
      } else await fail("Earlier failure")
      const before = structuredClone(stored())
      if (stage === "admitted") await h.callRpc("update", { missionID: id, schedules: [] })
      else {
        const { set } = h.ctx.storage
        Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
          if (!args[0].endsWith("/" + id)) return set(...args)
          Object.assign(h.ctx.storage, { set })
          time += 60_001
          return Effect.fail(new Error("refused edit"))
        } })
        await assert.rejects(h.callRpc("update", { missionID: id, schedules: stage === "sibling" ? [sibling] : [] }), /refused edit/)
        assert.equal(stored().status, stage === "sibling" ? "idle" : "failed")
        assert.equal(stored().schedules[0].lastOutcome, "failed")
        assert.equal(stored().schedules[0].lastRunID, undefined)
        assert.equal(stored().schedules[0].lastTickAt, undefined)
      }
      assert.equal(stored().launches, 1)
      assert.deepEqual(stored().runs, before.runs)
      assert.deepEqual(stored().reports, before.reports)
      if (stage === "edit") await h.callRpc("update", { missionID: id, title: "Edited", schedules: [] })
      if (stage === "later failure") {
        await h.callRpc("control", { missionID: id, action: "start" })
        await fail("Current failure")
      }
      if (old) assert.deepEqual((await read(old.id)).nodes.map((n: any) => [n.status, n.summary]),
        [["failed", stage === "silent" ? undefined : "Earlier failure"]])
    } finally { await h.dispose() }
    const peer = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
      storageData: h.storageData, sessions: h.sessions, now: () => ++time })
    try {
      const before = structuredClone(stored())
      await peer.callRpc("update", { missionID: id, parentID: target.id })
      const link = (await peer.callRpc("document", { missionID: target.id })).mission.nodes[0]
      const summary = stage === "silent" ? undefined : stage === "later failure" ? "Current failure" : "Earlier failure"
      assert.deepEqual([link.status, link.summary], ["failed", summary])
      assert.equal(stored().launches, before.launches)
      assert.deepEqual(stored().runs, before.runs)
      assert.deepEqual(stored().reports, before.reports)
    } finally { await peer.dispose() }
  })
}

for (const action of ["remove", "expire", "last launch", "move", "silent", "stopped"]) for (const goal of [false, true]) {
  it(`links the final calendar result after a separate edit (${action}, Goal: ${goal})`, async () => {
    let time = Date.now()
    const { h, create, read, idle } = await setup({ now: () => ++time })
    try {
      const target = await create()
      const old = action === "move" || action === "silent" ? await create() : undefined
      if (goal) h.sessions.set("ses_child", { id: "ses_child", title: "Adopted", projectID: "prj_demo" })
      const { id, sessionID } = await h.callRpc("create", { title: "Periodic", objective: "Verify",
        sessionID: goal ? "ses_child" : undefined, parentID: old?.id, autoReport: action !== "silent",
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      if (action === "last launch") stored().launchLimit = 2
      if (action === "expire") stored().launchEndsAt = time + 1000
      await tick()
      await h.callTool("mission_report", { outcome: goal ? "failed" : "completed", summary: "Previous result" }, sessionID)
      await tick()
      if (action === "move" || action === "remove") appendCompletedShell(stored(), false, ++time)
      if (goal) {
        h.goals.set(sessionID, { ...h.goals.get(sessionID)!, status: "complete", updatedAt: ++time })
        await idle(sessionID)
      } else await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Rejected" } })
      const status = goal ? "completed" : "failed"
      await waitUntil(() => stored().status === (action === "last launch" ? status : "idle"))
      const runs = structuredClone(stored().runs)
      if (action === "expire") {
        time += 2000
        assert.equal((await tick()).reason, "schedule-exhausted")
      } else if (action === "stopped") await h.callRpc("control", { missionID: id, action: "stop" })
      else if (action !== "last launch") await h.callRpc("update", { missionID: id, schedules: [] })
      assert.equal(stored().status, action === "stopped" ? "stopped" : status)
      await h.callRpc("update", { missionID: id, parentID: target.id })
      const link = (await read(target.id)).nodes[0]
      assert.equal(link.status, action === "stopped" ? "cancelled" : status)
      if (action !== "stopped") assert.equal(link.summary, goal || action === "silent" ? undefined : "Rejected")
      if (old) assert.equal((await read(old.id)).nodes.length, 0)
      assert.deepEqual(stored().runs, runs)
    } finally { await h.dispose() }
  })
}

for (const stage of ["attach", "move", "silent", "later"]) {
  it(`pairs an idle child's outcome and summary on a new link (${stage})`, async () => {
    let time = Date.now()
    const { h, create, read, idle } = await setup({ autonomous: false, now: () => ++time,
      runShell: async () => ({ exitCode: 0, output: "New command" }) })
    try {
      const parent = await create()
      const parentID = stage === "attach" ? undefined : (await create()).id
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID,
        autoReport: stage !== "silent", start: true,
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      await h.callTool("mission_report", { outcome: "completed", summary: "Previous report" }, sessionID)
      if (stage === "later") {
        await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: "sh" }, sessionID)
      } else {
        await h.callRpc("control", { missionID: id, action: "start" })
        const doc = [...h.storageData.values()].find(d => (d as any)?.id === id) as any
        appendCompletedShell(doc, false, ++time)
        h.goals.set(sessionID, { ...h.goals.get(sessionID)!, status: "paused", reason: "Rejected" })
        await idle(sessionID)
      }
      const before = await read(id)
      assert.equal(before.status, "idle")
      await h.callRpc("update", { missionID: id, parentID: parent.id })
      const link = (await read(parent.id)).nodes[0]
      assert.equal(link.status, stage === "later" ? "completed" : "failed")
      assert.equal(link.summary, stage === "silent" ? undefined : stage === "later" ? "New command" : "Rejected")
      assert.deepEqual((await read(id)).runs, before.runs)
    } finally { await h.dispose() }
  })
}

for (const action of ["move", "remove", "detach"]) for (const later of [false, true]) {
  it(`rechecks a stale parent link against admission order (${action}, later command: ${later})`, async () => {
    let time = Date.now()
    const { h, create, read } = await setup({ now: () => ++time })
    try {
      const parent = await create()
      const target = await create()
      const { id, sessionID } = await h.callRpc("create", { parentID: parent.id, title: "Check", objective: "Verify",
        start: true, schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      await h.callTool("mission_report", { outcome: "failed", summary: "Rejected" }, sessionID)
      const stored = (key: string) => [...h.storageData.values()].find(d => (d as any)?.id === key) as any
      const child = stored(id)
      appendCompletedShell(child, false, ++time)
      // dev appends shell outcomes without publishing a parent link. A link
      // built from the tail alone can also contain a stale success.
      if (later) child.runs[1].startedAt = child.schedules[1].lastTickAt = child.runs[1].endedAt
      else stored(parent.id).nodes[0].status = "completed"
      const history = structuredClone(child.runs)
      if (action !== "move") await h.callTool("mission_task", { action: "create", key: "after",
        blockedBy: [stored(parent.id).nodes[0].key] }, parent.sessionID)
      if (action === "detach") {
        const detach = () => h.callRpc("update", { missionID: id, parentID: null })
        if (later) {
          await detach()
          assert.equal((await read(parent.id)).nodes[0].status, "ready")
        } else {
          await assert.rejects(detach(), /dependency/)
          assert.equal(stored(id).parentID, parent.id)
        }
      } else {
        await h.callRpc("update", { missionID: id, ...(action === "move" ? { parentID: target.id } : { schedules: [] }) })
        const [link, task] = (await read(action === "move" ? target.id : parent.id)).nodes
        assert.deepEqual([link.status, link.summary], later ? ["completed", "ok"] : ["failed", "Rejected"])
        if (task) assert.equal(task.status, later ? "ready" : "pending")
      }
      assert.deepEqual(stored(id).runs, history)
    } finally { await h.dispose() }
  })
}

for (const end of ["complete", "clear", "reason", "report"]) for (const history of ["normal", "dev", "marked", "later"]) {
  it(`publishes only the closing child's summary to a waiting Goal (${end}, ${history})`, async () => {
    let time = Date.now()
    const { h, read, idle } = await setup({ autonomous: false, now: () => ++time })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: true, schedules: [calendarRule] })
      const sid = parent.sessionID
      const child = await h.callTool("mission_manage", { action: "create", title: "Review", objective: "Verify" }, sid)
      const { id, sessionID } = child
      await h.callRpc("update", { missionID: id, schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      if (history !== "normal") {
        appendCompletedShell(stored(), history === "marked", ++time)
        stored().runs[1].summary = "Unrelated command output"
        // Even a command with a later start cannot supply the Goal's own result.
        if (history === "later") stored().runs[1].startedAt = stored().runs[1].endedAt
      }
      const before = structuredClone(stored().runs)
      const link = (await read(parent.id)).nodes[0].key
      await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [link] }, sid)
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
      assert.equal(wait.waitingForChildren, true)
      if (end === "report") await h.callTool("mission_report", { outcome: "completed", summary: "Verified" }, sessionID)
      else {
        const goal = h.goals.get(sessionID)!
        h.goals.set(sessionID, end === "clear" ? null : end === "reason" ? { ...goal, status: "paused", reason: "Rejected" }
          : { ...goal, status: "complete" })
        await idle(sessionID)
      }
      await waitUntil(() => h.goals.get(sid)?.status === "active")
      const [node, task] = (await read(parent.id)).nodes
      const system: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system }))
      const context = system.map(s => s.text).join("")
      const summary = end === "report" ? "Verified" : end === "reason" ? "Rejected" : undefined
      assert.equal(node.status, end === "reason" ? "failed" : "completed")
      assert.equal(task.status, end === "reason" ? "pending" : "ready")
      assert.equal(h.commands.filter(c => c.sessionID === sid && c.text === "resume").length, 1)
      assert.equal(stored().runs[0].id, before[0].id)
      assert.equal(stored().runs[0].summary, summary)
      assert.deepEqual(stored().runs.slice(1), before.slice(1))
      assert.ok(context.includes(`Sub-Mission ${id} [${node.status}]`))
      assert.deepEqual([node.summary, context.includes("Unrelated command output")], [summary, false])
      if (summary) assert.ok(context.includes(summary))
    } finally { await h.dispose() }
  })
}

for (const stage of ["command", "expire", "expire later", "expire empty"]) {
  it(`publishes the admitted result when a waiting parent observes a calendar (${stage})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, read } = await setup({ autonomous: false, now, runShell: async () => ({ exitCode: 0, output: "New command" }) })
    try {
      const parent = await h.callRpc("create", { title: "Integrate", objective: "Verify" })
      const { id, sessionID } = await h.callRpc("create", { parentID: parent.id, title: "Review", objective: "Check",
        start: stage !== "command" && stage !== "expire empty",
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const tick = (scheduleID: string) => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID }, sessionID)
      if (stage === "expire" || stage === "expire later") {
        appendCompletedShell(stored(), false, now())
        await h.callTool("mission_report", { outcome: "failed", summary: "Verification failed" }, sessionID)
        if (stage === "expire later") assert.equal((await tick("sh")).outcome, "fired")
      }
      if (stage !== "command") stored().launchEndsAt = time
      await h.callRpc("create", { parentID: parent.id, title: "Other", objective: "Keep the parent waiting" })
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, parent.sessionID)
      assert.equal(wait.waitingForChildren, true)
      const result = await tick(stage === "command" ? "sh" : calendarRule.id)
      assert.equal(result.outcome, stage === "command" ? "fired" : "skipped")
      await waitUntil(() => h.goals.get(parent.sessionID)?.status === "active")
      const node = (await read(parent.id)).nodes[0]
      const summary = stage === "expire" ? "Verification failed" : stage === "expire empty" ? undefined : "New command"
      assert.deepEqual([node.status, node.summary], [stage === "expire" ? "failed" : "completed", summary])
      assert.equal(h.commands.filter(c => c.sessionID === parent.sessionID && c.text === "resume").length, 1)
    } finally { await h.dispose() }
  })
}

for (const stage of ["manual", "graceful", "paused", "recognized"]) for (const child of [false, true]) {
  it(`restores the original message behind a completed command (${stage}, child: ${child})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, create } = await setup({ now })
    const parentID = child ? (await create()).id : undefined
    const { id, sessionID } = await h.callRpc("create", { title: "Mixed", objective: "Verify", parentID, start: true,
      schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
    await h.dispose()
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const text = "Verify the original release"
    Object.assign(stored().autonomy, { since: 0, pendingPrompt: text })
    appendCompletedShell(stored(), false, now())
    const history = structuredClone(stored().runs)
    if (stage === "paused") stored().status = "paused"
    const manual = stage === "manual" || stage === "recognized"
    const goal = { id: "other", objective: "Manual", status: "active" as const, updatedAt: now(), boot: "boot", rounds: 0, maxRounds: 10 }
    if (manual) h.goals.set(sessionID, goal)
    const peer = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: !manual,
      sessions: h.sessions, goals: h.goals, storageData: h.storageData, now })
    try {
      if (manual) await waitUntil(() => stored().status === "paused")
      if (stage === "graceful") await peer.callRpc("control", { missionID: id, action: "pause", graceful: true })
      const resume = () => peer.callRpc("control", { missionID: id, action: "resume" })
      peer.goals.set(sessionID, goal)
      const saved = stored().pendingInstruction
      await assert.rejects(resume())
      const receipt = stored().pendingInstruction
      assert.equal(receipt?.text, text)
      assert.equal(receipt.runID, history[0].id)
      if (manual) assert.deepEqual(receipt, saved)
      assert.equal(peer.prompts.length, 0)
      peer.goals.delete(sessionID)
      const { prompt } = peer.ctx.session
      const ids: unknown[] = []
      Object.assign(peer.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) => {
        ids.push(input.id)
        return prompt(input)
      } })
      if (stage === "recognized") Object.assign(peer.ctx.session, { context: () => Effect.succeed([{ id: receipt.messageID }]) })
      await resume()
      assert.deepEqual(ids, stage === "recognized" ? [] : [receipt.messageID])
      assert.deepEqual(peer.prompts.map(p => p.text), stage === "recognized" ? [] : [text])
      assert.equal(stored().pendingInstruction, undefined)
      assert.deepEqual(stored().runs, history)
    } finally { await peer.dispose() }
  })
}

for (const change of ["command", "pass", "session", "finished", "stop", "shell"]) {
  it(`checks the active coordinator behind a completed command (${change})`, async () => {
    const { h } = await setup()
    try {
      const m = await h.callRpc("create", { title: "Mixed", objective: "Check", start: true,
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const store = harnessStore(h, m)
      const stored = [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
      const receipt = { runID: m.runs[0].id, sessionID: m.sessionID, messageID: "msg_original", text: "Check logs" }
      stored.pendingInstruction = receipt
      const previous = structuredClone(stored)
      appendCompletedShell(stored, false, Date.now())
      if (change !== "command") previous.runs = structuredClone(stored.runs)
      if (change === "pass") stored.runs[0].id = "run_replacement"
      if (change === "session") stored.sessionID = "ses_other"
      if (change === "finished") stored.runs[0].status = "completed"
      if (change === "stop") stored.pendingStopSessionIDs = [m.sessionID]
      if (change === "shell") stored.runs[0].shell = true
      const history = structuredClone(stored.runs)
      if (change !== "stop" && change !== "shell") {
        const check = () => store.assertCoordinator(previous)
        const control = () => store.withControlSessions([previous], async () => true)
        if (change === "command") {
          assert.ok(await check())
          assert.ok(await control())
        } else {
          await assert.rejects(check(), /pass changed/)
          await assert.rejects(control(), /pass changed/)
        }
      }
      const updated = await store.update(m.id, undefined, cur => ({ ...cur, title: "Updated" }))
      assert.deepEqual(updated.pendingInstruction, change === "command" ? receipt : undefined)
      assert.deepEqual(updated.runs, history)
    } finally { await h.dispose() }
  })
}

for (const child of [false, true]) for (const stage of [
  "bound", "unbound", "partial", "earlier", "foreign", "graceful", "immediate", "user", "replacement text",
]) {
  it(`honors the accepted inherited opening before accounting or pause (${stage}, child: ${child})`, async () => {
    let time = Date.now(), armed = false, writes = 0
    const now = () => ++time
    const { h, create } = await setup({ now })
    const parentID = child ? (await create()).id : undefined
    const rule = { ...calendarRule, kind: "prompt", prompt: "Original instruction" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID,
      tokenBudget: 10, schedules: [rule] })
    const busy = DateTime.makeUnsafe(now())
    await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    await h.dispose()
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const runID = `run_inherited_${id}`
    stored().runs[0].id = stored().schedules[0].lastRunID = runID
    Object.assign(stored().autonomy, { since: 0, pendingPrompt: rule.prompt })
    const session = h.sessions.get(sessionID)!
    session.time = { busy }
    const peer = await createMockPluginHarness({ autonomous: true, now, storageData: h.storageData, sessions: h.sessions,
      failStorageSet: key => armed && key.endsWith("/" + id) && ++writes <= 2 })
    const bind = () => Effect.runPromise(peer.contextHooks[0]!({ sessionID, system: [] }))
    const idle = () => Effect.runPromise(peer.idleHooks[0]!({ sessionID, background: [] }))
    const originals = () => peer.prompts.filter(p => p.text === rule.prompt).length
    try {
      await waitUntil(() => peer.automations.size === 1)
      await setImmediate()
      if (stage === "earlier") await bind()
      armed = true
      await idle()
      armed = false
      assert.equal(writes, 2)
      assert.equal(originals(), 1)
      assert.equal(stored().autonomy.pendingPrompt, rule.prompt)
      if (stage === "graceful" || stage === "immediate" || stage === "user" || stage === "replacement text") {
        const missionID = parentID ?? id
        if (stage === "replacement text") stored().autonomy.pendingPrompt = "Replacement"
        if (stage === "user") await peer.emitUserInterrupt(sessionID)
        else await peer.callRpc("control", { missionID, action: "pause", graceful: stage !== "immediate" })
        await waitUntil(() => stored().status === "paused")
        const pending = stored().autonomy.pendingPrompt
        await peer.callRpc("control", { missionID: stage === "user" ? id : missionID, action: "resume" })
        assert.equal(originals(), 1)
        assert.equal(pending, stage === "replacement text" ? "Replacement" : undefined)
        if (stage === "replacement text") assert.equal(peer.prompts.filter(p => p.text === "Replacement").length, 1)
      } else {
        if (stage === "foreign") session.parentID = "ses_other"
        if (stage !== "unbound" && stage !== "earlier") await bind()
        const queue = await holdAccounting(peer)
        try {
          await queue.charge(sessionID, stage === "partial" ? 2 : 8)
          await queue.drain()
        } finally { queue.release() }
        const ignored = stage === "earlier" || stage === "foreign"
        assert.equal(stored().autonomy.tokens, ignored ? 0 : stage === "partial" ? 4 : 10)
        assert.equal(stored().autonomy.cost, ignored ? 0 : 0.1)
        if (!ignored) {
          assert.equal(stored().autonomy.pendingPrompt, undefined)
          assert.equal(stored().autonomy.sharedBusyAt, DateTime.toEpochMillis(busy))
          assert.equal(stored().status, stage === "partial" ? "running" : "paused")
          if (stage !== "partial") assert.equal(stored().autonomy.phase, "budget")
          await idle()
          assert.equal(originals(), 1)
        }
      }
      assert.equal(stored().runs[0].id, runID)
      assert.equal(stored().runs.length, 1)
    } finally { await peer.dispose() }
  })
}

for (const child of [false, true]) for (const stage of ["delayed", "during admission", "changed", "ended", "failure",
  "success", "interrupted", "stale", "new execution", "delayed turn", "late event", "replacement at admission",
  "delayed failure", "ended at admission", "failure at admission", ...(!child ? ["repair"] : [])]) {
  it(`tracks the shared execution through synthetic turns (${stage}, child: ${child})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, create } = await setup({ now })
    const parentID = child ? (await create()).id : undefined
    const rule = { ...calendarRule, kind: "prompt", prompt: "Check release logs" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID, schedules: [rule] })
    const earlier = DateTime.makeUnsafe(now())
    await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
    await h.dispose()
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    stored().runs[0].id = stored().schedules[0].lastRunID = `run_inherited_${id}`
    Object.assign(stored().autonomy, { since: 0, pendingPrompt: rule.prompt })
    const session = h.sessions.get(sessionID)!
    session.time = { busy: earlier }
    const options = { autonomous: true, storageData: h.storageData, sessions: h.sessions, goals: h.goals, now }
    let queue: Awaited<ReturnType<typeof holdAccounting>> | undefined
    let admitting = false
    let reads = 0, writes = 0, replace = false, repair = false
    const first = await createMockPluginHarness({ ...options,
      failStorageSet: key => repair && key.endsWith("/" + id) && ++writes <= 2,
      failSessionGet: sid => {
        if (replace && sid === sessionID && ++reads === 2) {
          if (stage === "replacement at admission") session.time = { busy: DateTime.makeUnsafe(now()) }
          else {
            session.time!.idle = DateTime.makeUnsafe(now())
            session.outcome = "failed"
          }
        }
        return false
      },
      beforeGoalRead: async sid => {
        if (sid !== sessionID || !admitting) return
        admitting = false
        await queue!.charge(sessionID)
        await setImmediate()
      },
    })
    const peers = [first]
    const idle = () => Effect.runPromise(first.idleHooks[0]!({ sessionID, background: [] }))
    const sent = () => peers.flatMap(p => p.prompts.filter(row => row.sessionID === sessionID))
    try {
      await waitUntil(() => first.automations.size === 1)
      await setImmediate()
      const later = stage === "delayed turn" || stage === "delayed failure"
      const delay = later || ["delayed", "during admission", "changed", "ended"].includes(stage)
      if (delay) {
        if (later) await idle()
        queue = await holdAccounting(first)
        await Effect.runPromise(first.contextHooks[0]!({ sessionID, system: [] }))
        admitting = stage === "during admission"
        if (!admitting) await queue.charge(sessionID)
        await setImmediate()
        await idle()
        assert.equal(sent().length, later ? 1 : 0)
        if (stage === "changed") session.time = { busy: DateTime.makeUnsafe(now()) }
        if (stage === "ended" || stage === "delayed failure") {
          session.time!.idle = DateTime.makeUnsafe(now())
          session.outcome = "failed"
        }
        await queue.drain()
        if (stage === "delayed failure") {
          await waitUntil(() => stored().status === "idle", 500)
          assert.equal(sent().length, 1)
          assert.equal(stored().runs[0].status, "failed")
          return
        }
        if (stage === "changed") {
          assert.equal(sent().length, 0)
          await idle()
        }
      } else {
        if (stage === "failure at admission") await idle()
        replace = stage.endsWith("at admission")
        await idle()
        if (stage === "failure at admission") {
          assert.equal(stored().status, "idle")
          assert.equal(sent().length, 1)
          assert.equal(stored().autonomy.turns, 0)
          return
        }
        if (stage === "replacement at admission") {
          assert.equal(sent().length, 0)
          assert.equal(stored().autonomy.pendingPrompt, rule.prompt)
          await idle()
        }
      }
      await waitUntil(() => sent().length > 0)
      assert.equal(sent()[0]!.text, rule.prompt)
      const busyAt = DateTime.toEpochMillis(session.time!.busy!)
      if (stage === "ended" || stage === "ended at admission") {
        assert.equal(stored().autonomy.sharedBusyAt, undefined)
        assert.equal(stored().status, "running")
        return
      }
      assert.equal(stored().autonomy.sharedBusyAt, busyAt)
      if (stage !== "delayed turn") await idle()
      assert.equal(stored().autonomy.turns, 1)
      if (stage === "late event" || stage === "stale") {
        session.time = { busy: DateTime.makeUnsafe(stored().autonomy.since - 1) }
        if (stage === "late event") {
          await first.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400 } })
          await setImmediate()
        } else await idle()
        assert.equal(stored().status, "running")
        assert.equal(sent().length, 2)
        session.time = { busy: earlier }
      }
      if (stage === "new execution") session.time = { busy: DateTime.makeUnsafe(now()) }
      repair = stage === "repair"
      await idle()
      if (repair) assert.equal(writes, 2)
      else assert.equal(stored().autonomy.turns, 2)
      assert.equal(sent().length, 3)
      assert.equal(stored().autonomy.sharedBusyAt, DateTime.toEpochMillis(session.time!.busy!))
      await first.dispose()
      session.time!.idle = DateTime.makeUnsafe(now())
      session.outcome = stage === "failure" ? "failed" : stage === "interrupted" ? "interrupted" : "succeeded"
      peers.push(await createMockPluginHarness(options))
      await waitUntil(() => stored().status !== "running" || stored().autonomy.turns === 3, 600)
      assert.equal(stored().status, stage === "failure" ? "idle" : stage === "interrupted" ? "paused" : "running")
      assert.equal(sent().length, session.outcome === "succeeded" ? 4 : 3)
      if (session.outcome === "succeeded") assert.equal(stored().autonomy.sharedBusyAt, undefined)
    } finally { queue?.release(); for (const peer of peers) await peer.dispose() }
  })
}

for (const adopted of [false, true]) for (const activation of ["readback", "event", "foreign", "previous", "stale", "replaced"]) {
  it(`preserves the queued Goal through a parent pause in mixed history (adopted: ${adopted}, ${activation})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h } = await setup({ autonomous: adopted, now })
    try {
      if (adopted) for (const id of ["ses_parent", "ses_child"]) h.sessions.set(id, { id, title: id, projectID: "prj_demo" })
      const parent = await h.callRpc("create", { title: "Parent", objective: "Verify", sessionID: adopted ? "ses_parent" : undefined })
      const { id, sessionID } = await h.callRpc("create", { title: "Child", objective: "Check", parentID: parent.id,
        sessionID: adopted ? "ses_child" : undefined, schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const prior = { id: "previous", status: "complete" as const, objective: "Prior", updatedAt: now(), boot: "boot", rounds: 0, maxRounds: 20 }
      h.goals.set(sessionID, prior)
      const { command, prompt } = h.ctx.session
      let queued = ""
      const attempts: Array<{ id?: string; text: string }> = []
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.tap(() => Effect.promise(async () => {
          if (i.sessionID === sessionID && !queued) {
            queued = i.text
            h.goals.set(sessionID, null)
          }
          if (i.sessionID !== parent.sessionID || i.text !== "pause") return
          const live = { ...prior, id: activation === "previous" ? prior.id : "new", status: "active" as const,
            objective: activation === "foreign" ? "Independent" : queued, updatedAt: activation === "stale" ? prior.updatedAt : now() }
          if (activation === "event" || activation === "replaced") await h.emitGoalChanged(sessionID, live)
          else h.goals.set(sessionID, live)
        }))),
        prompt: (i: Parameters<typeof prompt>[0]) => {
          if (i.sessionID !== sessionID) return prompt(i)
          attempts.push({ id: i.id, text: i.text })
          return attempts.length === 1 ? Effect.never : prompt(i)
        },
      })
      const launch = h.callRpc("control", { missionID: id, action: "start" })
      await waitUntil(() => attempts.length === 1)
      assert.ok(stored().goal.armingObjective)
      appendCompletedShell(stored(), false, now())
      const history = structuredClone(stored().runs)
      await h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
      await launch
      const receipt = stored().pendingInstruction
      assert.equal(receipt.runID, history[0].id)
      assert.deepEqual(attempts[0], { id: receipt.messageID, text: receipt.text })
      if (activation === "replaced") h.goals.set(sessionID, { ...h.goals.get(sessionID)!, id: "other", updatedAt: now() })
      const live = structuredClone(h.goals.get(sessionID))
      const resume = () => h.callRpc("control", { missionID: parent.id, action: "resume" })
      await resume()
      await resume()
      await setImmediate()
      const owned = activation === "readback" || activation === "event"
      assert.deepEqual(h.prompts.filter(p => p.sessionID === sessionID).map(p => p.text), owned ? [receipt.text] : [])
      assert.deepEqual(attempts.slice(1), owned ? [attempts[0]] : [])
      assert.equal(!!stored().goal.issued, owned)
      if (owned) assert.equal(stored().pendingInstruction, undefined)
      assert.deepEqual(h.goals.get(sessionID), live)
      assert.deepEqual(h.commands.filter(c => c.sessionID === sessionID).map(c => c.text), [queued])
      assert.deepEqual(stored().runs, history)
    } finally { await h.dispose() }
  })
}

it("binds a delayed Goal observation to the coordinator in mixed history", async () => {
  let time = Date.now()
  const now = () => ++time
  const { h, read } = await setup({ autonomous: false, deferGoalCommand: true, now })
  try {
    const { id, sessionID } = await h.callRpc("create", { title: "Mixed", objective: "Verify", start: true,
      schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
    const doc = [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    appendCompletedShell(doc, false, now())
    const runID = doc.runs[0].id
    await h.emitGoalChanged(sessionID, { id: "new", status: "active", objective: h.commands[0]!.text,
      updatedAt: now(), boot: "boot", rounds: 0, maxRounds: 20 })
    const { goal } = await read(id)
    assert.equal(goal.creation.runID, runID)
    assert.equal(goal.readback.runID, runID)
  } finally { await h.dispose() }
})

for (const evidence of ["competing creation", "idle failure", "progress", "previous pass"]) {
  it(`checks delayed Goal evidence after closure in mixed history (${evidence})`, async () => {
    let time = Date.now(), reads = 0, offline = true, refuseClear = false
    const now = () => ++time
    const { h, idle } = await setup({ autonomous: false, now, failGoalRead: () => offline && ++reads > 1,
      failGoalCommand: () => refuseClear })
    try {
      const m = await h.callRpc("create", { title: "Mixed", objective: "Verify",
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const { id, sessionID } = m
      const store = harnessStore(h, m)
      const runtime = new MissionRuntimeV3(h.ctx, store, { now })
      const finish = () => h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      await h.callRpc("control", { missionID: id, action: "start" })
      const original = h.goals.get(sessionID)!
      const live = { ...original, id: "replacement" }
      h.goals.set(sessionID, live)
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      appendCompletedShell(stored(), false, now())
      await runtime.handleGoalChanged(sessionID, live)
      assert.equal(stored().goal.issued, true)
      if (evidence === "idle failure") {
        offline = false
        refuseClear = true
        h.goals.set(sessionID, { ...live, status: "paused", reason: "No progress", updatedAt: now() })
        await idle(sessionID)
        refuseClear = false
      } else await finish()
      assert.deepEqual(stored().pendingGoalClear, { sessionID, goalID: live.id })
      offline = false
      const competing = evidence === "competing creation" || evidence === "idle failure"
      const before = structuredClone(h.goals.get(sessionID))
      if (evidence === "previous pass") {
        await runtime.reconcileStartup()
        await h.callRpc("control", { missionID: id, action: "start" })
        assert.notEqual(stored().goal.readback.runID, stored().reportedRunID)
      }
      await runtime.handleGoalChanged(sessionID, evidence === "progress" ? { ...original, rounds: 1 } : original)
      if (evidence === "previous pass") await finish()
      await runtime.reconcileStartup()
      assert.deepEqual(h.goals.get(sessionID), competing ? before : null)
      assert.equal(h.commands.filter(c => c.text === "clear").length, competing ? 0 : evidence === "previous pass" ? 2 : 1)
      assert.equal(stored().pendingGoalClear, undefined)
    } finally { await h.dispose() }
  })
}

for (const stage of ["active", "another command", "after report", "next pass"]) {
  it(`revokes a competing Goal with a persisted command receipt in mixed history (${stage})`, async () => {
    let time = Date.now(), reads = 0
    const now = () => ++time
    const { h } = await setup({ autonomous: false, now, failGoalRead: () => ++reads > 1 })
    let peer = h, offline = false
    try {
      const m = await h.callRpc("create", { title: "Mixed", objective: "Verify", start: true,
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const { id, sessionID } = m
      const original = h.goals.get(sessionID)!
      const live = { ...original, id: "replacement" }
      h.goals.set(sessionID, live)
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      appendCompletedShell(stored(), false, now())
      await new MissionRuntimeV3(h.ctx, harnessStore(h, m), { now }).handleGoalChanged(sessionID, live)
      assert.equal(stored().goal.issued, true)
      // Existing documents can name the command that was last at observation.
      stored().goal.readback.runID = stored().runs.at(-1).id
      if (stage !== "active") {
        stored().runs.push({ ...stored().runs.at(-1), id: "second", startedAt: now(), endedAt: now() })
      }
      await h.dispose()
      peer = await createMockPluginHarness({ now, skipStartupReconcile: true, failGoalRead: () => offline,
        storageData: h.storageData, sessions: h.sessions, goals: h.goals })
      const runtime = new MissionRuntimeV3(peer.ctx, harnessStore(peer, m), { now })
      const finish = () => peer.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      if (stage === "after report") {
        offline = true
        await finish()
        offline = false
        assert.equal(stored().pendingGoalClear.goalID, live.id)
      }
      if (stage === "next pass") {
        await finish()
        await peer.callRpc("control", { missionID: id, action: "start" })
      }
      await runtime.handleGoalChanged(sessionID, original)
      if (stage !== "after report") await finish()
      await runtime.reconcileStartup()
      assert.deepEqual(peer.goals.get(sessionID), stage === "next pass" ? null : live)
      assert.equal(peer.commands.filter(c => c.text === "clear").length, stage === "next pass" ? 2 : 0)
      assert.equal(stored().pendingGoalClear, undefined)
    } finally { await peer.dispose() }
  })
}

for (const stage of ["original", "another command", "progress", "late", "boot", "objective", "session",
  "other pass", "other receipt", "missing readback", "other rule", "replacement", "before pass", "after report",
  "other window", "before dispatch", "previous ID", "stale command",
  "during pause", "after resume", "replacement during pause", "replacement after resume"]) {
  it(`checks a persisted Goal creation after reload in mixed history (${stage})`, async () => {
    let time = Date.now(), reads = 0
    const now = () => ++time
    const pause = stage.endsWith("pause") || stage.endsWith("resume")
    let missRead = (_sid: string) => false
    const { h } = await setup({ autonomous: false, now, failGoalRead: sid => missRead(sid) })
    let peer = h
    try {
      const parent = pause ? await h.callRpc("create", { title: "Parent", objective: "Review", start: true }) : undefined
      missRead = sid => h.commands.some(c => c.sessionID === sid) && ++reads <= 2
      const m = await h.callRpc("create", { title: "Mixed", objective: "Verify", start: true, parentID: parent?.id,
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const { id, sessionID } = m
      assert.equal(reads, 2)
      const original = h.goals.get(sessionID)!
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      appendCompletedShell(stored(), false, now())
      const progress = { ...original, rounds: 1, updatedAt: now() }
      h.goals.set(sessionID, progress)
      await new MissionRuntimeV3(h.ctx, harnessStore(h, m), { now }).handleGoalChanged(sessionID, progress)
      const { goal, runs } = stored()
      assert.ok(goal.creation && goal.readback && !goal.issued)
      // A persisted observation may identify the command at the tail of history.
      goal.creation.runID = goal.readback.runID = runs[1].id
      if (stage === "another command") runs.push({ ...runs[1], id: "second", endedAt: now() })
      if (stage === "session") goal.creation.sessionID = "other"
      if (stage === "other pass") {
        Object.assign(runs[0], { status: "completed", endedAt: now() })
        runs.push({ id: "next", trigger: "manual", status: "running", startedAt: now() })
      }
      if (stage === "other receipt") goal.readback.runID = "other"
      if (stage === "missing readback") delete goal.readback
      if (stage === "other rule") runs[1].scheduleID = calendarRule.id
      if (stage === "before pass") runs[0].startedAt = original.updatedAt + 1
      if (stage === "other window") goal.readback.armingUntil++
      if (stage === "previous ID") goal.readback.armingPreviousID = original.id
      if (stage === "stale command") runs[1].endedAt = runs[0].startedAt - 1
      await h.dispose()
      peer = await createMockPluginHarness({ now, skipStartupReconcile: true,
        storageData: h.storageData, sessions: h.sessions, goals: h.goals })
      const runtime = new MissionRuntimeV3(peer.ctx, harnessStore(peer, m), { now })
      await runtime.reconcileStartup()
      assert.ok(!stored().goal.issued)
      const resume = () => peer.callRpc("control", { missionID: parent.id, action: "resume" })
      if (parent) {
        await peer.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
        assert.equal(stored().status, "paused")
        if (stage.endsWith("resume")) await resume()
      }
      if (stage.startsWith("replacement")) peer.goals.set(sessionID, { ...progress, id: "replacement" })
      const before = structuredClone(peer.goals.get(sessionID))
      const event = { ...original }
      const finish = () => peer.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      if (stage === "after report") await finish()
      if (stage === "boot") event.boot = "other"
      if (stage === "objective") event.objective = "Other"
      if (stage === "progress") event.rounds = 1
      if (stage === "late") event.updatedAt = goal.creation.armingUntil + 1
      if (stage === "before dispatch") event.updatedAt = goal.creation.armingAt - 1
      await runtime.handleGoalChanged(sessionID, event)
      if (stage.endsWith("pause")) await resume()
      if (stage === "after report") await runtime.reconcileStartup()
      else await finish()
      const owned = stage === "original" || stage === "another command" || stage === "during pause" || stage === "after resume"
      assert.equal(stored().status, "idle")
      assert.equal(peer.commands.filter(c => c.text === "clear").length, Number(owned))
      assert.deepEqual(peer.goals.get(sessionID), owned ? null : before)
    } finally { await peer.dispose() }
  })
}

for (const mixed of ["none", "parent", "child", "both"]) for (const reload of [false, true]) {
  it(`waits for the only reporting child in mixed history (${mixed}, reload: ${reload})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h } = await setup({ now })
    const sessionID = "ses_adopted"
    h.sessions.set(sessionID, { id: sessionID, title: "Existing", projectID: "prj_demo" })
    const schedules = [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }]
    const stored = (id: string) => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    let host = h
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Verify", sessionID, start: true, schedules })
      const child = await h.callRpc("create", { title: "Child", objective: "Check", parentID: parent.id, start: true, schedules })
      if (mixed === "parent" || mixed === "both") appendCompletedShell(stored(parent.id), false, now())
      if (mixed === "child" || mixed === "both") appendCompletedShell(stored(child.id), false, now())
      const before = structuredClone(stored(parent.id).runs)
      const [run, ...history] = structuredClone(stored(child.id).runs)
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sessionID)
      assert.equal(wait.waitingForChildren, true)
      assert.equal(stored(parent.id).goal.childWait.runID, before[0].id)
      if (reload) {
        await h.dispose()
        host = await createMockPluginHarness({ autonomous: true, now, storageData: h.storageData, sessions: h.sessions, goals: h.goals })
        await waitUntil(() => host.automations.size === 4)
      }
      assert.equal(host.goals.get(sessionID)?.status, "paused")
      assert.deepEqual(stored(parent.id).runs, before)
      assert.deepEqual(stored(child.id).runs, [run, ...history])
      await host.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
      await host.emitToolSuccess(child.sessionID)
      await host.emitToolSuccess(child.sessionID)
      await setImmediate()
      assert.equal(host.goals.get(sessionID)?.status, "active")
      const commands = host === h ? h.commands : [...h.commands, ...host.commands]
      assert.deepEqual(commands.filter(c => c.sessionID === sessionID && ["pause", "resume"].includes(c.text)).map(c => c.text),
        ["pause", "resume"])
      assert.deepEqual(stored(parent.id).runs, before)
      const after = stored(child.id).runs
      assert.ok(after[0].endedAt >= run.startedAt)
      assert.deepEqual(after, [{ ...run, status: "completed", endedAt: after[0].endedAt, summary: "Done" }, ...history])
    } finally { await host.dispose() }
  })
}

for (const reload of [false, true]) for (const commandFirst of [false, true]) for (const paused of [false, true]) {
  for (const evidence of ["creation", "progress", "other boot", "none"]) {
    it(`checks native Goal creation in mixed history (${evidence}, paused: ${paused}, command first: ${commandFirst}, reload: ${reload})`, async () => {
      let time = Date.now(), misses = 0
      const now = () => ++time
      let missRead = (_sid: string) => false
      const { h } = await setup({ autonomous: false, now, failGoalRead: sid => missRead(sid) })
      let peer = h
      try {
        const parent = await h.callRpc("create", { title: "Parent", objective: "Review", start: true })
        missRead = sid => h.commands.some(c => c.sessionID === sid) && ++misses <= 2
        const m = await h.callRpc("create", { title: "Mixed", objective: "Verify", parentID: parent.id, start: true,
          schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
        const { id, sessionID } = m
        assert.equal(misses, 2)
        const original = h.goals.get(sessionID)!
        const observed = { ...original, id: evidence === "creation" ? original.id : "replacement", rounds: 1, updatedAt: now() }
        const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
        if (commandFirst) appendCompletedShell(stored(), false, now())
        h.goals.set(sessionID, observed)
        let runtime = new MissionRuntimeV3(h.ctx, harnessStore(h, m), { now })
        await runtime.handleGoalChanged(sessionID, observed)
        assert.ok(stored().goal.creation && stored().goal.readback && !stored().goal.issued)
        if (!commandFirst) appendCompletedShell(stored(), false, now())
        if (reload) {
          await h.dispose()
          peer = await createMockPluginHarness({ now, skipStartupReconcile: true,
            storageData: h.storageData, sessions: h.sessions, goals: h.goals })
          runtime = new MissionRuntimeV3(peer.ctx, harnessStore(peer, m), { now })
          await runtime.reconcileStartup()
        }
        const resume = () => peer.callRpc("control", { missionID: parent.id, action: "resume" })
        await peer.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
        if (!paused) await resume()
        assert.equal(stored().status, paused ? "paused" : "running")
        if (evidence !== "none") await runtime.handleGoalChanged(sessionID, {
          ...original, id: observed.id, rounds: evidence === "progress" ? 1 : 0, boot: evidence === "other boot" ? "other" : original.boot,
        })
        if (paused) await resume()
        await resume()
        const owned = evidence === "creation"
        const live = structuredClone(peer.goals.get(sessionID))
        assert.equal(live?.id, observed.id)
        const issued = !!stored().goal.issued
        await peer.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        const clears = peer.commands.filter(c => c.sessionID === sessionID && c.text === "clear")
        assert.deepEqual([issued, clears.length, peer.goals.get(sessionID)], owned ? [true, 1, null] : [false, 0, live])
      } finally { await peer.dispose() }
    })
  }
}

for (const stage of ["original", "other pass", "other session", "other window", "other rule", "other boot", "replacement",
  "intervening pass", "duplicate ID", "stale command", "other coordinator"]) {
  it(`checks split Goal receipts across a parent pause in mixed history (${stage})`, async () => {
    let time = Date.now()
    const now = () => ++time
    let observe = async (_sid: string) => {}
    const { h } = await setup({ autonomous: false, now, beforeGoalRead: sid => observe(sid) })
    let peer = h
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Review", start: true })
      const m = await h.callRpc("create", { title: "Mixed", objective: "Verify", parentID: parent.id,
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const { id, sessionID } = m
      let original: ReturnType<typeof h.goals.get>
      observe = async sid => {
        const live = h.goals.get(sid)
        if (sid !== sessionID || !live || original) return
        original = live
        h.goals.set(sid, { ...live, rounds: 1, updatedAt: now() })
      }
      await h.callRpc("control", { missionID: id, action: "start" })
      assert.ok(original)
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      appendCompletedShell(stored(), false, now())
      await h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
      const { goal, runs } = stored()
      assert.equal(goal.readback.runID, runs[0].id)
      // The pause can name the command appended after the first observation.
      goal.creation.runID = runs[1].id
      if (stage === "other pass" || stage === "other coordinator") {
        if (stage === "other coordinator") goal.creation.runID = runs[0].id
        runs.unshift({ ...runs[0], id: "prior", status: "completed", endedAt: runs[0].startedAt })
        goal.readback.runID = "prior"
      }
      if (stage === "intervening pass") runs.splice(1, 0, { ...runs[1], id: "other", trigger: "manual" })
      if (stage === "duplicate ID") runs.push({ ...runs[1] })
      if (stage === "stale command") runs[1].endedAt = runs[0].startedAt - 1
      if (stage === "other session") goal.readback.sessionID = "other"
      if (stage === "other window") goal.readback.armingAt--
      if (stage === "other rule") runs[1].scheduleID = calendarRule.id
      await h.dispose()
      peer = await createMockPluginHarness({ now, skipStartupReconcile: true,
        storageData: h.storageData, sessions: h.sessions, goals: h.goals })
      await peer.callRpc("control", { missionID: parent.id, action: "resume" })
      if (stage === "replacement") peer.goals.set(sessionID, { ...peer.goals.get(sessionID)!, id: "replacement" })
      const before = structuredClone(peer.goals.get(sessionID))
      const runtime = new MissionRuntimeV3(peer.ctx, harnessStore(peer, m), { now })
      await runtime.handleGoalChanged(sessionID, stage === "other boot" ? { ...original, boot: "other" } : original)
      await peer.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      assert.equal(stored().status, "idle")
      assert.equal(peer.commands.filter(c => c.sessionID === sessionID && c.text === "clear").length, Number(stage === "original"))
      assert.deepEqual(peer.goals.get(sessionID), stage === "original" ? null : before)
    } finally { await peer.dispose() }
  })
}

for (const stage of ["same daemon", "new daemon", "command during recovery", "replacement", "other pass", "changed pause", "limit", "refused"]) {
  it(`binds the adopted Goal restart to its coordinator in mixed history (${stage})`, async () => {
    let time = Date.now(), queued = 0, reads = 0
    const now = () => ++time
    const { h } = await setup({ now })
    const sessionID = "ses_adopted"
    h.sessions.set(sessionID, { id: sessionID, title: "Existing", projectID: "prj_demo" })
    const goal = { id: "prior", objective: "Existing", status: "active" as const, updatedAt: now(), boot: "boot-1", rounds: 0, maxRounds: 10 }
    h.goals.set(sessionID, goal)
    const { id } = await h.callRpc("create", { title: "Mixed", objective: "Verify", sessionID, start: true,
      schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const runID = stored().runs[0].id
    const pause = { ...goal, status: "paused" as const, reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() }
    const { command } = h.ctx.session
    Object.assign(h.ctx.session, { command: (i: Parameters<typeof command>[0]) => i.text === "resume" ?
      Effect.sync(() => { queued++ }) : command(i) })
    try {
      if (stage !== "command during recovery") appendCompletedShell(stored(), false, now())
      await h.emitGoalChanged(sessionID, pause)
      assert.equal(queued, 1)
      if (stage === "command during recovery") appendCompletedShell(stored(), false, now())
    } finally { await h.dispose() }
    const receipt = structuredClone(stored().goal.restartPending)
    if (stage === "other pass") stored().runs[0].id = "run_other"
    const history = structuredClone(stored().runs)
    if (stage !== "same daemon") stored().goal.restartPending.queueID = "previous-daemon"
    if (stage === "limit") stored().goal.restartResumes = 3
    if (stage === "replacement") h.goals.set(sessionID, { ...pause, id: "different" })
    if (stage === "changed pause") h.goals.set(sessionID, { ...pause, updatedAt: pause.updatedAt - 1 })
    let refuse = stage === "refused"
    const next = await createMockPluginHarness({ autonomous: true, now, storageData: h.storageData, sessions: h.sessions, goals: h.goals,
      failGoalCommand: () => refuse, beforeGoalRead: async sid => { if (sid === sessionID) reads++ } })
    try {
      await waitUntil(() => reads >= 2 || stored().status !== "running", 600)
      await setImmediate()
      assert.equal(receipt.runID, runID)
      assert.equal(receipt.pausedAt, pause.updatedAt)
      assert.deepEqual(stored().runs[1], history[1])
      if (stage === "limit") {
        assert.equal(stored().runs[0].status, "failed")
        assert.equal(next.commands.filter(c => c.text === "resume").length, 0)
        return
      }
      if (refuse) {
        assert.equal(stored().goal.restartResumes, 1)
        refuse = false
      }
      await next.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      await Effect.runPromise(next.idleHooks[0]!({ sessionID, background: [] }))
      const retried = stage === "new daemon" || stage === "command during recovery" || stage === "refused"
      assert.equal(next.commands.filter(c => c.text === "resume").length, Number(retried))
      assert.equal(next.goals.get(sessionID)?.status, retried ? "active" : "paused")
      assert.equal(stored().goal.restartResumes, retried ? 2 : 1)
      assert.deepEqual(stored().runs, history)
    } finally { await next.dispose() }
  })
}

for (const marked of [false, true]) for (const stage of ["opening", "synthetic", "during watch", "replacement"]) {
  it(`watches the active coordinator in mixed history (marked: ${marked}, ${stage})`, async () => {
    let time = Date.now(), reads = 0
    const now = () => ++time
    const { h, idle } = await setup({ now })
    const { id, sessionID } = await h.callRpc("create", { title: "Mixed", objective: "Verify", start: true,
      schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const runID = stored().runs[0].id
    const session = h.sessions.get(sessionID)!
    session.time = { busy: DateTime.makeUnsafe(now()) }
    try { if (stage !== "opening") await idle(sessionID) } finally { await h.dispose() }
    if (stage !== "during watch") appendCompletedShell(stored(), marked, now())
    const next = await createMockPluginHarness({ autonomous: true, now, sessions: h.sessions, storageData: h.storageData,
      failSessionGet: () => { reads++; return false } })
    try {
      await waitUntil(() => reads > 0 && next.automations.size === 2)
      await setImmediate()
      if (stage === "during watch") appendCompletedShell(stored(), marked, now())
      if (stage === "replacement") stored().runs[0].id = "run_replacement"
      const shell = structuredClone(stored().runs[1])
      session.time.idle = DateTime.makeUnsafe(now())
      session.outcome = "succeeded"
      await next.emitSessionIdle(sessionID)
      await next.emitSessionIdle(sessionID)
      if (stage !== "replacement") await waitUntil(() => next.prompts.length > 0, 500)
      else await new Promise(resolve => setTimeout(resolve, 65))
      const turn = stage === "opening" ? 1 : 2
      assert.deepEqual(next.prompts.map(p => (p as any).metadata), stage === "replacement" ? [] : [{ missionID: id, runID, turn }])
      assert.deepEqual(stored().runs[1], shell)
      if (stage !== "replacement") {
        await next.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        assert.equal(stored().runs[0].status, "completed")
        assert.deepEqual(stored().runs[1], shell)
      }
    } finally { await next.dispose() }
  })
}

for (const stage of ["imported", "dev", "shell", "next coordinator", "next finished"]) {
  it(`attributes delayed usage only to the bound coordinator (${stage})`, async () => {
    const { h, read } = await setup({ runShell: async () => ({ exitCode: 0, output: "ok" }) })
    try {
      const m = await h.callRpc("create", { title: "Mixed", objective: "Verify", start: true, tokenBudget: 10,
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const { sessionID } = m
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
      const imported = stage === "imported" || stage === "dev"
      if (imported) appendCompletedShell(stored(), stage === "imported", Date.now())
      await Effect.runPromise(h.contextHooks[0]!({ sessionID, system: [] }))
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      if (!imported) assert.equal((await h.callTool("codenomad_mission_tick",
        { missionID: m.id, scheduleID: stage === "shell" ? "sh" : calendarRule.id }, sessionID)).outcome, "fired")
      if (stage === "next finished") await h.callTool("mission_report", { outcome: "completed", summary: "Done again" }, sessionID)
      await h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
        tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
      if (!stage.startsWith("next")) await waitUntil(() => stored().autonomy.tokens === 10, 500)
      await setImmediate()
      const doc = await read(m.id)
      assert.deepEqual([doc.status, doc.autonomy.tokens, doc.autonomy.cost],
        stage === "next coordinator" ? ["running", 0, 0] : stage === "next finished" ? ["idle", 0, 0] : ["idle", 10, 0.1])
    } finally { await h.dispose() }
  })
}

it("recovers from a transient storage write error after quota retry delivery without duplicating an active retry on reload", async () => {
  let failWrite = false
  let now = Date.now()
  const h = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => now,
    failStorageSet: () => failWrite,
  })
  try {
    const m = await h.callRpc("create", { title: "Quota", objective: "Check" })
    await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 429, type: "provider.quota", message: "Busy" } })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
    await waitUntil(() => stored()?.autonomy?.phase === "quota")
    // Force an immediate cooldown timer on a replacement harness, then fail the post-synthetic save.
    stored().autonomy.retryAt = now - 1
    await h.dispose()
    const reloaded = await createMockPluginHarness({
      autonomous: true,
      storageData: h.storageData,
      sessions: h.sessions,
      now: () => now,
      failStorageSet: () => failWrite,
    })
    try {
      failWrite = true
      await waitUntil(() => reloaded.prompts.length === 1)
      await new Promise(resolve => setTimeout(resolve, 25))
      assert.equal((await reloaded.callRpc("document", { missionID: m.id })).mission.autonomy.phase, "quota")
      failWrite = false
      // Reload while the delivered retry is still busy executing: must not send a duplicate retry.
      h.sessions.get(m.sessionID)!.time = { busy: DateTime.makeUnsafe(now) }
      await reloaded.dispose()
      const reloadedBusy = await createMockPluginHarness({
        autonomous: true,
        storageData: h.storageData,
        sessions: h.sessions,
        now: () => now,
      })
      try {
        await new Promise(resolve => setTimeout(resolve, 25))
        assert.equal(reloadedBusy.prompts.length, 0)
        // Once the executing retry goes idle, idle() advances cleanly out of quota.
        await Effect.runPromise(reloadedBusy.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
        const after = (await reloadedBusy.callRpc("document", { missionID: m.id })).mission
        assert.equal(after.autonomy.phase, "working")
        assert.equal(reloadedBusy.prompts.length, 1)
      } finally { await reloadedBusy.dispose() }
    } finally { await reloaded.dispose() }
  } finally { await h.dispose() }
})
