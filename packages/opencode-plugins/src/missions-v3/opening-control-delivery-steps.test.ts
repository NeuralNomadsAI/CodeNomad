import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn, setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { missionDocKey } from "./schema"
import { createMockPluginHarness, suspendCalendar, tickArgs, waitUntil } from "./test-harness"
import { brief, schedules, holdOpening, runtimeFor, suspendedOpening } from "./test-opening-control"

for (const proof of ["original", "delayed", "finished", "prior busy", "new", "undated", "absent", "queued"]) {
  it(`delivery: an idle before requeue requires proof of the original execution (${proof})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const done = proof === "finished"
      const { peer, sid, saved, current, resume, created } = await suspendedOpening(h, now, done)
      if (done) assert.ok(current().autonomy.backgroundAt)
      const session = h.sessions.get(sid)!
      const busy = done ? session.time!.busy : DateTime.makeUnsafe(proof === "prior busy" ? created - 1 : now())
      session.time = { busy, idle: DateTime.makeUnsafe(now()) }
      const { prompt } = h.ctx.session
      const attempts: Array<string | undefined> = []
      let reads = 0, date = created
      Object.assign(h.ctx.session, {
        context: () => {
          if (!reads++) return Effect.promise(() => peer.handleSessionIdle(sid, Number(!done))).pipe(Effect.andThen(Effect.succeed([])))
          return Effect.succeed(proof === "absent" || (proof === "delayed" && reads <= 3) ? [] : [{ type: "user", id: saved.messageID,
            time: proof === "undated" ? undefined : { created: DateTime.makeUnsafe(date) } }])
        },
        prompt: (i: Parameters<typeof prompt>[0]) => {
          attempts.push(i.id)
          if (proof === "queued") return prompt(i)
          if (proof === "new") {
            date = now()
            session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
          }
          return Effect.fail(new Error("lost reply"))
        },
      })
      await resume()
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      await nextTurn()
      assert.deepEqual(attempts, [saved.messageID])
      const held = proof === "original" || proof === "delayed", advance = done || proof === "new"
      assert.deepEqual([current().status, !!current().pendingInstruction, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [proof === "absent" ? "paused" : "running", proof === "absent", held, Number(advance), proof === "queued" || advance ? 2 : 1])
      if (proof === "absent") assert.deepEqual(current().pendingInstruction, saved)
      if (held) {
        assert.equal(current().autonomy.openingSince, created)
        await peer.handleSessionIdle(sid, 0)
        assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
      }
    } finally { await h.dispose() }
  })
}

it("delivery: a slow native idle check does not exhaust the opening retries", async () => {
  let time = Date.now(), checking = false, release!: () => void
  const now = () => ++time
  const gate = new Promise<void>(resolve => { release = resolve })
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  try {
    const { peer, sid, saved, current, resume, created } = await suspendedOpening(h, now)
    const { get } = h.ctx.session
    h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()) }
    Object.assign(h.ctx.session, {
      context: () => Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]),
      get: (i: Parameters<typeof get>[0]) => {
        if (checking || i.sessionID !== sid) return get(i)
        checking = true
        return Effect.promise(() => gate).pipe(Effect.andThen(get(i)))
      },
    })
    const hook = peer.handleSessionIdle(sid, 1)
    await waitUntil(() => checking)
    const resuming = resume()
    await delay(550)
    const before = current().status
    release()
    await Promise.all([hook, resuming])
    assert.equal(before, "running")
    await waitUntil(() => !current().pendingInstruction, 600)
    assert.deepEqual([current().status, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], ["running", true, 0, 1])
  } finally { release(); await h.dispose() }
})

for (const prior of [true, false]) {
  it(`delivery: verifies work recorded before suspension against the message date (prior: ${prior})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { sid, saved, current, resume, created } = await suspendedOpening(h, now, true)
      const session = h.sessions.get(sid)!
      const busy = DateTime.toEpochMillis(session.time!.busy!)
      const date = prior ? busy + 1 : created
      assert.ok(date < current().autonomy.backgroundAt)
      Object.assign(h.ctx.session, { context: () => Effect.succeed([
        { type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(date) } },
      ]) })
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([current().autonomy.openingSince, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [date, !prior, 0, 1])
    } finally { await h.dispose() }
  })
}

