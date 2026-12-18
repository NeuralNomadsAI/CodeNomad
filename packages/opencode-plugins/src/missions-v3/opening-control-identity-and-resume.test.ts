import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { childInterrupts } from "./runtime-locks"
import { MISSION_OBJECTIVE_MAX, missionDocKey } from "./schema"
import { createMockPluginHarness, suspendCalendar, tickArgs, waitUntil } from "./test-harness"
import { brief, conflict, schedules, holdOpening, runtimeFor } from "./test-opening-control"

for (const mode of ["release", "startup", "busy", "old idle", "background", "quota", "owned", "foreign", "finished", "paused", "during resume"]) {
  const work = ["owned", "foreign", "finished", "paused", "during resume"].includes(mode)
  it(`${work ? "delivery" : "identity"}: reconciles a delivered autonomous opening after an idle under suspension (${mode})`, async () => {
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const prompt = "Review the release"
      const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [{ ...schedules[0], kind: "prompt", prompt }] })
      const id = child.schedules[0].automationID, sid = child.sessionID
      const { prompt: send } = h.ctx.session
      const idle = (owner?: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID: sid,
        background: owner ? [{ sessionID: owner, kind: "shell" }] : [] }))
      let messageID: string | undefined, attempts = 0, contexts = 0
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof send>[0]) => {
          if (++attempts !== 1) return send(i)
          messageID = i.id
          return send(i).pipe(Effect.andThen(Effect.never))
        },
        context: () => {
          if (mode === "startup" && !contexts++) return Effect.fail(new Error("offline"))
          const visible = Effect.succeed([{ type: "user", id: messageID }])
          return mode === "during resume" ? Effect.promise(() => idle(sid)).pipe(Effect.andThen(visible)) : visible
        },
      })
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      await waitUntil(() => h.prompts.length === 1)
      await suspendCalendar(h, root.id)
      const { runID } = await tick
      const runtime = runtimeFor(h, child)
      const before = (await runtime.store.get(child.id))!
      assert.ok(messageID && before.pendingInstruction?.messageID === messageID)
      const since = before.autonomy!.since
      await waitUntil(() => Date.now() > since)
      h.sessions.get(sid)!.time = mode === "busy" ? { busy: DateTime.makeUnsafe(Date.now()) }
        : { idle: DateTime.makeUnsafe(mode === "old idle" ? since - 1 : Date.now()) }
      if (mode === "release" || mode === "startup") await idle()
      if (mode === "background") await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: sid }] }))
      if (mode === "quota") {
        h.sessions.get(sid)!.outcome = "failed"
        await h.emitSessionEvent("session.execution.failed", { sessionID: sid, error: { status: 429, message: "Quota" } })
        await nextTurn()
        await nextTurn()
      }
      if (work && mode !== "during resume") {
        await idle(mode === "foreign" ? "ses_other" : sid)
        if (mode === "finished") await idle()
        await nextTurn()
      }
      if (mode === "paused") await h.callRpc("control", { missionID: child.id, action: "pause", graceful: true })
      assert.equal(h.prompts.length, 1)
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      if (mode === "startup") {
        assert.equal(contexts, 1)
        assert.ok((await runtime.store.get(child.id))?.pendingInstruction)
        await h.dispose() // Only the new runtime can take over the pending receipt.
        await runtime.reconcileStartup({ missionIDs: [child.id] })
      }
      const waiting = mode === "owned" || mode === "paused" || mode === "during resume"
      if (waiting) {
        await nextTurn()
        const held = (await runtime.store.get(child.id))!
        assert.deepEqual([held.pendingInstruction, held.autonomy?.turns, held.autonomy?.stalls, h.prompts.length], [undefined, 0, 0, 1])
        assert.ok(held.autonomy?.backgroundAt)
        await idle()
      }
      const advance = work || mode === "release" || mode === "startup"
      if (advance) await waitUntil(() => h.prompts.length > 1, 600)
      await nextTurn()
      const current = (await runtime.store.get(child.id))!
      if (mode === "quota") {
        assert.equal(current.autonomy!.phase, "quota")
        assert.equal(current.autonomy!.attempts, 1)
        assert.ok(current.autonomy!.retryAt! > since + 59_000)
      }
      assert.deepEqual([current.runs.length, current.runs[0]?.id, current.pendingInstruction], [1, runID, undefined])
      assert.equal(current.autonomy!.turns, Number(advance))
      if (mode !== "background") assert.equal(current.autonomy!.backgroundAt, undefined)
      assert.equal(attempts, 1)
      assert.equal(h.prompts.length, 1 + Number(advance))
      assert.deepEqual(h.prompts.filter(p => p.text === prompt).map(p => p.sessionID), [sid])
      if (mode === "background") {
        assert.ok(current.autonomy!.backgroundAt)
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        assert.equal((await runtime.store.get(child.id))?.autonomy?.turns, 1)
      }
    } finally { await h.dispose() }
  })
}

