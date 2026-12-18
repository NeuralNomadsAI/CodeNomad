import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { createMockPluginHarness, waitUntil } from "./test-harness"
import { calendarRule, setup } from "./test-autonomy"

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
