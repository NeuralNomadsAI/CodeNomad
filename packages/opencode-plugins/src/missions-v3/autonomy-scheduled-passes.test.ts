import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { createMockPluginHarness, tickArgs, waitUntil } from "./test-harness"
import { calendarRule, setup } from "./test-autonomy"
import { instructionRetries } from "./runtime-locks"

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
        // The refusal holds the tick queue only once its confirmation is scheduled.
        await waitUntil(() => !!instructionRetries.get(receipt.messageID)?.finish)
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
