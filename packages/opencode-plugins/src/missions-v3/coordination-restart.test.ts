import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON } from "./runtime"
import { withMissionLifecycleLock } from "./runtime-locks"
import { missionDocKey, projectTokenFor } from "./schema"
import { waitUntil } from "./test-harness"
import { beforeReturn, brief, daily, finish, idle, pair, read, wait } from "./test-coordination"

for (const mode of ["same daemon", "new daemon", "refused", "replacement", "limit"]) {
  it(`checks the outstanding restart command before retrying (${mode})`, () => pair(async (a, spawn, now) => {
    const m = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
    const sid = m.sessionID
    const pause = { ...a.goals.get(sid)!, status: "paused" as const, reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() }
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i),
    })
    await a.emitGoalChanged(sid, pause)
    const stored = await read(a, m.id)
    assert.ok(stored.goal.armingAt)
    const key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
    if (mode !== "same daemon") {
      stored.goal.restartPending.queueID = "previous-daemon"
      if (mode === "limit") stored.goal.restartResumes = 3
      a.storageData.set(key, stored)
    }
    if (mode === "replacement") a.goals.set(sid, { ...pause, id: "another" })
    let reads = 0, refuse = mode === "refused"
    const b = await spawn({ skipStartupReconcile: false, failGoalCommand: () => refuse,
      beforeGoalRead: async id => { if (id === sid) reads++ } })
    await waitUntil(() => reads >= 2)
    await idle(b, sid)
    if (mode === "limit") {
      assert.equal((await read(b, m.id)).runs[0].status, "failed")
      assert.equal(b.commands.some(i => i.text === "resume"), false)
      return
    }
    if (refuse) {
      const { goal } = await read(b, m.id)
      assert.equal(goal.restartResumes, 1)
      assert.equal(goal.status, "paused")
      refuse = false
    }
    await b.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: daily.id }, sid)
    const retry = mode === "new daemon" || mode === "refused"
    assert.equal(b.commands.filter(i => i.text === "resume").length, retry ? 1 : 0)
    assert.equal(b.goals.get(sid)?.status, retry ? "active" : "paused")
    const current = await read(b, m.id)
    assert.equal(current.goal.restartResumes, retry ? 2 : 1)
    assert.deepEqual(current.runs, m.runs)
  }))
}

for (const hook of ["idle", "report"]) for (const scheduled of [false, true]) for (const stage of ["session", "goal", "confirm"]) {
  it(`returns ${hook} during restart ${stage} verification (scheduled: ${scheduled})`, () => pair(async (a, spawn, now) => {
    const p = await a.callRpc("create", { ...brief, start: true, schedules: scheduled ? [daily] : [] })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    await a.callTool("mission_report", wait, sid)
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, { command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i) })
    await finish(a, c.sessionID)
    const stored = await read(a, p.id)
    stored.goal.childWait.queuedIn = "previous-daemon"
    a.storageData.set(missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id), stored)
    a.goals.set(sid, { ...a.goals.get(sid)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
    let returned: boolean | undefined, reads = 0
    const reenter = async () => {
      returned = await beforeReturn(hook === "idle" ? idle(a, sid)
        : a.callTool("mission_report", { outcome: "progress", summary: "Checking" }, sid))
    }
    const b = await spawn({
      skipStartupReconcile: false,
      beforeGoalRead: async id => {
        if (stage !== "session" && id === sid && ++reads === (stage === "goal" ? 1 : scheduled ? 3 : 2)) await reenter()
      },
    })
    const get = b.ctx.session.get
    Object.assign(b.ctx.session, {
      get: (i: Parameters<typeof get>[0]) => Effect.promise(async () => {
        if (stage !== "session" || i.sessionID !== sid) return
        Object.assign(b.ctx.session, { get })
        await reenter()
      }).pipe(Effect.andThen(get(i))),
    })
    await waitUntil(() => returned !== undefined)
    assert.equal(returned, true)
    await waitUntil(() => b.goals.get(sid)?.status === "active")
    await idle(b, sid)
    assert.deepEqual(b.commands.map(i => i.text), ["resume"])
    if (hook === "report") assert.equal((await read(b, p.id)).summary, "Checking")
  }))
}

