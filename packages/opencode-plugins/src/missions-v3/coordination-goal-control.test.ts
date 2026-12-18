import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { harnessStore, tickArgs, waitUntil } from "./test-harness"
import { beforeReturn, brief, daily, finish, idle, pair, read, wait } from "./test-coordination"

for (const timing of ["direct", "deferred"]) for (const fault of [
  "transient", "persistent", "final transient", "final goal", "final session", "final receipt", "personal active", "personal paused",
]) {
  it(`single clear: a peer publishes the one-shot result before waking the parent (${timing}, ${fault})`, async () => {
    let now = 1_760_000_000_000
    const options = { autonomous: true, now: () => now }
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", brief)
      const sid = "ses_adopted", once = { ...daily, trigger: { type: "at", at: "in 1 minute" } }
      a.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
      const c = await a.callRpc("create", { ...brief, parentID: p.id, sessionID: sid, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(a, id)
      const token = projectTokenFor(p.projectID, "/repo/demo")
      const stored = (id: string) => a.storageData.get(missionDocKey(token, id)) as MissionDocV3
      const visible: string[][] = []
      let reads = 0, issuedID = ""
      const b = await spawn({
        ...options,
        failGoalRead: session => {
          if (session !== sid) return false
          if (++reads === 3 && fault.startsWith("personal")) a.goals.set(sid, {
            id: "manual", objective: "Personal", status: fault === "personal active" ? "active" : "paused",
            reason: "Personal reason", rounds: 1, maxRounds: 20, boot: "test", updatedAt: now,
          })
          if (reads === 3 && fault === "final receipt") {
            const key = missionDocKey(token, c.id)
            const cur = structuredClone(a.storageData.get(key)) as any
            cur.goal.issued = false
            a.storageData.set(key, cur)
          }
          return reads === 1 || fault === "persistent" || (fault === "final goal" && reads >= 3)
            || (fault === "final transient" && reads === 3)
        },
        failSessionGet: session => session === sid && fault === "final session" && reads >= 2,
        failSynthetic: () => {
          visible.push([stored(c.id).runs[0]!.status, stored(p.id).nodes[0]!.status])
          return false
        },
      })
      const clear = async () => {
        issuedID = a.goals.get(sid)!.id
        a.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++now) }
        await b.emitGoalChanged(sid, null)
      }
      assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
      if (timing === "deferred") {
        const { command } = a.ctx.session
        Object.assign(a.ctx.session, { command: (i: Parameters<typeof command>[0]) => command(i).pipe(
          Effect.tap(() => Effect.promise(async () => {
            await b.emitGoalChanged(sid, a.goals.get(sid)!)
            await clear()
          })),
        ) })
      }
      now += 60_000
      a.automations.delete(id)
      b.automations.delete(id)
      const pass = await a.callTool("codenomad_mission_tick", args, sid, id)
      if (timing === "direct") await clear()
      const closed = fault === "transient" || fault === "final transient", status = closed ? "completed" : "running"
      const child = stored(c.id), parent = stored(p.id)
      assert.deepEqual([child.runs[0]!.id, child.runs[0]!.status, parent.nodes[0]!.status], [pass.runID, status, status])
      assert.deepEqual(visible, closed ? [["completed", "completed"]] : [])
      assert.equal(parent.autonomy?.turns, Number(closed))
      assert.equal(a.commands.length + b.commands.length, 1)
      if (fault === "persistent") assert.equal(reads, 2)
      if (!closed) assert.equal(child.goal?.goalID, issuedID)
      if (fault.startsWith("personal")) assert.equal(a.goals.get(sid)?.id, "manual")
    }, options)
  })
}

