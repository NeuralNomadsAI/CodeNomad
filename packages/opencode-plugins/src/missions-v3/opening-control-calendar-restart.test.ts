import assert from "node:assert/strict"
import { it } from "node:test"
import { Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON } from "./runtime"
import { missionDocKey } from "./schema"
import { createMockPluginHarness, suspendCalendar, tickArgs, waitUntil, type MockHarness } from "./test-harness"
import { brief, conflict, schedules, holdOpening, runtimeFor } from "./test-opening-control"

for (const timing of ["before", "during", "manual pause"]) {
  it(`recovers an unseen initial goal blocked by calendar suspension (${timing})`, async () => {
    let target = "", calendar = "", reads = 0
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => {
        if (id === target && ++reads === 2 && timing === "during") await suspendCalendar(h, calendar)
      } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      calendar = root.id
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, { command: () => Effect.void })
      const opening = holdOpening(h)
      const launch = h.callRpc("create", { ...brief, parentID: root.id, start: true })
      try {
        await opening.waiting
        if (timing !== "during") await suspendCalendar(h, calendar)
      } finally { opening.release() }
      const child = await launch
      Object.assign(h.ctx.session, { command })
      target = child.sessionID
      const runtime = runtimeFor(h, root)
      assert.ok((await runtime.store.get(child.id))?.goal?.armingObjective)
      assert.equal(await runtime.reconcileStartup({ missionIDs: [child.id], retryDelayMs: 0 }), 0)
      assert.equal((await runtime.store.get(calendar))?.status, "paused")
      assert.equal(h.goals.has(target), false)
      if (timing === "manual pause") h.goals.set(target, {
        id: "another", status: "paused", reason: "Paused by the user", objective: "Independent",
        updatedAt: child.updatedAt + 1, rounds: 0, maxRounds: 20, boot: "boot_1",
      })
      await h.callRpc("control", { missionID: calendar, action: "resume" })
      if (timing === "manual pause") await new Promise(resolve => setTimeout(resolve, 300))
      else await waitUntil(() => h.goals.get(target)?.status === "active", 850)
      const after = await runtime.store.get(child.id)
      if (timing !== "manual pause") {
        assert.equal(after?.goal?.goalID, h.goals.get(target)?.id)
        assert.equal(after?.goal?.blockedRestart, undefined)
        await h.callRpc("control", { missionID: calendar, action: "resume" })
        await new Promise(resolve => setImmediate(resolve))
      }
      assert.equal(h.commands.length, timing === "manual pause" ? 0 : 1)
      assert.equal(h.goals.get(target)?.status, timing === "manual pause" ? "paused" : "active")
      assert.deepEqual(after?.runs, child.runs)
      if (timing !== "during") assert.equal(h.prompts.length, 0)
    } finally { await h.dispose() }
  })
}

it("remembers a restart blocked during the final goal read of a change event", async () => {
  let target = "", calendar = ""
  const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
    beforeGoalRead: async id => {
      if (id !== target) return
      target = ""
      await suspendCalendar(h, calendar)
    } })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const sid = child.sessionID
    target = sid
    calendar = root.id
    const active = h.goals.get(sid)!
    await h.emitGoalChanged(sid, { ...active, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: active.updatedAt + 1 })
    assert.equal((await h.callRpc("document", { missionID: calendar })).mission.status, "paused")
    assert.equal(h.goals.get(sid)?.status, "paused")
    await h.callRpc("control", { missionID: calendar, action: "resume" })
    await waitUntil(() => h.goals.get(sid)?.status === "active", 850)
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    assert.equal(h.goals.get(sid)?.id, active.id)
  } finally { await h.dispose() }
})