for (const restoring of [true, false]) for (const nested of [true, false]) {
  it(`identity: an interrupt committed during the last Goal read revokes the opening (restoring: ${restoring}, nested: ${nested})`, async () => {
    let interrupt: (() => Promise<void>) | undefined
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, beforeGoalRead: async () => {
      const once = interrupt
      interrupt = undefined
      await once?.()
    } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const branch = restoring && nested ? await h.callRpc("create", { ...brief, parentID: root.id, start: false }) : undefined
      const prompt = "Verify the original release"
      const m = await h.callRpc("create", { ...brief, parentID: branch?.id ?? (nested || restoring ? root.id : null),
        schedules: [{ ...schedules[0], kind: "prompt", prompt }] })
      const id = m.schedules[0].automationID, sid = m.sessionID
      const { store } = runtimeFor(h, m)
      const key = missionDocKey(store.projectToken, m.id)
      let returned = false
      const revoke = async () => {
        await h.emitUserInterrupt(sid)
        await waitUntil(() => (h.storageData.get(key) as any).status === "paused"
          && ![...childInterrupts].some(event => event.sessionID === sid), 600)
        returned = true
      }
      const opening = restoring && holdOpening(h)
      if (!restoring) interrupt = revoke
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      if (opening) {
        try {
          await opening.waiting
          await suspendCalendar(h, root.id)
        } finally { opening.release() }
      }
      const { runID } = await tick
      if (restoring) {
        interrupt = revoke
        await h.callRpc("update", { missionID: branch?.id ?? m.id, parentID: null })
      }
      await waitUntil(() => returned, 800)
      await nextTurn()
      const paused = (await store.get(m.id))!
      assert.deepEqual([paused.status, paused.autonomy?.phase, h.prompts.length], ["paused", "interrupted", 0])
      assert.equal(paused.pendingInstruction?.runID, runID)
      await h.callRpc("control", { missionID: m.id, action: "resume" })
      await waitUntil(() => h.prompts.length > 0)
      const active = (await store.get(m.id))!
      assert.deepEqual([active.status, active.runs.length, active.runs[0]?.id, active.pendingInstruction], ["running", 1, runID, undefined])
      assert.deepEqual(h.prompts.map(p => p.text), [prompt])
    } finally { await h.dispose() }
  })
}

it("identity: restores a Goal instruction after a failed document read following context", async () => {
  let armed = false, failed = false
  const h = await createMockPluginHarness({ skipStartupReconcile: true, failStorageGet: () => armed && !failed && (failed = true) })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
    const id = m.schedules[0].automationID
    const opening = holdOpening(h)
    const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID, id)
    try {
      await opening.waiting
      await suspendCalendar(h, root.id)
    } finally { opening.release() }
    const { runID } = await tick
    const { store } = runtimeFor(h, m)
    const receipt = (await store.get(m.id))!.pendingInstruction!
    const ids: Array<string | undefined> = []
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, {
      context: () => Effect.sync(() => { armed = true; return [] }),
      prompt: (i: Parameters<typeof prompt>[0]) => { ids.push(i.id); return prompt(i) },
    })
    await h.callRpc("update", { missionID: m.id, parentID: null })
    await waitUntil(() => failed)
    await waitUntil(() => h.prompts.length === 1, 700)
    const current = (await store.get(m.id))!
    assert.deepEqual(ids, [receipt.messageID])
    assert.deepEqual(h.prompts.map(p => p.text), [receipt.text])
    assert.deepEqual([current.runs[0]?.id, current.pendingInstruction, h.commands.length], [runID, undefined, 1])
  } finally { await h.dispose() }
})