for (const trigger of ["start", "tick", "event", "idle", "clear"]) {
  it(`allows a peer idle during the first goal read on ${trigger}`, () => pair(async (a, spawn, now) => {
    const p = await a.callRpc("create", { ...brief, start: trigger !== "start", schedules: [daily] })
    const sid = p.sessionID
    if (trigger === "event" || trigger === "tick") {
      const child = await a.callRpc("create", { ...brief, parentID: p.id })
      await a.callTool("mission_report", wait, sid)
      await finish(a, child.sessionID)
    }
    let returned: boolean | undefined, reads = 0
    const b = await spawn({ beforeGoalRead: async id => {
      if (id === sid && ++reads === 1) returned = await beforeReturn(idle(a, sid))
    } })
    if (trigger === "start") await b.callRpc("control", { missionID: p.id, action: "start" })
    if (trigger === "clear") await finish(b, sid)
    if (trigger === "idle") await idle(b, sid)
    if (trigger === "event") {
      await b.emitGoalChanged(sid, { ...b.goals.get(sid)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
    }
    if (trigger === "tick") await b.callTool("codenomad_mission_tick", { missionID: p.id, scheduleID: daily.id }, sid)
    await waitUntil(() => returned !== undefined)
    assert.equal(returned, true)
    assert.equal((await read(b, p.id)).status, trigger === "clear" ? "idle" : "running")
  }))
}

for (const scheduled of [false, true]) for (const trigger of ["report", "tool", "interrupted", "replacement", "delivered"])
for (const during of trigger === "report" || trigger === "delivered" ? [false, true] : [false]) {
  it(`rechecks a restart delivery on ${trigger} ${during ? "during verification " : ""}(scheduled: ${scheduled})`, () => pair(async (a, spawn, now) => {
    const p = await a.callRpc("create", { ...brief, start: true, schedules: scheduled ? [daily] : [] })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const d = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    await a.callTool("mission_report", wait, sid)
    await finish(a, c.sessionID)
    a.goals.set(sid, { ...a.goals.get(sid)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
    const b = await spawn({ skipStartupReconcile: false, reconcileRetryDelayMs: 1 })
    const command = b.ctx.session.command
    const token = projectTokenFor(p.projectID, p.projectCanonical)
    const joinParent = () => withMissionLifecycleLock(token, p.id, async () => {}, "after-control")
    let release!: () => void
    const hold = new Promise<void>(resolve => { release = resolve })
    let offline = true, checks = 0
    Object.assign(b.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i)
        : command(i).pipe(Effect.andThen(Effect.fail(new Error("refused")))),
      context: () => Effect.suspend(() => {
        checks++
        if (during && checks === 3) return Effect.promise(() => hold).pipe(Effect.andThen(Effect.fail(new Error("offline"))))
        if (offline) return Effect.fail(new Error("offline"))
        const active = b.goals.get(sid)!
        return Effect.succeed(trigger === "delivered" ? [
          { type: "synthetic", metadata: { goalID: active.id }, time: { created: DateTime.makeUnsafe(active.updatedAt) } },
        ] : [])
      }),
    })
    const tool = trigger === "tool"
    const eligible = trigger !== "interrupted" && trigger !== "replacement"
    const direct = eligible && !tool
    try {
      // The third read starts inside the parent's reservation, before deferred reports drain.
      await waitUntil(() => checks >= 3)
      if (!during) await joinParent()
      assert.ok((await read(b, p.id)).goal.childWait)
      if (trigger === "interrupted") {
        const events = b.rpcEvents.length
        await b.emitUserInterrupt(sid)
        await waitUntil(() => b.rpcEvents.length > events)
      }
      if (trigger === "replacement") b.goals.set(sid, { ...b.goals.get(sid)!, id: "replacement" })
      offline = tool
      const report = finish(b, d.sessionID)
      if (during) assert.ok(await beforeReturn(report))
      assert.equal((await report).notifiedParent, direct && !during)
      if (during) {
        assert.equal(checks, 3)
        assert.equal(b.prompts.length, 0)
        const pending = await read(b, p.id)
        assert.ok(pending.goal.childWait)
        assert.equal(pending.goal.childResult, d.id)
      }
    } finally { release() }
    if (during) await joinParent()
    offline = false
    const checkDelivery = async () => {
      const current = await read(b, p.id)
      assert.deepEqual(b.storageData.get(missionDocKey(token, p.id)), current)
      assert.equal(current.nodes[1].status, "completed")
      assert.equal(current.goal.childResult, d.id)
      if (eligible) assert.equal(current.goal.childWait, undefined)
      else assert.ok(current.goal.childWait)
      assert.equal(b.prompts.length, eligible && trigger !== "delivered" ? 1 : 0)
      assert.deepEqual(b.commands.filter(i => i.text === "resume").map(i => i.sessionID), [sid])
      if (direct) {
        assert.equal(checks, 4)
        assert.equal(current.status, "running")
        assert.deepEqual(current.runs, p.runs)
        assert.equal(current.goal.status, "active")
        assert.equal(current.goal.activatedAt, b.goals.get(sid)!.updatedAt)
        assert.equal(current.goal.restartResumes, 1)
        assert.equal(current.nodes[0].status, "completed")
        assert.equal((await read(b, d.id)).status, "completed")
        if (trigger === "report") {
          assert.equal(b.prompts[0]!.sessionID, sid)
          assert.equal(b.prompts[0]!.delivery, "queue")
          assert.ok(b.prompts[0]!.text.includes(d.id))
        }
      }
      return current
    }
    const before = direct ? await checkDelivery() : undefined
    for (let i = 0; i < (direct ? 2 : 1); i++) {
      await b.emitToolSuccess(d.sessionID)
      if (tool) await waitUntil(() => b.prompts.length === 1, 500)
      await setImmediate()
      await joinParent()
      const after = await checkDelivery()
      if (direct) assert.deepEqual(after, before)
    }
  }))
}

for (const mode of ["missed", "manual pause", "replacement", "interrupted", "stale", "refused", "deferred"]) {
  it(`checks a restart pause after a queued child wake (${mode})`, () => pair(async (a, spawn, now) => {
    const p = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    await a.callTool("mission_report", wait, sid)
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, { command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i) })
    assert.equal((await finish(a, c.sessionID)).notifiedParent, true)
    if (mode === "interrupted") {
      const events = a.rpcEvents.length
      await a.emitUserInterrupt(sid)
      await waitUntil(() => a.rpcEvents.length > events)
    }
    const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
    const stored = await read(a, p.id)
    stored.goal.childWait.queuedIn = "previous-daemon"
    a.storageData.set(key, stored)
    const paused = a.goals.get(sid)!
    a.goals.set(sid, { ...paused, id: mode === "replacement" ? "another" : paused.id, boot: "previous",
      reason: mode === "manual pause" ? paused.reason : MISSION_GOAL_RESTART_REASON,
      updatedAt: mode === "stale" ? paused.updatedAt : now() })
    let reads = 0, refuse = mode === "refused"
    const b = await spawn({ skipStartupReconcile: false, failGoalCommand: () => refuse, deferGoalCommand: mode === "deferred",
      beforeGoalRead: async id => { if (id === sid) reads++ } })
    await waitUntil(() => reads >= 2)
    await idle(b, sid)
    if (refuse) {
      assert.equal((await read(b, p.id)).goal.restartResumes, 0)
      refuse = false
    }
    await b.callTool("codenomad_mission_tick", { missionID: p.id, scheduleID: daily.id }, sid)
    const retry = mode === "missed" || mode === "refused" || mode === "deferred"
    assert.equal(b.commands.filter(i => i.text === "resume").length, retry ? 1 : 0)
    if (retry) {
      if (mode === "deferred") {
        await b.emitGoalChanged(sid, { ...b.goals.get(sid)!, status: "active", reason: undefined, updatedAt: now() })
      }
      const doc = await read(b, p.id)
      assert.deepEqual(doc.runs, p.runs)
      assert.equal(doc.goal.childWait, undefined)
      assert.equal(doc.goal.childResult, c.id)
      assert.equal(doc.goal.status, "active")
      assert.equal(doc.goal.restartResumes, 1)
    }
  }))
}

