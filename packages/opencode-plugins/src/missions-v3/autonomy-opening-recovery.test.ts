import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { createMockPluginHarness, tickArgs, waitUntil } from "./test-harness"
import { calendarRule, holdAccounting, interruptedOpening, setup } from "./test-autonomy"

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