for (const fault of [
  "context", "goal", "both", "delivered", "persistent", "replacement", "suspension", "stop", "lost reply", "overlap",
]) {
  it(`rechecks only the pending instruction's unavailable reads after graceful resume (${fault})`, async () => {
    let target = "", contexts = 0, failures = 0
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: id => {
        if (id !== target || !contexts || fault === "context") return false
        if (fault !== "persistent" && failures) return false
        failures++
        return true
      } })
    try {
      const ancestor = await h.callRpc("create", { ...brief, schedules })
      const root = await h.callRpc("create", { ...brief, parentID: ancestor.id })
      const prompt = "Review the release notes"
      const child = await h.callRpc("create", { ...brief, parentID: root.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt }] })
      const id = child.schedules[0].automationID
      target = child.sessionID
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), target, id)
      try {
        await opening.waiting
        await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
      } finally { opening.release() }
      const { runID } = await tick
      const { store } = runtimeFor(h, root)
      const receipt = (await store.get(child.id))?.pendingInstruction
      assert.equal(receipt?.runID, runID)
      const { prompt: send } = h.ctx.session
      const uncertain = fault === "lost reply" || fault === "overlap"
      Object.assign(h.ctx.session, {
        context: () => {
          if (++contexts === 1 && (fault === "context" || fault === "both")) return Effect.fail(new Error("offline"))
          return Effect.succeed(fault === "delivered" && contexts > 1 ? [{ id: receipt!.messageID, type: "user" }] : [])
        },
        prompt: (i: Parameters<typeof send>[0]) => uncertain
          ? send(i).pipe(Effect.andThen(Effect.fail(new Error("lost reply")))) : send(i),
      })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      const live = h.goals.get(target)!
      assert.equal(live.status, "active")
      const delivered = () => h.prompts.filter(p => p.sessionID === target).map(p => p.text)
      if (fault === "replacement") h.goals.set(target, { ...live, id: "foreign" })
      else if (fault === "suspension") await suspendCalendar(h, ancestor.id)
      else if (fault === "stop") await h.callRpc("control", { missionID: child.id, action: "stop" })
      else if (fault === "overlap") await h.callRpc("control", { missionID: root.id, action: "resume" })
      else if (fault === "goal") {
        await h.emitGoalChanged(target, live)
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: target, background: [] }))
      }
      const expected = uncertain || ["context", "goal", "both"].includes(fault)
      if (!expected || uncertain) await new Promise(resolve => setTimeout(resolve, 700))
      else await waitUntil(() => delivered().length > 0, 700)
      const saved = await store.get(child.id)
      assert.deepEqual(delivered(), expected ? [prompt] : [])
      assert.equal(opening.attempts, expected ? 2 : 1)
      assert.equal(saved?.runs.at(-1)?.id, runID)
      if (fault === "persistent") assert.equal(contexts, 3)
      if (uncertain || ["persistent", "replacement", "suspension"].includes(fault)) assert.deepEqual(saved?.pendingInstruction, receipt)
      else assert.equal(saved?.pendingInstruction, undefined)
    } finally { await h.dispose() }
  })
}