for (const reentry of ["progress", "idle", "clear"] as const) {
  it(`single clear: replays direct clear after ${reentry} arrives during recordClear`, async () => {
    let now = 1_760_000_000_000
    const options = { autonomous: true, now: () => now }
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", brief)
      const sid = "ses_adopted", once = { ...daily, trigger: { type: "at", at: "in 1 minute" } }
      a.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
      const c = await a.callRpc("create", { ...brief, parentID: p.id, sessionID: sid, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(a, id)
      const token = projectTokenFor(p.projectID, "/repo/demo")
      const stored = (mid: string) => a.storageData.get(missionDocKey(token, mid)) as MissionDocV3
      const visible: string[][] = []
      const b = await spawn({
        ...options,
        failSynthetic: () => {
          visible.push([stored(c.id).runs[0]!.status, stored(p.id).nodes[0]!.status])
          return false
        },
      })
      assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
      now += 60_000
      a.automations.delete(id)
      b.automations.delete(id)
      const pass = await a.callTool("codenomad_mission_tick", args, sid, id)
      const store = harnessStore(b, c)
      const runtime = new MissionRuntimeV3(b.ctx, store, { now: () => now })
      const withRetry = store.withReadRetry.bind(store)
      let injected = false
      store.withReadRetry = (retries?: 1 | 2) => {
        const retried = withRetry(retries)
        const update = retried.update.bind(retried)
        retried.update = async (missionID, expected, mutate, mode, worker) => {
          if (!injected && missionID === c.id && mode === undefined && reentry !== "progress") {
            injected = true
            if (reentry === "idle") await runtime.handleSessionIdle(sid, 0)
            else await runtime.handleGoalChanged(sid, null)
          }
          const updated = await update(missionID, expected, mutate, mode, worker)
          if (!injected && missionID === c.id && updated.status === "running" && updated.goal && !updated.goal.goalID) {
            injected = true
            await a.callTool("mission_report", { outcome: "progress", summary: "Mid-clear" }, sid)
          }
          return updated
        }
        return retried
      }
      a.goals.set(sid, null)
      a.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++now) }
      await runtime.handleGoalChanged(sid, null)
      const child = stored(c.id), parent = stored(p.id)
      assert.equal(injected, true)
      assert.deepEqual([child.runs[0]!.id, child.runs[0]!.status, parent.nodes[0]!.status], [pass.runID, "completed", "completed"])
      assert.deepEqual(visible, [["completed", "completed"]])
      assert.equal(parent.autonomy?.turns, 1)
      if (reentry === "progress") assert.equal(child.reports.some(r => r.summary === "Mid-clear"), true)
    }, options)
  })
}

for (const mode of ["observeActivation clear", "merged idle complete"] as const) {
  it(`single clear: preserves deferred signal during commandless goal control (${mode})`, async () => {
    let now = 1_760_000_000_000
    const options = { autonomous: true, now: () => now }
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", brief)
      const sid = "ses_adopted", once = { ...daily, trigger: { type: "at", at: "in 1 minute" } }
      a.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
      const c = await a.callRpc("create", { ...brief, parentID: p.id, sessionID: sid, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(a, id)
      const token = projectTokenFor(p.projectID, "/repo/demo")
      const stored = (mid: string) => a.storageData.get(missionDocKey(token, mid)) as MissionDocV3
      const visible: string[][] = []
      const b = await spawn({
        ...options,
        failSynthetic: () => {
          visible.push([stored(c.id).runs[0]!.status, stored(p.id).nodes[0]!.status])
          return false
        },
      })
      assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
      now += 60_000
      a.automations.delete(id)
      b.automations.delete(id)
      const pass = await a.callTool("codenomad_mission_tick", args, sid, id)
      const store = harnessStore(b, c)
      const runtime = new MissionRuntimeV3(b.ctx, store, { now: () => now })
      const active = { ...a.goals.get(sid)!, updatedAt: ++now }
      a.goals.set(sid, active)
      const update = store.update.bind(store)
      let injected = false
      store.update = async (missionID, expected, mutate, updateMode, worker) => {
        if (!injected && missionID === c.id) {
          injected = true
          a.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++now) }
          a.goals.set(sid, null)
          await runtime.handleGoalChanged(sid, null)
          if (mode === "merged idle complete") {
            a.goals.set(sid, { ...active, status: "complete", updatedAt: now })
            await runtime.handleSessionIdle(sid, 0)
          }
        }
        return update(missionID, expected, mutate, updateMode, worker)
      }
      await runtime.handleSessionIdle(sid, 0)
      const child = stored(c.id), parent = stored(p.id)
      assert.equal(injected, true)
      assert.deepEqual([child.runs[0]!.id, child.runs[0]!.status, parent.nodes[0]!.status], [pass.runID, "completed", "completed"])
      assert.deepEqual(visible, [["completed", "completed"]])
      assert.equal(parent.autonomy?.turns, 1)
    }, options)
  })
}