for (const publication of ["confirmation", "resume", "completion", "second confirmation", "current", "late busy", "late busy current"]) {
  it(`delivery: revalidates provisional work when the opening date appears (${publication})`, async () => {
    let time = Date.now(), reads = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current, resume, visible } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const valid = publication.endsWith("current")
      const late = publication.startsWith("late busy")
      const first = now(), second = now(), third = now()
      const [busy, idle, created] = valid ? [second, third, first] : [first, second, third]
      const activity = { busy: DateTime.makeUnsafe(busy), idle: DateTime.makeUnsafe(idle) }
      session.time = late ? {} : activity
      const sample = publication === "confirmation" ? 3 : publication === "second confirmation" ? 5 : 4
      Object.assign(h.ctx.session, { context: () => ++reads < sample ? visible : Effect.succeed(reads === sample
        ? [{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }] : []) })
      await peer.handleSessionIdle(sid, 1)
      await waitUntil(() => current().acknowledgedOpeningID === saved.messageID, 600)
      if (sample > 3) assert.ok(current().autonomy.backgroundAt)
      if (late) session.time = activity
      if (publication === "completion" || sample === 5) {
        await peer.handleSessionIdle(sid, Number(sample === 5))
        await waitUntil(() => reads >= sample, 600)
        await nextTurn()
        await nextTurn()
      }
      if (!late && publication !== "resume" && !valid) {
        assert.deepEqual([current().autonomy.openingSince, current().autonomy.backgroundAt], [created, undefined])
      }
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([current().autonomy.openingSince, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [created, valid, 0, 1])
      if (valid) {
        await peer.handleSessionIdle(sid, 0)
        assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
      }
    } finally { await h.dispose() }
  })
}

for (const overlap of ["completion only", "work then completion", "completion then work"]) {
  it(`delivery: joins opening hooks during the ownership check (${overlap})`, async () => {
    let time = Date.now(), reads = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { sid, saved, current, resume, created } = await suspendedOpening(h, now)
      h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      Object.assign(h.ctx.session, { context: () => {
        reads++
        return Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }])
      } })
      const idle = (owned: boolean) => Effect.runPromise(h.idleHooks[0]!({ sessionID: sid,
        background: owned ? [{ sessionID: sid, kind: "shell" }] : [] }))
      if (overlap === "completion only") {
        await idle(false)
        await nextTurn()
        assert.deepEqual([reads, current().acknowledgedOpeningID, current().autonomy.backgroundAt, h.prompts.length],
          [0, undefined, undefined, 1])
        return
      }
      const finished = overlap === "work then completion"
      await Promise.all([idle(finished), idle(!finished)])
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [!finished, Number(finished), 1 + Number(finished)])
    } finally { await h.dispose() }
  })
}

for (const prior of [true, false]) {
  it(`delivery: a later opening date fences step usage (prior: ${prior})`, async () => {
    let time = Date.now(), reads = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current } = await suspendedOpening(h, now)
      const created = now() + 2
      time = created + 2
      h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(created + (prior ? -1 : 1)) }
      Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: saved.messageID,
        time: ++reads === 1 ? undefined : { created: DateTime.makeUnsafe(created) } }]) })
      await peer.handleSessionIdle(sid, 1)
      await waitUntil(() => current().acknowledgedOpeningID === saved.messageID, 600)
      await peer.resolveSessionContext(sid, true)
      await peer.autonomy.queueUsage(work => work(), sid, now(), 5, 0.1)
      assert.deepEqual([current().autonomy.tokens, current().autonomy.openingSince, !!current().autonomy.backgroundAt],
        [prior ? 0 : 5, created, !prior])
    } finally { await h.dispose() }
  })
}