for (const autonomous of [true, false]) for (const mode of [
  "calendar", "graceful", "already delivered", "unavailable", "stopped", "replaced goal",
  "replacement during inventory", "suspension during verification",
]) {
  if (autonomous && (mode === "replaced goal" || mode === "replacement during inventory")) continue
  it(`${autonomous ? "projection: " : ""}restores only the missing instruction of the resumed pass (${mode})`, async () => {
    let suspend: (() => Promise<void>) | undefined
    const h = await createMockPluginHarness({ autonomous, skipStartupReconcile: true, beforeGoalRead: async () => {
      const once = suspend
      suspend = undefined
      await once?.()
    } })
    try {
      const ancestor = mode === "suspension during verification" && await h.callRpc("create", { ...brief, schedules })
      const root = await h.callRpc("create", { ...brief, schedules, parentID: ancestor ? ancestor.id : null })
      const prompt = "Check the release notes"
      const rule = { ...schedules[0], kind: "prompt", prompt }
      const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [rule] })
      const id = child.schedules[0].automationID
      const send = h.ctx.session.prompt
      const ids: Array<string | undefined> = []
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof send>[0]) => {
          ids.push(i.id)
          return mode === "already delivered" && ids.length === 1 ? send(i).pipe(Effect.andThen(Effect.never)) : send(i)
        },
      })
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)
      try {
        await opening.waiting
        if (mode === "already delivered") {
          opening.release()
          await waitUntil(() => h.prompts.length === 1)
          Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: ids[0] }]) })
        }
        if (mode === "graceful") await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
        else await suspendCalendar(h, root.id)
      } finally { opening.release() }
      const { runID, outcome } = await tick
      assert.equal(outcome, "fired")
      assert.equal(h.prompts.length, mode === "already delivered" ? 1 : 0)
      if (mode === "unavailable") Object.assign(h.ctx.session, { context: () => Effect.fail(new Error("offline")) })
      if (mode === "stopped") await h.callRpc("control", { missionID: child.id, action: "stop" })
      if (mode === "replaced goal") h.goals.set(child.sessionID, { ...h.goals.get(child.sessionID)!, id: "replacement" })
      if (mode === "calendar") await h.callRpc("update", { missionID: child.id, schedules: [{ ...rule, prompt: "Next pass" }] })
      const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
      if (ancestor) {
        suspend = () => suspendCalendar(h, ancestor.id)
        await resume()
        assert.equal((await h.callRpc("document", { missionID: ancestor.id })).mission.status, "paused")
        assert.deepEqual(h.prompts, [])
        assert.equal((await runtimeFor(h, root).store.get(child.id))?.pendingInstruction?.messageID, ids[0])
        await h.callRpc("control", { missionID: ancestor.id, action: "resume" })
      }
      if (mode === "replacement during inventory") {
        const original = h.goals.get(child.sessionID)!
        const { scan } = h.ctx.storage
        let checking = false
        Object.assign(h.ctx.session, { context: () => Effect.sync(() => { checking = true; return [] }) })
        Object.assign(h.ctx.storage, {
          scan: (...args: Parameters<typeof scan>) => scan(...args).pipe(Effect.tap(() => Effect.sync(() => {
            if (!checking) return
            Object.assign(h.ctx.storage, { scan })
            h.goals.set(child.sessionID, { ...original, id: "replacement" })
          }))),
        })
        await resume()
        assert.equal(h.goals.get(child.sessionID)?.id, "replacement")
        assert.deepEqual(h.prompts, [])
        assert.equal((await runtimeFor(h, root).store.get(child.id))?.pendingInstruction?.messageID, ids[0])
        h.goals.set(child.sessionID, original)
      }
      await resume()
      if (mode === "unavailable") {
        assert.equal(opening.attempts, 1)
        Object.assign(h.ctx.session, { context: () => Effect.succeed([]) })
      }
      await resume()
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.runs.length, 1)
      assert.equal(mission.runs[0].id, runID)
      const stale = mode === "stopped" || mode === "replaced goal"
      assert.deepEqual(h.prompts.map(p => p.text), stale ? [] : [prompt])
      assert.equal(opening.attempts, stale || mode === "already delivered" ? 1 : 2)
      if (!stale) {
        assert.ok(ids[0])
        assert.equal(new Set(ids).size, 1)
      }
    } finally { await h.dispose() }
  })
}