for (const mode of ["unarmed", "armed", "start", "moved in", "moved out"]) {
  it(`revokes only pending openings under the suspended calendar (${mode})`, async () => {
    const armed = mode === "armed" || mode === "start"
    const movedOut = mode === "moved out"
    let refused = false
    const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalCommand: () => refused })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const sibling = await h.callRpc("create", { ...brief, parentID: root.id })
      const active = h.goals.get(sibling.sessionID)
      const branch = mode.startsWith("moved") && await h.callRpc("create", {
        ...brief, start: false, parentID: movedOut ? root.id : null,
      })
      const notes = "Manual run: inspect the release notes"
      const input = { ...brief, notes, parentID: branch ? branch.id : root.id }
      const draft = mode === "start" && await h.callRpc("create", { ...input, start: false })
      const prompts = h.prompts.length
      const opening = holdOpening(h)
      refused = !armed
      const launch = draft ? h.callRpc("control", { missionID: draft.id, action: "start" }).then(r => r.mission)
        : h.callRpc("create", { ...input, start: true })
      try {
        await opening.waiting
        if (branch) await h.callRpc("update", { missionID: branch.id, parentID: movedOut ? null : root.id })
        await suspendCalendar(h, root.id)
      } finally { opening.release() }
      const child = await launch
      assert.equal(h.prompts.length - prompts, movedOut ? 1 : 0)
      const current = (await h.callRpc("document", { missionID: child.id })).mission
      assert.equal(current.status, armed || movedOut ? "running" : "failed")
      assert.equal(current.runs.at(-1).status, current.status)
      assert.equal(h.goals.get(child.sessionID)?.status, armed ? "active" : undefined)
      assert.deepEqual(h.goals.get(sibling.sessionID), active)
      assert.deepEqual(h.interruptedSessions, [])
      refused = false
      if (armed) await h.callRpc("update", { missionID: child.id, notes: "Next pass" })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      const delivered = h.prompts.slice(prompts).filter(p => p.sessionID === child.sessionID)
      assert.equal(delivered.length, armed || movedOut ? 1 : 0)
      if (armed) assert.ok(delivered[0]!.text.includes(notes))
      const saved = await runtimeFor(h, root).store.get(child.id)
      assert.equal(saved?.pendingInstruction, undefined)
      assert.deepEqual(saved?.runs, current.runs)
    } finally { await h.dispose() }
  })
}

for (const mismatch of [false, true]) {
  it(`binds a restart to the initial arming proof after losing goal confirmation (mismatch: ${mismatch})`, async () => {
    let missing = false
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: () => { const once = missing; missing = false; return once } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.tap(() => Effect.sync(() => { missing = true }))),
      })
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      Object.assign(h.ctx.session, { command })
      const sid = child.sessionID
      const read = async () => (await h.callRpc("document", { missionID: child.id })).mission
      const initial = await read()
      assert.ok(initial.goal.armingObjective)
      assert.equal(initial.goal.goalID, undefined)
      await suspendCalendar(h, root.id)
      const active = h.goals.get(sid)!
      const paused = { ...active, status: "paused" as const, reason: MISSION_GOAL_RESTART_REASON,
        objective: mismatch ? "Replacement" : active.objective, updatedAt: active.updatedAt + 1 }
      await h.emitGoalChanged(sid, paused)
      assert.equal(h.goals.get(sid)?.status, "paused")
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      if (mismatch) await new Promise(resolve => setTimeout(resolve, 300))
      else await waitUntil(() => h.goals.get(sid)?.status === "active", 800)
      const after = await read()
      assert.equal(h.commands.filter(c => c.text === "resume").length, mismatch ? 0 : 1)
      assert.equal(after.goal.goalID, mismatch ? undefined : paused.id)
      assert.equal(!!after.goal.issued, !mismatch)
      assert.equal(after.goal.restartResumes, mismatch ? 0 : 1)
      assert.deepEqual(after.runs, initial.runs)
    } finally { await h.dispose() }
  })
}