it("keeps the scheduled child pass through idle while the restart resume is queued", () => pair(async (a, spawn, now) => {
  const p = await a.callRpc("create", brief)
  const c = await a.callRpc("create", { ...brief, parentID: p.id, start: true, schedules: [daily] })
  const gate = (await read(a, p.id)).nodes[0].key
  await a.callTool("mission_task", { action: "create", key: "after", blockedBy: [gate] }, p.sessionID)
  const active = a.goals.get(c.sessionID)!
  a.goals.set(c.sessionID, { ...active, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
  const b = await spawn({ deferGoalCommand: true, skipStartupReconcile: false })
  await waitUntil(() => b.commands.some(i => i.text === "resume"))
  await idle(b, c.sessionID)
  assert.equal((await read(b, c.id)).runs[0].status, "running")
  await b.emitGoalChanged(c.sessionID, { ...active, updatedAt: now() })
  await finish(b, c.sessionID)
  assert.equal((await read(b, p.id)).nodes[1].status, "ready")
}))

for (const action of ["resume", "pause"]) for (const worker of [true, false]) {
  it(`replays a ${worker ? "worker" : "coordinator"} report awaited by child wait ${action}`, () => pair(async (a, spawn) => {
    const m = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
    const c = await a.callRpc("create", { ...brief, parentID: m.id })
    const sid = m.sessionID
    if (worker) {
      a.sessions.set("ses_worker", { id: "ses_worker", title: "Worker", projectID: m.projectID })
      await a.callTool("mission_task", { action: "create", key: "w", sessionID: "ses_worker", status: "running" }, sid)
      await a.callTool("mission_report", { outcome: "blocked", summary: "Pending" }, "ses_worker")
    }
    const b = await spawn()
    const command = a.ctx.session.command
    let returned = false
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text !== action ? command(i) : command(i).pipe(Effect.tap(() =>
        Effect.promise(async () => {
          returned = await beforeReturn(worker ? finish(b, "ses_worker")
            : b.callTool("mission_report", { outcome: "progress", summary: "Updated" }, sid))
        }))),
    })
    await a.callTool("mission_report", wait, sid)
    if (action === "resume") await finish(a, c.sessionID)
    const doc = await read(b, m.id)
    assert.equal(returned, true)
    assert.equal(doc.reports.length, worker ? 3 : 2)
    if (worker) assert.equal(doc.nodes[1].status, "completed")
    else assert.equal(doc.summary, "Updated")
  }))
}