for (const end of ["complete", "clear", "complete without active event"]) {
  it(`keeps ${end} and idle received during the child wake`, () => pair(async (a, spawn, now) => {
    const root = await a.callRpc("create", brief)
    const m = await a.callRpc("create", { ...brief, parentID: root.id, start: true, schedules: [daily] })
    const gate = (await read(a, root.id)).nodes[0].key
    await a.callTool("mission_task", { action: "create", key: "after", blockedBy: [gate] }, root.sessionID)
    const c = await a.callRpc("create", { ...brief, parentID: m.id })
    const b = await spawn()
    const sid = m.sessionID
    await a.callTool("mission_report", wait, sid)
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i) : command(i).pipe(Effect.tap(() =>
        Effect.promise(async () => {
          const active = a.goals.get(sid)!
          if (end !== "complete without active event") await b.emitGoalChanged(sid, active)
          await b.emitGoalChanged(sid, end === "clear" ? null : { ...active, status: "complete", updatedAt: now() })
          await idle(b, sid)
          a.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
        }))),
    })
    await finish(a, c.sessionID)
    const doc = await read(b, m.id)
    assert.deepEqual([doc.status, doc.runs[0].status, doc.goal.status], ["idle", "completed", end === "clear" ? undefined : "complete"])
    assert.equal((await read(b, root.id)).nodes[1].status, "ready")
  }))
}

for (const scheduled of [false, true]) for (const refused of [false, true]) {
  it(`keeps a native pause during Start (scheduled: ${scheduled}, lost acknowledgement: ${refused})`, () => pair(async (a, spawn, now) => {
    const m = await a.callRpc("create", { ...brief, start: false, schedules: scheduled ? [daily] : [] })
    const b = await spawn()
    const command = a.ctx.session.command
    const sid = m.sessionID
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i) : command(i).pipe(
        Effect.tap(() => Effect.promise(async () => {
          const active = a.goals.get(sid)!
          await b.emitGoalChanged(sid, active)
          a.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
          await b.emitGoalChanged(sid, { ...active, status: "paused", reason: "No progress", updatedAt: now() })
        })), Effect.andThen(refused ? Effect.fail(new Error("lost")) : Effect.void)),
    })
    await a.callRpc("control", { missionID: m.id, action: "start" })
    const doc = await read(a, m.id)
    assert.equal(doc.runs[0].status, scheduled ? "failed" : "running")
    assert.equal(doc.goal.status, "paused")
    assert.equal(doc.goal.armingAt, undefined)
    if (scheduled) assert.equal(a.prompts.length, 0)
  }))
}

for (const scheduled of [false, true]) {
  it(`records a clear during the final report without reopening its pass (scheduled: ${scheduled})`, () => pair(async (a, spawn) => {
    const m = await a.callRpc("create", { ...brief, start: true, schedules: scheduled ? [daily] : [] })
    const b = await spawn()
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.tap(() => Effect.promise(() => b.emitGoalChanged(m.sessionID, null)))),
    })
    await finish(a, m.sessionID)
    const doc = await read(a, m.id)
    assert.deepEqual([doc.status, doc.runs[0].status, doc.goal.status], [scheduled ? "idle" : "completed", "completed", undefined])
  }))
}

it("does not settle a new pass from the previous goal during a refused arm", () => pair(async (a, spawn, now) => {
  const m = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
  const sid = m.sessionID
  const previous = a.goals.get(sid)!
  await finish(a, sid)
  const b = await spawn()
  Object.assign(a.ctx.session, {
    command: () => Effect.promise(async () => {
      await b.emitGoalChanged(sid, { ...previous, status: "complete", updatedAt: now() })
      await idle(b, sid)
    }).pipe(Effect.andThen(Effect.fail(new Error("refused")))),
  })
  await a.callRpc("control", { missionID: m.id, action: "start" })
  const doc = await read(b, m.id)
  assert.equal(doc.runs[0].status, "completed")
  assert.equal(doc.runs[1].status, "running")
}))