for (const event of ["report", "delete"]) for (const action of [
  "resume", "start", "detach", "move branch", "retry resume", "suspend during retry",
]) {
  it(`rechecks a running descendant's wait after calendar reactivation (${event}, ${action})`, async () => {
    let target = "", reads = 0, calendar = "", suspended = false, reject = false
    const h: MockHarness = await createMockPluginHarness({
      skipStartupReconcile: true,
      failGoalCommand: () => reject,
      failGoalRead: id => id === target && reads === 1,
      beforeGoalRead: async id => {
        if (id !== target) return
        if (++reads !== (event === "report" ? 3 : 4) || action !== "suspend during retry") return
        await suspendCalendar(h, calendar)
        suspended = true
      },
    })
    try {
      const host = action === "move branch" && await h.callRpc("create", brief)
      const root = await h.callRpc("create", { ...brief, schedules, parentID: host ? host.id : null })
      calendar = root.id
      const sibling = action === "retry resume" && await h.callRpc("create", { ...brief, parentID: root.id })
      if (sibling) await h.callRpc("control", { missionID: sibling.id, action: "pause", graceful: true })
      const branch = host && await h.callRpc("create", { ...brief, parentID: root.id, start: false })
      const child = await h.callRpc("create", { ...brief, parentID: branch ? branch.id : root.id })
      const leaf = await h.callRpc("create", { ...brief, parentID: child.id })
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, child.sessionID)
      assert.ok(wait.waitingForChildren)
      if (action !== "suspend during retry") await suspendCalendar(h, root.id)
      target = child.sessionID
      if (event === "report") await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, leaf.sessionID)
      else await h.callRpc("delete", { missionID: leaf.id, deleteSessions: false })
      if (action === "suspend during retry") await waitUntil(() => suspended, 700)
      await new Promise(resolve => setImmediate(resolve))
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: child.sessionID, background: [] }))
      assert.equal(h.commands.some(c => c.text === "resume" && c.sessionID === target), false)
      assert.equal(h.goals.get(child.sessionID)?.status, "paused")
      assert.ok((await h.callRpc("document", { missionID: child.id })).mission.goal.childWait)
      if (action === "detach") await h.callRpc("update", { missionID: child.id, parentID: null })
      else if (branch) await h.callRpc("update", { missionID: branch.id, parentID: host.id })
      else {
        const resume = () => h.callRpc("control", { missionID: root.id, action: action === "start" ? "start" : "resume" })
        if (sibling) {
          reject = true
          await assert.rejects(resume(), conflict)
          reject = false
        }
        assert.equal((await resume()).mission.status, action === "start" ? "running" : "idle")
      }
      await waitUntil(() => h.goals.get(child.sessionID)?.status === "active", 700)
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.goal.childWait, undefined)
      assert.deepEqual(mission.runs, child.runs)
      assert.equal(h.commands.filter(c => c.text === "resume" && c.sessionID === target).length, 1)
    } finally { await h.dispose() }
  })
}

for (const action of ["start", "resume"]) for (const timing of [1, 2]) {
  it(`withholds the goal when an ancestor calendar suspends during ${action} read ${timing}`, async () => {
    let target = "", calendar = "", reads = 0
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => {
        if (id !== target || ++reads !== timing) return
        target = ""
        await suspendCalendar(h, calendar)
      } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const child = await h.callRpc("create", { ...brief, parentID: root.id, start: action === "resume" })
      if (action === "resume") await h.callRpc("control", { missionID: child.id, action: "pause", graceful: true })
      const commands = h.commands.length, prompts = h.prompts.length
      calendar = root.id
      target = child.sessionID
      const launch = h.callRpc("control", { missionID: child.id, action })
      if (action === "resume") await assert.rejects(launch, conflict)
      else await launch
      assert.equal((await h.callRpc("document", { missionID: calendar })).mission.status, "paused")
      assert.deepEqual([h.commands.length - commands, h.prompts.length - prompts], [0, 0])
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.status, action === "resume" ? "paused" : "failed")
      assert.equal(h.goals.get(child.sessionID)?.status, action === "resume" ? "paused" : undefined)
    } finally { await h.dispose() }
  })
}

