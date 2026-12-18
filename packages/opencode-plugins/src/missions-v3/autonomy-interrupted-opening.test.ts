import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { createMockPluginHarness, waitUntil } from "./test-harness"
import { calendarRule, interruptedOpening, setup } from "./test-autonomy"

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