it("revokes the opening after a calendar suspension write loses its acknowledgement", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalCommand: () => true })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const opening = holdOpening(h)
    const launch = h.callRpc("create", { ...brief, parentID: root.id })
    const { set } = h.ctx.storage
    let lost = false
    try {
      await opening.waiting
      Object.assign(h.ctx.storage, {
        set: (...args: Parameters<typeof set>) => {
          if (lost || !args[0].endsWith(`/${root.id}`) || (args[1] as { status?: string }).status !== "paused") return set(...args)
          lost = true
          return set(...args).pipe(Effect.andThen(Effect.fail(new Error("lost acknowledgement"))))
        },
      })
      await suspendCalendar(h, root.id)
      assert.equal((await h.callRpc("document", { missionID: root.id })).mission.status, "paused")
    } finally { opening.release() }
    const child = await launch
    assert.ok(lost)
    assert.deepEqual([h.prompts.length, child.status, child.runs[0].status], [0, "failed", "failed"])
  } finally { await h.dispose() }
})

for (const state of ["active", "paused goal", "replacement", "partial stop"]) {
  it(`only queues a report to the active coordinator under a suspended calendar (${state})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const parent = await h.callRpc("create", { ...brief, parentID: root.id })
      const leaf = await h.callRpc("create", { ...brief, parentID: parent.id })
      await suspendCalendar(h, root.id)
      const sid = parent.sessionID
      const active = h.goals.get(sid)!
      const { command, prompt } = h.ctx.session
      if (state === "partial stop") {
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "clear"
            ? Effect.fail(new Error("clear refused")) : command(i),
        })
        await assert.rejects(h.callRpc("control", { missionID: root.id, action: "stop" }), conflict)
        assert.ok((await runtimeFor(h, root).store.get(root.id))?.pendingStopSessionIDs)
        Object.assign(h.ctx.session, { command })
      }
      if (state === "paused goal") h.goals.set(sid, { ...active, status: "paused", reason: "Paused by the user" })
      if (state === "replacement") h.goals.set(sid, { ...active, id: "other" })
      const notices: Array<Parameters<typeof prompt>[0]> = []
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => { notices.push(i); return prompt(i) },
      })
      const before = h.goals.get(sid)
      const report = await h.callTool("mission_report", { outcome: "completed", summary: "Review passed" }, leaf.sessionID)
      const { mission } = await h.callRpc("document", { missionID: parent.id })
      assert.deepEqual([mission.status, mission.nodes[0].status], ["running", "completed"])
      assert.deepEqual(h.goals.get(sid), before)
      assert.equal(report.notifiedParent, state === "active")
      if (state === "active") {
        assert.equal(notices.length, 1)
        assert.equal(notices[0]!.sessionID, sid)
        assert.equal(notices[0]!.delivery, "queue")
        assert.equal(notices[0]!.resume, false)
        assert.match(notices[0]!.text, /Review passed/)
        await h.callRpc("control", { missionID: root.id, action: "resume" })
      }
      assert.equal(notices.length, state === "active" ? 1 : 0)
      assert.equal(h.commands.some(c => c.text === "resume"), false)
    } finally { await h.dispose() }
  })
}

for (const refused of [false, true]) {
  it(`settles a pending parent notice against the pause outcome (refused: ${refused})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: parent.id })
      const before = h.prompts.length
      const notice = holdOpening(h)
      const report = h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
      try {
        await notice.waiting
        if (refused) Object.assign(h.ctx.session, { command: () => Effect.fail(new Error("pause refused")) })
        const pause = h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
        if (refused) await assert.rejects(pause, conflict)
        else await pause
      } finally { notice.release() }
      assert.equal((await report).notifiedParent, refused)
      const { mission } = await h.callRpc("document", { missionID: parent.id })
      assert.deepEqual([mission.status, mission.nodes[0].status], [refused ? "running" : "paused", "completed"])
      assert.equal(h.goals.get(parent.sessionID)?.status, refused ? "active" : "paused")
      assert.deepEqual(h.prompts.slice(before).map(p => p.sessionID), refused ? [parent.sessionID] : [])
    } finally { await h.dispose() }
  })
}

