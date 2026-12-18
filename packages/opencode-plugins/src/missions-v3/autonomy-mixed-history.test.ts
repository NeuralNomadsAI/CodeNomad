import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import { createMockPluginHarness, harnessStore, waitUntil } from "./test-harness"
import { appendCompletedShell, calendarRule, setup } from "./test-autonomy"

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