for (const reader of ["step", "work", "resume", "empty", "offline"]) {
  it(`delivery: refines an undated step receipt without sending again (${reader})`, async () => {
    let time = Date.now(), published = false
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current, resume, visible } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const dispatch = current().autonomy.openingSince
      const busy = now(), idle = now(), created = now()
      assert.ok(dispatch < busy && busy < idle && idle < created)
      const { prompt } = h.ctx.session
      const attempts: Array<string | undefined> = []
      Object.assign(h.ctx.session, {
        context: () => {
          if (!published) return visible
          if (reader === "offline") return Effect.fail(new Error("offline"))
          if (reader === "empty") return Effect.succeed([])
          return Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }])
        },
        prompt: (i: Parameters<typeof prompt>[0]) => { attempts.push(i.id); return prompt(i) },
      })
      const charge = async () => {
        await peer.resolveSessionContext(sid, true)
        await peer.autonomy.queueUsage(work => work(), sid, now(), 7, 0.1)
      }
      session.time = { busy: DateTime.makeUnsafe(dispatch - 1) }
      await charge()
      assert.equal(current().autonomy.tokens, 0)
      published = true
      const dated = reader !== "empty" && reader !== "offline"
      if (dated) session.time = { busy: DateTime.makeUnsafe(busy), idle: DateTime.makeUnsafe(idle) }
      if (reader === "work") await peer.handleSessionIdle(sid, 1)
      if (reader === "step") await charge()
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      await charge()
      const state = current().autonomy
      assert.deepEqual([attempts, state.openingSince, state.backgroundAt, state.tokens, state.turns, h.prompts.length],
        [[], dated ? created : dispatch, undefined, 0, 0, 1])
    } finally { await h.dispose() }
  })
}

for (const overlap of [false, true]) {
  it(`delivery: resume keeps the message date when joining native idle verification (overlap: ${overlap})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    let release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    try {
      const { sid, saved, current, resume } = await suspendedOpening(h, now)
      const dispatch: number = current().autonomy.openingSince
      const created = dispatch + 5
      time = Math.max(time, created)
      h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(dispatch + 2), idle: DateTime.makeUnsafe(dispatch + 3) }
      const { get } = h.ctx.session
      let verifying = false
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]),
        get: (i: Parameters<typeof get>[0]) => {
          if (verifying || i.sessionID !== sid) return get(i)
          verifying = true
          return Effect.promise(() => gate).pipe(Effect.andThen(get(i)))
        },
      })
      const hook = Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: sid, kind: "shell" }] }))
      await waitUntil(() => verifying)
      const resuming = overlap && resume()
      if (overlap) await nextTurn()
      release()
      await hook
      await (resuming || resume())
      await waitUntil(() => !current().pendingInstruction, 600)
      await nextTurn()
      const state = current().autonomy
      assert.deepEqual([state.openingSince, state.backgroundAt, state.turns, h.prompts.length], [created, undefined, 0, 1])
    } finally { release(); await h.dispose() }
  })
}

for (const mode of [
  "ready", "idle unavailable", "write refused", "persistent refusal", "manual Goal", "unavailable Goal",
  "later execution", "foreign message", "session unavailable",
]) {
  it(`delivery: accounts for the step independently of a joined opening idle (${mode})`, async () => {
    let time = Date.now(), failures = 0, refused = 0, first = false, returned = false
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failGoalRead: () => first && mode === "unavailable Goal",
      failSessionGet: () => {
        if (first && mode === "session unavailable") return true
        if (!failures) return false
        failures--
        return true
      } })
    try {
      const { sid, saved, current } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const created = DateTime.makeUnsafe(now())
      session.time = { busy: DateTime.makeUnsafe(now()) }
      const refuseWait = mode === "write refused" || mode === "persistent refusal"
      if (refuseWait) {
        const { set } = h.ctx.storage
        Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
          if (!(args[1] as any)?.autonomy?.backgroundAt || (mode === "write refused" && refused >= 2)) return set(...args)
          refused++
          return Effect.fail(new Error("wait write refused"))
        } })
      }
      if (mode === "manual Goal") h.goals.set(sid, {
        id: "independent", objective: "Manual", status: "active", updatedAt: now(), boot: "manual", rounds: 0, maxRounds: 10,
      })
      const bind = () => Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      const charge = (input: number, cost: number) => h.emitSessionEvent("session.step.ended", { sessionID: sid, cost,
        tokens: { input, output: 0, reasoning: 0, cache: { read: 0, write: 0 } } })
      let joined = false
      Object.assign(h.ctx.session, { context: () => {
        const message = Effect.succeed([{ type: "user", id: first && mode === "foreign message" ? "msg_other" : saved.messageID, time: { created } }])
        if (joined) return message
        joined = true
        return Effect.promise(async () => {
          if (!refuseWait && !["ready", "foreign message", "session unavailable"].includes(mode)) failures = 3
          if (mode === "later execution") session.time = { busy: DateTime.makeUnsafe(now()) }
          await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: sid, kind: "shell" }] }))
          returned = true
        }).pipe(Effect.andThen(message))
      } })
      first = true
      await bind()
      await charge(5, 0.1)
      await waitUntil(() => returned && failures === 0, 600)
      await nextTurn()
      await nextTurn()
      first = false
      h.goals.delete(sid)
      await bind()
      await charge(10, 0.2)
      await waitUntil(() => current().autonomy.tokens >= 10, 600)
      const accepted = mode === "ready" || mode === "idle unavailable" || refuseWait
      const state = current().autonomy
      if (refuseWait) assert.equal(refused, mode === "write refused" ? 2 : 4)
      assert.deepEqual([state.tokens, Math.round(state.cost * 100), state.turns, h.prompts.length], [accepted ? 15 : 10, accepted ? 30 : 20, 0, 1])
      assert.equal(!!state.backgroundAt, !["foreign message", "session unavailable", "persistent refusal"].includes(mode))
    } finally { await h.dispose() }
  })
}

for (const proof of ["published", "missing", "foreign", "later execution"]) {
  it(`delivery: a step read rechecks an empty context for a joined idle (${proof})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current, resume } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const created = DateTime.makeUnsafe(now())
      session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      let reads = 0, returned = false
      Object.assign(h.ctx.session, { context: () => {
        if (++reads === 1) return Effect.promise(async () => {
          await peer.handleSessionIdle(sid, 1)
          returned = true
          if (proof === "later execution") session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
          return []
        })
        return Effect.succeed(proof === "missing" ? [] : [{
          type: "user", id: proof === "foreign" ? "msg_other" : saved.messageID, time: { created },
        }])
      } })
      await peer.resolveSessionContext(sid, true)
      await peer.autonomy.queueUsage(work => work(), sid, now(), 5, 0.1)
      assert.ok(returned)
      assert.equal(reads, 2)
      const { tokens, cost, backgroundAt } = current().autonomy
      const published = proof === "published"
      assert.deepEqual([tokens, cost, !!backgroundAt], published ? [5, 0.1, true] : [0, 0, false])
      if (!published) {
        assert.deepEqual(current().pendingInstruction, saved)
        return
      }
      await resume()
      await waitUntil(() => !current().pendingInstruction, 600)
      await nextTurn()
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [true, 0, 1])
      await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
    } finally { await h.dispose() }
  })
}