for (const retry of [false, true]) for (const variant of ["applied", "replaced", "different objective"]) {
  it(`cleans up only the initial goal of an undelivered child after a lost reply (${variant}, retry: ${retry})`, async () => {
    let missing = false
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: () => { const once = missing; missing = false; return once } })
    try {
      const root = await h.callRpc("create", brief)
      const before = h.commands.length
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
          : command(i).pipe(Effect.tap(() => Effect.sync(() => {
            missing = retry
            if (variant === "different objective") h.goals.set(i.sessionID, { ...h.goals.get(i.sessionID)!, objective: "Independent" })
          })), Effect.andThen(Effect.fail(new Error("lost acknowledgement")))),
        prompt: (i: { sessionID: string }) => Effect.sync(() => {
          if (variant === "replaced") h.goals.set(i.sessionID, { ...h.goals.get(i.sessionID)!, id: "replacement" })
        }).pipe(Effect.andThen(Effect.fail(new Error("opening refused")))),
      })
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      const { mission } = await h.callRpc("document", { missionID: root.id })
      assert.deepEqual([child.status, child.runs[0].status, mission.nodes[0].status], ["failed", "failed", "failed"])
      const live = h.goals.get(child.sessionID)
      assert.equal(h.commands.slice(before).filter(c => c.text === "clear").length, variant === "applied" ? 1 : 0)
      if (variant === "applied") assert.equal(live, null)
      if (variant === "replaced") assert.equal(live?.id, "replacement")
      if (variant === "different objective") assert.equal(live?.objective, "Independent")
    } finally { await h.dispose() }
  })
}

it("restores the full scheduled Mission brief once, including the admitted notes and trigger", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const notes = `${"例".repeat(24_000)}\nCheck the release notes`
    const child = await h.callRpc("create", { ...brief, objective: "A".repeat(MISSION_OBJECTIVE_MAX),
      notes, schedules, parentID: root.id })
    const id = child.schedules[0].automationID
    const { prompt } = h.ctx.session
    const attempts: Array<Parameters<typeof prompt>[0]> = []
    Object.assign(h.ctx.session, {
      prompt: (i: Parameters<typeof prompt>[0]) => { attempts.push(i); return prompt(i) },
    })
    const opening = holdOpening(h)
    const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)
    try {
      await opening.waiting
      await suspendCalendar(h, root.id)
    } finally { opening.release() }
    const { outcome, runID } = await tick
    assert.equal(outcome, "fired")
    assert.equal(h.prompts.length, 0)
    assert.ok(attempts[0]!.text.includes(notes))
    assert.match(attempts[0]!.text, /Trigger: Schedule "Daily"/)
    assert.ok(!h.goals.get(child.sessionID)?.objective.includes("Check the release notes"))
    await h.callRpc("update", { missionID: child.id, notes: "Next pass" })
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    assert.equal(h.prompts.length, 1)
    assert.equal(h.prompts[0]!.text, attempts[0]!.text)
    assert.ok(attempts[0]!.id)
    assert.deepEqual(attempts.map(i => i.id), [attempts[0]!.id, attempts[0]!.id])
    const saved = await runtimeFor(h, root).store.get(child.id)
    assert.equal(saved?.pendingInstruction, undefined)
    assert.deepEqual(saved?.runs.map(r => r.id), [runID])
  } finally { await h.dispose() }
})

for (const armed of [false, true]) {
  it(`publishes the actual scheduled outcome when an opening is revoked (armed: ${armed})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalCommand: () => !armed })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const child = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
      const id = child.schedules[0].automationID
      const opening = holdOpening(h)
      const pending = h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)
      try {
        await opening.waiting
        await suspendCalendar(h, root.id)
      } finally { opening.release() }
      const tick = await pending
      const { mission } = await h.callRpc("document", { missionID: child.id })
      const run = mission.runs.at(-1)
      assert.equal(h.prompts.length, 0)
      assert.equal(run.status, armed ? "running" : "failed")
      assert.equal(tick.runID, run.id)
      assert.equal(tick.outcome, mission.schedules[0].lastOutcome)
      assert.equal(tick.reason, armed ? undefined : "not-delivered")
    } finally { await h.dispose() }
  })
}