for (const stage of ["refusal", "refusal during send", "pause", "create", "one-shot", "replacement"]) {
  it(`preserves an adopted opening through the parent pause decision (${stage})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => ++now })
    try {
      const parent = await h.callRpc("create", brief)
      const sid = "ses_adopted"
      h.sessions.set(sid, { id: sid, title: "Existing", projectID: parent.projectID })
      const original = { id: "original", objective: "Existing work", status: "active" as const,
        rounds: 2, maxRounds: 20, boot: "boot_1", updatedAt: 1234 }
      h.goals.set(sid, original)
      const note = "Check the adopted conversation's release notes"
      const input = { ...brief, parentID: parent.id, sessionID: sid, notes: note }
      const once = stage === "one-shot"
      const rule = { ...schedules[0], kind: "prompt", prompt: note, trigger: { type: "at", at: new Date(now + 60_000).toISOString() } }
      const draft = stage === "create" ? undefined : await h.callRpc("create", {
        ...input, start: false, ...(once ? { schedules: [rule] } : {}),
      })
      const id = draft?.schedules[0]?.automationID
      now += 60_000
      const opening = holdOpening(h)
      const launch = !draft ? h.callRpc("create", input) : once
        ? h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
        : h.callRpc("control", { missionID: draft.id, action: "start" })
      const delivered = () => h.prompts.filter(p => p.sessionID === sid).length
      const refused = stage.startsWith("refusal")
      let during = 0
      try {
        await opening.waiting
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => {
            if (i.sessionID !== parent.sessionID || i.text !== "pause") return command(i)
            return Effect.promise(async () => {
              if (stage !== "refusal") {
                opening.release()
                await launch
                during = delivered()
              }
            }).pipe(Effect.andThen(refused ? Effect.fail(new Error("pause refused")) : command(i)))
          },
        })
        const pause = h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
        if (refused) await assert.rejects(pause, conflict)
        else await pause
      } finally { opening.release() }
      const result = await launch
      const child = draft ?? result
      const { mission } = await h.callRpc("document", { missionID: child.id })
      if (once) {
        assert.equal(result.outcome, "fired")
        assert.equal(result.runID, mission.runs[0].id)
      }
      const root = (await h.callRpc("document", { missionID: parent.id })).mission
      assert.deepEqual([root.status, mission.status, mission.runs[0].status, root.nodes[0].status],
        refused ? ["running", "running", "running", "running"] : ["paused", "paused", "running", "blocked"])
      assert.equal(during, 0)
      assert.equal(opening.attempts, 1)
      assert.equal(delivered(), refused ? 1 : 0)
      if (refused) {
        assert.deepEqual(h.goals.get(sid), original)
        assert.deepEqual(h.commands.filter(c => c.sessionID === sid), [])
      } else {
        const { store } = runtimeFor(h, parent)
        const paused = await store.get(child.id)
        if (stage === "replacement") h.goals.set(sid, { ...original, id: "replacement" })
        await h.callRpc("control", { missionID: parent.id, action: "resume" })
        await h.callRpc("control", { missionID: parent.id, action: "resume" })
        const resumed = await store.get(child.id)
        assert.equal(resumed?.status, "running")
        assert.deepEqual(resumed?.runs, mission.runs)
        assert.equal(resumed?.goal?.issued, undefined)
        assert.equal(delivered(), stage === "replacement" ? 0 : 1)
        assert.equal(paused?.pendingInstruction?.goalID, original.id)
        assert.equal(paused?.pendingInstruction?.runID, mission.runs[0].id)
        if (stage !== "replacement") {
          assert.equal(h.goals.get(sid)?.id, original.id)
          assert.equal(h.goals.get(sid)?.objective, original.objective)
          assert.ok(h.prompts.find(p => p.sessionID === sid)?.text.includes(note))
          assert.equal(resumed?.pendingInstruction, undefined)
          assert.deepEqual(h.commands.filter(c => c.sessionID === sid).map(c => c.text), ["pause", "resume"])
        }
      }
    } finally { await h.dispose() }
  })
}

for (const suspend of [false, true]) {
  it(`preserves an adopted session's pre-existing goal when launching a child (suspended: ${suspend})`, async () => {
    let calendar = ""
    const sid = "ses_adopted"
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => {
        if (id !== sid || !calendar) return
        const parent = calendar
        calendar = ""
        await suspendCalendar(h, parent)
      } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      h.sessions.set(sid, { id: sid, title: "Existing", projectID: root.projectID })
      const original = { id: "original", objective: "Existing goal", status: "active" as const,
        rounds: 2, maxRounds: 20, boot: "boot_1", updatedAt: 1234 }
      h.goals.set(sid, original)
      if (suspend) calendar = root.id
      const child = await h.callRpc("create", { ...brief, parentID: root.id, sessionID: sid })
      assert.deepEqual(h.goals.get(sid), original)
      assert.deepEqual(h.commands, [])
      assert.equal(h.prompts.length, suspend ? 0 : 1)
      assert.equal(child.status, suspend ? "failed" : "running")
    } finally { await h.dispose() }
  })
}