it("does not interpret idle during a refused restart command as another request to resume", () => pair(async (a, spawn, now) => {
  const p = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
  const b = await spawn()
  let attempts = 0
  Object.assign(a.ctx.session, {
    command: () => Effect.promise(async () => {
      if (++attempts === 1) await idle(b, p.sessionID)
    }).pipe(Effect.andThen(Effect.fail(new Error("refused")))),
  })
  await a.emitGoalChanged(p.sessionID, {
    ...a.goals.get(p.sessionID)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now(),
  })
  assert.equal((await read(a, p.id)).goal.status, "paused")
  assert.equal(attempts + b.commands.length, 1)
  assert.equal(b.goals.get(p.sessionID)?.status, "paused")
}))

for (const activation of ["manual", "queued"]) {
  it(`releases an obsolete repair interval on ${activation} activation`, async () => {
    let failed = false
    await pair(async (a, spawn, now) => {
      const p = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
      const c = await a.callRpc("create", { ...brief, parentID: p.id })
      const d = await a.callRpc("create", { ...brief, parentID: p.id })
      await a.callTool("mission_report", wait, p.sessionID)
      const command = a.ctx.session.command
      Object.assign(a.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text === "resume"
          ? Effect.sync(() => { failed = true }).pipe(Effect.andThen(Effect.fail(new Error("refused")))) : command(i),
      })
      await finish(a, c.sessionID)
      const b = await spawn({ skipStartupReconcile: activation === "manual", deferGoalCommand: true })
      if (activation === "queued") await waitUntil(() => b.commands.some(i => i.text === "resume"))
      await b.emitGoalChanged(p.sessionID, { ...a.goals.get(p.sessionID)!, status: "active", reason: undefined, updatedAt: now() })
      await idle(b, p.sessionID)
      assert.equal((await read(b, p.id)).goal.status, "active")
      assert.equal(b.prompts.length, 0)
      assert.equal((await finish(b, d.sessionID)).notifiedParent, true)
      assert.equal(b.prompts.length, 1)
    }, { failGoalRead: () => { const once = failed; failed = false; return once } })
  })
}

for (const delivered of [false, true]) {
  it(`checks delivery after losing the resume readback across reload (delivered: ${delivered})`, async () => {
    let offline = false
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
      const c = await a.callRpc("create", { ...brief, parentID: p.id })
      await a.callTool("mission_report", wait, p.sessionID)
      const command = a.ctx.session.command
      Object.assign(a.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i) : command(i).pipe(
          Effect.andThen(Effect.sync(() => { offline = true })), Effect.andThen(Effect.fail(new Error("lost")))),
      })
      await finish(a, c.sessionID)
      offline = false
      const active = a.goals.get(p.sessionID)!
      const b = await spawn({ skipStartupReconcile: false })
      let checked = false
      Object.assign(b.ctx.session, { context: () => Effect.sync(() => {
        checked = true
        return delivered ? [{ type: "synthetic", metadata: { goalID: active.id }, time: { created: DateTime.makeUnsafe(active.updatedAt) } }] : []
      }) })
      await b.emitGoalChanged(p.sessionID, active)
      await idle(b, p.sessionID)
      assert.equal(checked, true)
      assert.equal(b.prompts.length, delivered ? 0 : 1)
      assert.equal(b.commands.some(i => i.text === "resume"), false)
    }, { failGoalRead: () => offline })
  })
}