for (const previous of [false, true]) {
  it(`rejects idle without evidence of a refused arm taking effect (previous pass: ${previous})`, () => pair(async (a, spawn) => {
    const m = await a.callRpc("create", { ...brief, start: previous, schedules: [daily] })
    if (previous) await finish(a, m.sessionID)
    const b = await spawn()
    const initial = a.prompts.length
    Object.assign(a.ctx.session, {
      command: () => Effect.promise(() => idle(b, m.sessionID)).pipe(Effect.andThen(Effect.fail(new Error("refused")))),
    })
    await a.callRpc("control", { missionID: m.id, action: "start" })
    assert.equal((await read(a, m.id)).runs.at(-1).status, "running")
    assert.equal(a.prompts.length - initial, 1)
  }))
}

const commands = ["restart", "event", "start", "tick", "clear", "missing"]
for (const timing of ["before", "after"]) for (const callback of ["idle", "child"]) for (const action of commands) {
  it(`returns ${callback} to the peer ${timing} ${action} takes effect`, () => pair(async (a, spawn, now) => {
    const start = action !== "start" && action !== "tick"
    const p = await a.callRpc("create", { ...brief, start, schedules: [daily] })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    const paused = { ...a.goals.get(sid)!, status: "paused" as const, reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() }
    if (action === "restart") a.goals.set(sid, paused)
    if (action === "missing") a.goals.set(sid, null)
    const b = await spawn({ skipStartupReconcile: action !== "restart" && action !== "missing" })
    const command = b.ctx.session.command
    let returned: boolean | undefined
    const reenter = Effect.promise(async () => {
      returned = await beforeReturn(callback === "idle" ? idle(a, sid) : finish(a, c.sessionID))
    })
    Object.assign(b.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.sessionID !== sid ? command(i)
        : timing === "before" ? reenter.pipe(Effect.andThen(command(i))) : command(i).pipe(Effect.tap(() => reenter)),
    })
    const initial = a.prompts.length
    if (action === "event") await b.emitGoalChanged(sid, paused)
    if (action === "start") await b.callRpc("control", { missionID: p.id, action: "start" })
    if (action === "tick") await b.callTool("codenomad_mission_tick", { missionID: p.id, scheduleID: daily.id }, sid)
    if (action === "clear") await finish(b, sid)
    await waitUntil(() => returned !== undefined)
    assert.equal(returned, true)
    if (action === "clear") {
      assert.equal(a.goals.get(sid), null)
      assert.equal((await read(b, p.id)).status, "idle")
    } else await waitUntil(() => a.goals.get(sid)?.status === "active")
    if (callback === "child") {
      if (action !== "clear") await waitUntil(() => a.prompts.slice(initial).some(msg => msg.sessionID === sid))
      assert.equal((await read(b, p.id)).nodes[0].status, "completed")
      assert.equal(a.prompts.length - initial, action === "clear" ? 0 : 1)
    }
    assert.equal(b.commands.filter(i => i.sessionID === sid).length, 1)
  }))
}

it("reconciles an idle completion delivered before the start command returns", () => pair(async (a, spawn, now) => {
  const parent = await a.callRpc("create", brief)
  const m = await a.callRpc("create", { ...brief, parentID: parent.id, schedules: [daily] })
  const b = await spawn()
  const initial = a.prompts.length
  const command = a.ctx.session.command
  let returned = false
  Object.assign(a.ctx.session, {
    command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.tap(() => Effect.promise(async () => {
      a.goals.set(m.sessionID, { ...a.goals.get(m.sessionID)!, status: "complete", updatedAt: now() })
      returned = await beforeReturn(idle(b, m.sessionID))
    }))),
  })
  await a.callRpc("control", { missionID: m.id, action: "start" })
  assert.equal(returned, true)
  assert.equal((await read(a, m.id)).runs[0].status, "completed")
  assert.equal((await read(a, parent.id)).nodes[0].status, "completed")
  assert.equal(a.prompts.length, initial)
}))