async function recoverSuspendedRestart(
  mode: string, transient: boolean,
  changed?: "session" | "timestamp" | "profile" | "lost readback" | "lost context" | "offline" | "interrupted",
) {
  const queued = mode === "queued"
  let unavailable = ""
  const h = await createMockPluginHarness({ skipStartupReconcile: true,
    failGoalRead: id => {
      if (id !== unavailable) return false
      unavailable = ""
      return true
    } })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const child = await h.callRpc("create", { ...brief, parentID: root.id,
      ...(changed === "profile" ? { profiles: { coordinator: { agent: "build" } } } : {}) })
    const sid = child.sessionID
    let result: string | undefined
    if (mode !== "ordinary") {
      const leaf = await h.callRpc("create", { ...brief, parentID: child.id })
      await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
      if (mode === "delete") {
        await h.callRpc("delete", { missionID: leaf.id, deleteSessions: false })
        await waitUntil(() => h.goals.get(sid)?.status === "active")
      } else {
        result = leaf.id
        const command = h.ctx.session.command
        if (queued) Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i),
        })
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, leaf.sessionID)
        Object.assign(h.ctx.session, { command })
      }
    }
    const other = await h.callRpc("create", { ...brief, parentID: root.id })
    const manual = h.goals.get(other.sessionID)!
    h.goals.set(other.sessionID, { ...manual, status: "paused", reason: "Paused by the user", updatedAt: manual.updatedAt + 1 })
    const commands = h.commands.length
    if (changed !== "profile") await suspendCalendar(h, root.id)
    const active = h.goals.get(sid)!
    h.goals.set(sid, { ...active, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: active.updatedAt + 10 })
    const runtime = runtimeFor(h, root)
    const { store } = runtime
    if (queued) {
      const saved = (await h.callRpc("document", { missionID: child.id })).mission
      saved.goal.childWait.queuedIn = "previous-daemon"
      h.storageData.set(missionDocKey(store.projectToken, child.id), saved)
    }
    const { get, command } = h.ctx.session
    if (changed === "profile") Object.assign(h.ctx.session, {
      get: (i: Parameters<typeof get>[0]) => i.sessionID !== sid ? get(i)
        : get(i).pipe(Effect.tap(() => Effect.promise(() => suspendCalendar(h, root.id)))),
    })
    assert.equal(await runtime.reconcileStartup({ missionIDs: [child.id], retryDelayMs: 0 }), 0)
    Object.assign(h.ctx.session, { get })
    assert.equal((await store.get(root.id))?.status, "paused")
    assert.equal(h.goals.get(sid)?.status, "paused")
    assert.equal(!!(await store.get(child.id))?.goal?.childWait, queued)
    if (changed === "timestamp") h.goals.set(sid, { ...h.goals.get(sid)!, updatedAt: active.updatedAt + 11 })
    if (changed === "session") h.sessions.delete(sid)
    if (transient) unavailable = sid
    const repair = changed === "lost readback" || changed === "lost context" || changed === "offline" || changed === "interrupted"
    const prompts = h.prompts.length
    let attempts = 0, checks = 0
    if (repair) Object.assign(h.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => {
        if (i.sessionID !== sid || i.text !== "resume" || ++attempts > 1) return command(i)
        const refused = Effect.fail(new Error("lost reply"))
        if (changed !== "lost readback") return command(i).pipe(Effect.andThen(refused))
        unavailable = sid
        return refused
      },
      context: () => ++checks === 1 || changed === "offline" ? Effect.fail(new Error("offline")) : Effect.succeed([]),
    })
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    if (changed === "session" || changed === "timestamp") {
      await new Promise(resolve => setTimeout(resolve, 600))
      assert.equal(h.goals.get(sid)?.status, "paused")
      assert.equal(h.commands.length, commands)
      assert.equal((await store.get(child.id))?.goal?.restartResumes, 0)
      return
    }
    if (changed === "interrupted") {
      await waitUntil(() => checks === 1)
      await h.emitUserInterrupt(sid)
      await new Promise(resolve => setTimeout(resolve, 500))
      assert.equal((await store.get(child.id))?.goal?.childWait?.interrupted, true)
      assert.deepEqual([attempts, checks, h.prompts.length - prompts], [1, 1, 0])
      return
    }
    if (changed === "offline") {
      await new Promise(resolve => setTimeout(resolve, 750))
      assert.deepEqual([attempts, checks, h.prompts.length - prompts], [1, 3, 0])
      assert.equal((await store.get(child.id))?.goal?.childWait?.resumeAt, h.goals.get(sid)?.updatedAt)
      return
    }
    if (changed === "lost context") await waitUntil(() => h.prompts.length > prompts, 900)
    await waitUntil(() => h.goals.get(sid)?.status === "active", 900)
    if (repair) assert.deepEqual([attempts, checks, h.prompts.length - prompts],
      changed === "lost readback" ? [2, 0, 0] : [1, 2, 1])
    assert.deepEqual(h.commands.slice(commands).map(c => [c.sessionID, c.text]), [[sid, "resume"]])
    assert.equal(h.goals.get(other.sessionID)?.status, "paused")
    const after = await store.get(child.id)
    assert.equal(after?.goal?.childWait, undefined)
    assert.equal(after?.goal?.restartResumes, 1)
    assert.equal(after?.goal?.childResult, result)
    assert.deepEqual(after?.runs, child.runs)
  } finally { await h.dispose() }
}