for (const proof of ["dated", "undated", "finished", "visible", "offline", "delayed", "missing", "foreign", "later execution"]) {
  it(`delivery: an idle after requeue survives delayed publication (${proof})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
      const sid = m.sessionID, id = m.schedules[0].automationID
      const peer = runtimeFor(h, m, now)
      const current = () => h.storageData.get(missionDocKey(peer.store.projectToken, m.id)) as any
      const { prompt } = h.ctx.session
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      try {
        await opening.waiting
        await suspendCalendar(h, root.id)
      } finally { opening.release() }
      await tick
      assert.equal(h.prompts.length, 0)
      const saved = current().pendingInstruction
      const done = proof === "finished"
      const idle = (owned: boolean) => Effect.runPromise(h.idleHooks[0]!({ sessionID: sid,
        background: owned ? [{ sessionID: sid, kind: "shell" }] : [] }))
      const attempts: Array<string | undefined> = []
      let created = 0, reads = 0, returned = false, held = false
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => {
          attempts.push(i.id)
          return prompt(i).pipe(Effect.andThen(Effect.promise(async () => {
            created = now()
            h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
            if (done) {
              await idle(true)
              held = !!current().autonomy.backgroundAt
            }
          })), Effect.andThen(Effect.fail(new Error("lost reply"))))
        },
        context: () => {
          if (!created) return Effect.succeed([])
          const visible = Effect.succeed([{ type: "user", id: proof === "foreign" ? "msg_other" : saved.messageID,
            time: proof === "undated" ? undefined : { created: DateTime.makeUnsafe(created) } }])
          if (++reads > 1) return proof === "missing" || (proof === "delayed" && reads === 2) ? Effect.succeed([]) : visible
          return Effect.promise(async () => {
            await idle(!done)
            returned = true
            if (proof === "later execution") h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
          }).pipe(Effect.andThen(
            proof === "visible" ? visible : proof === "offline" ? Effect.fail(new Error("offline")) : Effect.succeed([])))
        },
      })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      await nextTurn()
      assert.ok(returned && (!done || held))
      assert.deepEqual(attempts, [saved.messageID])
      if (proof === "missing" || proof === "foreign") {
        assert.deepEqual([current().status, current().pendingInstruction, current().autonomy.backgroundAt, h.prompts.length],
          ["paused", saved, undefined, 1])
        return
      }
      const advance = done || proof === "later execution"
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [!advance, Number(advance), 1 + Number(advance)])
      if (!advance) await idle(false)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
    } finally { await h.dispose() }
  })
}

for (const proof of ["dated", "undated", "foreign", "completion", "unavailable", "exhausted"]) {
  it(`delivery: the final Goal read can reveal an opening before requeue (${proof})`, async () => {
    let time = Date.now(), onGoal: (() => Promise<void>) | undefined
    const now = () => ++time
    let failures = 0
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failSessionGet: () => {
        if (!failures) return false
        failures--
        return true
      }, beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { peer, sid, saved, current, resume } = await suspendedOpening(h, now)
      const original = current().autonomy.openingSince
      const created = now()
      const { prompt } = h.ctx.session
      const attempts: Array<string | undefined> = []
      let reads = 0, returned = false
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => { attempts.push(i.id); return prompt(i) },
        context: () => Effect.succeed(++reads === 1 || (reads > 2 && proof === "unavailable") ? [] : [{
          type: "user", id: proof === "foreign" ? "msg_other" : saved.messageID,
          time: proof === "undated" ? undefined : { created: DateTime.makeUnsafe(created) },
        }]),
      })
      onGoal = async () => {
        if (!reads) return
        onGoal = undefined
        h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
        if (proof === "completion") {
          const { get } = h.ctx.session
          Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
            Object.assign(h.ctx.session, { get })
            return Effect.promise(() => peer.handleSessionIdle(sid, 0)).pipe(Effect.andThen(get(i)))
          } })
        }
        if (proof === "unavailable") failures = 3
        if (proof === "exhausted") failures = 9
        await peer.handleSessionIdle(sid, 1)
        returned = true
      }
      await resume()
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      await nextTurn()
      assert.ok(returned && reads >= 2)
      assert.equal(failures, 0)
      const missing = proof === "foreign"
      assert.deepEqual(attempts, missing ? [saved.messageID] : [])
      if (proof === "exhausted") {
        assert.deepEqual([reads, current().status, current().pendingInstruction, current().autonomy.backgroundAt, h.prompts.length],
          [2, "paused", saved, undefined, 1])
        assert.deepEqual([current().acknowledgedOpeningID, current().autonomy.openingSince], [saved.messageID, created])
        Object.assign(h.ctx.session, { context: () => Effect.succeed([]) })
        await resume()
        await waitUntil(() => h.prompts.length > 1, 600)
        assert.deepEqual([current().pendingInstruction, current().autonomy.turns, attempts, h.prompts.length], [undefined, 1, [], 2])
        return
      }
      if (proof === "completion") {
        assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
        return
      }
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [!missing, 0, missing ? 2 : 1])
      if (!missing) {
        assert.equal(current().autonomy.openingSince, proof === "undated" ? original : created)
        await peer.handleSessionIdle(sid, 0)
        assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
      }
    } finally { await h.dispose() }
  })
}

for (const failure of ["wait write", "wait write then end", "end read", "end write", "end read paused", "end write paused"]) {
  it(`delivery: retries a joined observation before releasing the opening (${failure})`, async () => {
    let time = Date.now(), failures = 0, writes = 0, joined = false
    let onGoal: (() => Promise<void>) | undefined
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failSessionGet: () => { if (!failures) return false; failures--; return true },
      beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { peer, sid, saved, current, resume, created } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const wait = failure.startsWith("wait")
      const { set } = h.ctx.storage
      session.time = { busy: DateTime.makeUnsafe(now()) }
      const observe = async () => {
        joined = true
        await peer.handleSessionIdle(sid, Number(wait))
        if (failure.startsWith("end read")) failures = 3
        else writes = wait ? 4 : 2
      }
      Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
        const doc = args[1] as any
        if (!writes || doc?.id !== current().id || !!doc.autonomy.backgroundAt !== wait) return set(...args)
        writes--
        return Effect.fail(new Error("offline"))
      } })
      Object.assign(h.ctx.session, { context: () => Effect.promise(async () => {
        if (wait && !joined) await observe()
        return [{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]
      }) })
      if (!wait) {
        await peer.handleSessionIdle(sid, 1)
        await waitUntil(() => current().acknowledgedOpeningID === saved.messageID, 600)
        assert.ok(current().autonomy.backgroundAt)
        onGoal = async () => { onGoal = undefined; await observe() }
      }
      session.time.idle = DateTime.makeUnsafe(now())
      await peer.resolveSessionContext(sid, true)
      await peer.autonomy.queueUsage(work => work(), sid, now(), 5, 0.1)
      assert.deepEqual([joined, failures, writes, current().autonomy.tokens], [true, 0, 0, 5])
      if (failure === "wait write then end") {
        assert.equal(current().autonomy.backgroundAt, undefined)
        await peer.handleSessionIdle(sid, 0)
      }
      const control = (action: string) => h.callRpc("control", { missionID: current().id, action, graceful: true })
      if (failure.endsWith(" paused")) {
        assert.ok(current().autonomy.backgroundAt)
        await control("pause")
        assert.equal(current().status, "paused")
        assert.equal(current().acknowledgedOpeningID, saved.messageID)
      }
      await resume()
      if (failure.endsWith(" paused") && current().status === "paused") await control("resume")
      await waitUntil(() => !current().pendingInstruction, 600)
      await nextTurn()
      const held = failure === "wait write"
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [held, Number(!held), held ? 1 : 2])
      if (held) await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
    } finally { await h.dispose() }
  })
}

for (const stage of ["Goal", "session", "unavailable Goal"]) {
  it(`delivery: a step's ${stage} read can await the end of its opening work`, async () => {
    let time = Date.now(), onGoal: (() => Promise<void>) | undefined
    const now = () => ++time
    let fail = false
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failGoalRead: () => {
        if (!fail) return false
        fail = false
        return true
      }, beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { peer, sid, current, visible, resume } = await suspendedOpening(h, now)
      let returned = false, started = false
      const finish = async () => {
        started = !!current().autonomy.backgroundAt
        await peer.handleSessionIdle(sid, 0)
        returned = true
      }
      const { get } = h.ctx.session
      Object.assign(h.ctx.session, {
        context: () => Effect.promise(async () => {
          Object.assign(h.ctx.session, { context: () => visible })
          await peer.handleSessionIdle(sid, 1)
        }).pipe(Effect.andThen(visible)),
        get: (i: Parameters<typeof get>[0]) => {
          if (stage !== "session" || !current().autonomy.backgroundAt) return get(i)
          Object.assign(h.ctx.session, { get })
          return Effect.promise(finish).pipe(Effect.andThen(get(i)))
        },
      })
      const unavailable = stage === "unavailable Goal"
      if (stage !== "session") onGoal = async () => { onGoal = undefined; await finish(); fail = unavailable }
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.1,
        tokens: { input: 3, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
      await waitUntil(() => started, 600)
      await waitUntil(() => returned && !fail && (unavailable || current().autonomy.tokens === 5), 600)
      await nextTurn()
      assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.tokens, current().autonomy.cost, h.prompts.length],
        [undefined, unavailable ? 0 : 5, unavailable ? 0 : 0.1, 1])
      h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
      await resume()
      await waitUntil(() => h.prompts.length > 1, 600)
      assert.deepEqual([current().pendingInstruction, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
    } finally { await h.dispose() }
  })
}

it("delivery: owned work ending inside a restored prompt releases only its own turn", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", { ...brief, schedules })
    const sid = m.sessionID, id = m.schedules[0].automationID
    const { store } = runtimeFor(h, m)
    const { prompt } = h.ctx.session
    const opening = holdOpening(h)
    const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
    try {
      await opening.waiting
      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    } finally { opening.release() }
    const { runID } = await tick
    let held = false
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.tap(() =>
      Effect.promise(async () => {
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: sid, kind: "shell" }] }))
        const before = (await store.get(m.id))!
        held = !!before.autonomy?.backgroundAt && before.autonomy.turns === 0 && !!before.pendingInstruction
        h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(Date.now() + 1) }
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      }))) })
    await h.callRpc("control", { missionID: m.id, action: "resume" })
    assert.ok(held)
    await waitUntil(() => h.prompts.length > 1, 600)
    await nextTurn()
    const current = (await store.get(m.id))!
    assert.deepEqual([current.runs[0]?.id, current.pendingInstruction, current.autonomy?.turns, current.autonomy?.backgroundAt],
      [runID, undefined, 1, undefined])
    assert.equal(h.prompts.length, 2)
  } finally { await h.dispose() }
})