for (const mode of ["ordinary", "delete", "queued", "confirmed"]) for (const transient of [false, true]) {
  it(`recovers a child restart blocked by a suspended calendar (${mode}, transient: ${transient})`,
    () => recoverSuspendedRestart(mode, transient))
}

for (const changed of ["session", "timestamp"] as const) {
  it(`rejects a blocked restart after a change of ${changed}`, () => recoverSuspendedRestart("ordinary", false, changed))
}

it("recovers a restart blocked during the coordinator profile read", () => recoverSuspendedRestart("ordinary", false, "profile"))

for (const fault of ["lost readback", "lost context", "offline", "interrupted"] as const) {
  it(`continues only the released restart's own repair within its budget (${fault})`,
    () => recoverSuspendedRestart("confirmed", false, fault))
}

it("keeps the remaining repair attempts when calendar resume confirms an activation window", async () => {
  let missing = false, checks = 0
  const h = await createMockPluginHarness({ skipStartupReconcile: true,
    failGoalRead: () => { const once = missing; missing = false; return once } })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const leaf = await h.callRpc("create", { ...brief, parentID: child.id })
    const sid = child.sessionID
    await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
    const { command } = h.ctx.session
    const prompts = h.prompts.length
    Object.assign(h.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i)
        : command(i).pipe(Effect.tap(() => Effect.sync(() => { missing = true })), Effect.andThen(Effect.fail(new Error("lost")))),
      context: () => ++checks === 1 ? Effect.fail(new Error("offline")) : Effect.succeed([]),
    })
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, leaf.sessionID)
    const read = async () => (await h.callRpc("document", { missionID: child.id })).mission
    assert.ok((await read()).goal.childWait.resumeWindow)
    await suspendCalendar(h, root.id)
    await new Promise(resolve => setTimeout(resolve, 300))
    assert.equal(checks, 0)
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    await waitUntil(() => h.prompts.length > prompts, 850)
    assert.equal((await read()).goal.childWait, undefined)
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    assert.equal(h.prompts.length - prompts, 1)
  } finally { await h.dispose() }
})

it("settles an unarmed launch blocked by calendar suspension during its goal read", async () => {
  let target = "", calendar = ""
  const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
    beforeGoalRead: async id => {
      if (id !== target) return
      target = ""
      await suspendCalendar(h, calendar)
    },
    failGoalCommand: () => true })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false })
    calendar = root.id
    target = child.sessionID
    await h.callRpc("control", { missionID: child.id, action: "start" })
    assert.equal((await h.callRpc("document", { missionID: calendar })).mission.status, "paused")
    await h.callRpc("control", { missionID: calendar, action: "resume" })
    const { mission } = await h.callRpc("document", { missionID: child.id })
    assert.deepEqual([mission.status, mission.runs.at(-1).status, h.prompts.length], ["failed", "failed", 0])
  } finally { await h.dispose() }
})

for (const action of ["pause", "stop"]) for (const refuse of [false, true]) {
  it(`settles an opening overtaken by a refused ${action} without waiting on the launch (prompt refused: ${refuse})`, async () => {
    let rootID = "", childID = "", started = false, release!: () => void, entered!: () => void
    let launch: Promise<unknown>
    const waiting = new Promise<void>(resolve => { entered = resolve })
    const hold = new Promise<void>(resolve => { release = resolve })
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => {
        if (id === rootID) { release(); await launch }
      },
      failGoalRead: id => {
        if (id === childID) started = true
        return id === rootID || id === childID
      },
      failPrompt: () => started && refuse })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false,
        profiles: { coordinator: { agent: "build" } } })
      const get = h.ctx.session.get
      Object.assign(h.ctx.session, {
        get: (i: Parameters<typeof get>[0]) => started && i.sessionID === childID
          ? Effect.promise(() => { entered(); return hold }).pipe(Effect.andThen(get(i))) : get(i),
      })
      childID = child.sessionID
      launch = h.callRpc("control", { missionID: child.id, action: "start" })
      await waiting
      rootID = root.sessionID
      await assert.rejects(h.callRpc("control", { missionID: root.id, action }), conflict)
      const { mission } = await h.callRpc("document", { missionID: child.id })
      const expected = refuse ? "failed" : "running"
      assert.deepEqual([mission.status, mission.runs.at(-1).status], [expected, expected])
      assert.equal(h.prompts.filter(p => p.sessionID === childID).length, refuse ? 0 : 1)
    } finally { release(); await h.dispose() }
  })
}
