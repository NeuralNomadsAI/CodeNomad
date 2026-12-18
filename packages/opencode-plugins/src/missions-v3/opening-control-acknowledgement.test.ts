import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn, setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { childInterrupts } from "./runtime-locks"
import { missionDocKey } from "./schema"
import { createMockPluginHarness, suspendCalendar, tickArgs, waitUntil } from "./test-harness"
import { brief, schedules, holdOpening, runtimeFor, delayOwnerScan } from "./test-opening-control"

for (const mode of ["undated", "dated", "earlier busy", "new interruption", "after deadline"]) {
  it(`Resume acknowledges the interruption before late opening confirmation (${mode})`, async () => {
    let now = Date.now(), dispatched = 0, created = 0
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
      const { store } = runtimeFor(h, m)
      const doc = () => h.storageData.get(missionDocKey(store.projectToken, m.id)) as any
      const { prompt } = h.ctx.session
      const opening = holdOpening(h)
      const id = m.schedules[0].automationID
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID, id)
      try {
        await opening.waiting
        await suspendCalendar(h, root.id)
      } finally { opening.release() }
      const { runID } = await tick
      const saved = doc().pendingInstruction
      const session = h.sessions.get(m.sessionID)!
      const old = DateTime.makeUnsafe(++now)
      const attempts: Array<string | undefined> = []
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
        attempts.push(i.id)
        dispatched = performance.now()
        created = ++now
        return prompt(i).pipe(Effect.andThen(Effect.fail(new Error("lost reply"))))
      } })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      await waitUntil(() => h.prompts.length === 1 && !!doc().autonomy.openingSince, 150)
      session.time = { busy: mode === "earlier busy" ? old : DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
      session.outcome = "interrupted"
      await h.emitUserInterrupt(m.sessionID)
      await waitUntil(() => doc().status === "paused" && ![...childInterrupts].some(event => event.sessionID === m.sessionID), 150)
      assert.deepEqual([doc().autonomy.phase, doc().pendingInstruction], ["interrupted", saved])
      const newer = mode === "new interruption"
      Object.assign(h.ctx.session, { context: () => {
        if (newer) session.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
        return Effect.succeed([{ type: "user", id: saved.messageID,
          time: mode === "dated" ? { created: DateTime.makeUnsafe(created) } : undefined }])
      } })
      if (mode === "after deadline") await delay(250)
      else assert.ok(performance.now() - dispatched < 200)
      await h.callRpc("control", { missionID: m.id, action: "resume" })
      await delay(250)
      const advance = !newer && mode !== "earlier busy"
      assert.deepEqual(attempts, [saved.messageID])
      assert.deepEqual([doc().status, doc().autonomy.phase, doc().runs[0].id, doc().pendingInstruction, doc().autonomy.turns],
        [newer ? "paused" : "running", newer ? "interrupted" : "working", runID, undefined, Number(advance)])
      assert.equal(h.prompts.filter(row => row.text === saved.text).length, 1)
      assert.equal(h.prompts.length, 1 + Number(advance))
    } finally { await h.dispose() }
  })
}

for (const paused of [false, true, "graceful"]) it(`a late receipt without a timestamp keeps the requeue boundary across releases (paused: ${paused})`, async () => {
  let now = Date.now()
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
    const { store } = runtimeFor(h, m)
    const { prompt } = h.ctx.session
    const opening = holdOpening(h)
    const id = m.schedules[0].automationID
    const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID, id)
    try {
      await opening.waiting
      await suspendCalendar(h, root.id)
    } finally { opening.release() }
    await tick
    const saved = (await store.get(m.id))!.pendingInstruction!
    const session = h.sessions.get(m.sessionID)!
    const busy = DateTime.makeUnsafe(++now)
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) =>
      prompt(i).pipe(Effect.andThen(Effect.fail(new Error("lost reply")))) })
    const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
    await resume()
    session.time = { busy, idle: DateTime.makeUnsafe(++now) }
    if (paused === "graceful") {
      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      await delay(250)
    }
    if (paused) await waitUntil(() => (h.storageData.get(missionDocKey(store.projectToken, m.id)) as any).status === "paused", 600)
    Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: saved.messageID }]) })
    await resume()
    await nextTurn()
    const doc = (await store.get(m.id))!
    assert.deepEqual([doc.pendingInstruction, doc.autonomy?.turns, h.prompts.length], [undefined, 0, 1])
  } finally { await h.dispose() }
})

for (const mode of ["early idle", "early release", "early failed release", "early finish", "early finish undated",
  "early finish offline", "early finish repeated", "early finish renewed", "early finish old busy", "early finish old peer",
  "early finish renewed same millisecond", "early finish renewed before proof", "early finish child wait",
  "early finish replacement during context", "early finish replacement during admission", "early finish replacement stale",
  "early finish after renewal",
  "early finish session outage", "early finish storage outage", "early finish renewed checking",
  "early finish renewed after clear", "early finish renewed after clear while busy", "early finish queued renewal",
  "early finish session exhausted", "early finish session replaced", "early finish session paused",
  "early finish stale renewal",
  "early finish late renewal", "early finish late renewal stale end",
  "early finish clear refused", "early finish clear lost reply", "early finish storage replaced", "early finish nested Goal",
  "early finish clear twice", "early finish nested Goal work", "early finish storage replaced before observation",
  "prior delivery", "prior busy", "foreign message",
  "prior delivery background", "prior busy background", "foreign background",
  "late background", "late offline background", "late finished background", "late delayed background",
  "prior busy late background", "foreign late background", "late undated background", "late replaced background",
  "late foreign work background", "late confirmed finish background"]) {
  it(`only the confirmed message dates a lost acknowledgement (${mode})`, async () => {
    let now = Date.now(), created = 0, onGoal: (() => Promise<void>) | undefined
    const cleared = mode.startsWith("early finish renewed after clear")
    const lateRenewal = mode.startsWith("early finish late renewal")
    const tied = mode === "early finish renewed same millisecond" || cleared
    let target = "", failures = 0
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => tied ? now : ++now,
      beforeGoalRead: async () => { await onGoal?.() },
      failStorageGet: key => key === target && failures++ < 2 })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
      const child = (mode === "early finish child wait" || cleared || lateRenewal) && await h.callRpc("create", { ...brief, parentID: m.id, schedules })
      const peer = runtimeFor(h, m, () => ++now)
      const { store } = peer
      const doc = () => h.storageData.get(missionDocKey(store.projectToken, m.id)) as any
      const sid = m.sessionID, id = m.schedules[0].automationID
      const { prompt } = h.ctx.session
      const early = mode.startsWith("early")
      const background = mode.endsWith("background"), priorBusy = mode.startsWith("prior busy"), foreign = mode.startsWith("foreign")
      const late = mode.includes("late"), undated = mode === "late undated background" || mode === "early finish undated"
      const finished = mode === "late finished background" || mode === "late confirmed finish background"
      const replaced = mode === "late replaced background", otherWork = mode === "late foreign work background"
      const ids: Array<string | undefined> = []
      let visible = false
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => {
          ids.push(i.id)
          const first = ids.length === 1
          if (!first && background) return Effect.promise(async () => {
            await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: otherWork ? root.sessionID : sid }] }))
            if (mode === "late confirmed finish background") visible = true
            if (finished) await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
            if (replaced) h.sessions.get(sid)!.time!.busy = DateTime.makeUnsafe(++now)
            if (late && mode !== "late delayed background") visible = true
            h.sessions.get(sid)!.time!.idle = DateTime.makeUnsafe(++now)
          }).pipe(Effect.andThen(Effect.fail(new Error("lost"))))
          const accept = first !== early ? prompt(i).pipe(Effect.map(() => { created = ++now })) : Effect.void
          return accept.pipe(Effect.andThen(first ? Effect.never : Effect.fail(new Error("lost"))))
        },
        context: () => mode === "late offline background" && !visible && ids.length === 2 ? Effect.fail(new Error("offline"))
          : Effect.succeed(visible || (!early && !late && ids.length === 2)
            ? [{ type: "user", id: foreign ? "msg_other" : ids[0], time: undated ? undefined : { created: DateTime.makeUnsafe(created) } }] : []),
      })
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      await waitUntil(() => early ? ids.length === 1 : !!created)
      await suspendCalendar(h, root.id)
      await tick
      const receipt = doc().pendingInstruction
      const session = h.sessions.get(sid)!
      if (!early) session.time = { busy: DateTime.makeUnsafe(priorBusy ? created - 1 : ++now),
        idle: background ? undefined : DateTime.makeUnsafe(++now) }
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      if (mode === "late delayed background") {
        await delay(30)
        assert.deepEqual(doc().pendingInstruction, receipt)
        visible = true
      }
      if (early) {
        await delay(20)
        session.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
        if (mode.startsWith("early finish")) {
          const idle = (working: boolean) => Effect.runPromise(h.idleHooks[0]!({
            sessionID: sid, background: working ? [{ sessionID: sid, kind: "shell" }] : [],
          }))
          await idle(true)
          await nextTurn()
          const { backgroundAt, since } = doc().autonomy
          assert.ok(backgroundAt && since < created)
          assert.deepEqual(doc().pendingInstruction, receipt)
          const { get } = h.ctx.session
          const afterRenewal = mode === "early finish after renewal"
          const renewed = mode === "early finish renewed before proof" || afterRenewal
          const replacement = mode.startsWith("early finish replacement")
          const stale = mode === "early finish replacement stale"
          const queued = mode === "early finish queued renewal"
          const outage = mode.startsWith("early finish session")
          const exhausted = mode.endsWith("session exhausted")
          const changed = mode.endsWith("session replaced")
          const paused = mode.endsWith("session paused")
          const staleRenewal = mode.endsWith("stale renewal")
          let clears = 0, nested = false
          let sessionFailures = 0
          let reads = 0, replacing = false, release!: () => void
          const gate = new Promise<void>(resolve => { release = resolve })
          Object.assign(h.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
            if (input.sessionID !== sid) return get(input)
            const signal = ++reads === (queued ? 2 : 1)
            if (outage && (signal || (sessionFailures && (sessionFailures < 3 || exhausted)))) {
              return Effect.promise(async () => { await gate; sessionFailures++ }).pipe(Effect.andThen(Effect.fail(new Error("offline"))))
            }
            const old = signal ? mode === "early finish old busy" || renewed || (replacement && !stale)
              : (reads === 2 && mode === "early finish old peer") || (stale && replacing)
            return get(input).pipe(Effect.map(info => old
              ? { ...info, time: { ...info.time, busy: DateTime.makeUnsafe(since) } } : info),
              Effect.tap(() => signal ? Effect.promise(() => gate) : Effect.void))
          } })
          let completion: Promise<void>
          if (queued) {
            // The finish sees the old wait while the earlier renewal is
            // queued behind its owner scan under the project lock.
            const verify = h.ctx.session.get
            let finish!: Promise<void>
            Object.assign(h.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
              Object.assign(h.ctx.session, { get: verify })
              return verify(input).pipe(Effect.tap(() => Effect.sync(() => {
                delayOwnerScan(h)
                finish = peer.handleSessionIdle(sid, 0)
              })))
            } })
            completion = idle(true)
            await waitUntil(() => reads >= 2)
            await finish
            assert.ok(doc().autonomy.backgroundAt > backgroundAt)
          } else completion = idle(false)
          let last: Promise<void> | undefined
          try {
            await waitUntil(() => reads > 0, 600)
            if (renewed) await idle(true)
            if (replacement) {
              const replace = async () => {
                onGoal = undefined
                await idle(false)
                replacing = true
                release()
                await completion
                replacing = false
                assert.ok(doc().pendingInstruction)
              }
              if (mode.endsWith("context")) {
                const { context } = h.ctx.session
                Object.assign(h.ctx.session, { context: (i: Parameters<typeof context>[0]) => {
                  Object.assign(h.ctx.session, { context })
                  return Effect.promise(replace).pipe(Effect.andThen(context(i)))
                } })
              } else onGoal = replace
            }
            if (afterRenewal) onGoal = async () => {
              onGoal = undefined
              assert.ok(doc().autonomy.backgroundAt > backgroundAt)
              delayOwnerScan(h)
              last = peer.handleSessionIdle(sid, 0)
            }
            if (child) {
              const result = await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sid)
              assert.equal(result.waitingForChildren, true)
              if (!cleared && !lateRenewal) await h.callRpc("control", { missionID: child.id, action: "pause", graceful: true })
            }
            visible = true
            await waitUntil(() => !doc().pendingInstruction, 600)
            await last
            await nextTurn()
            assert.ok(tied ? doc().autonomy.since === since : doc().autonomy.since > since)
            assert.ok(reads > 1)
            if ((!replacement || stale) && !afterRenewal) {
              assert.ok(renewed || queued ? doc().autonomy.backgroundAt > backgroundAt : doc().autonomy.backgroundAt === backgroundAt)
              assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
            }
            if (afterRenewal) assert.ok(last)
            if (mode === "early finish offline") Object.assign(h.ctx.session, { context: () => Effect.fail(new Error("offline")) })
            if (mode === "early finish repeated") await idle(false)
            if (mode.startsWith("early finish storage")) target = missionDocKey(store.projectToken, m.id)
            if (mode.startsWith("early finish clear")) {
              const { set } = h.ctx.storage
              Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
                const next = args[1] as any
                if (next.id !== m.id || next.autonomy.backgroundAt !== undefined || !doc().autonomy.backgroundAt
                  || ++clears > (mode.endsWith("twice") ? 2 : 1)) return set(...args)
                const refused = Effect.fail(new Error("lost write"))
                return mode.endsWith("lost reply") ? set(...args).pipe(Effect.andThen(refused)) : refused
              } })
            }
            if (mode.includes("nested Goal")) onGoal = async () => {
              onGoal = undefined
              await peer.handleSessionIdle(sid, Number(mode.endsWith("work")))
              nested = true
            }
            if (mode === "early finish renewed checking" || staleRenewal || lateRenewal) {
              const verify = h.ctx.session.get
              let checking = false, resume!: () => void
              const hold = new Promise<void>(resolve => { resume = resolve })
              Object.assign(h.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
                Object.assign(h.ctx.session, { get: verify })
                checking = true
                return Effect.promise(() => hold).pipe(Effect.andThen(verify(input)), Effect.map(info => staleRenewal
                  ? { ...info, time: { ...info.time, busy: DateTime.makeUnsafe(since) } } : info))
              } })
              const renewal = peer.handleSessionIdle(sid, 1)
              try {
                await waitUntil(() => checking)
                if (lateRenewal) {
                  const original = session.time
                  if (mode.endsWith("stale end")) session.time = { busy: DateTime.makeUnsafe(Number(since)) }
                  await idle(false)
                  session.time = original
                  assert.equal(!!doc().autonomy.backgroundAt, mode.endsWith("stale end"))
                }
                release()
                await completion
                await nextTurn()
                assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
              } finally { resume() }
              await renewal
            }
            if (cleared) {
              await idle(false)
              assert.equal(doc().autonomy.backgroundAt, undefined)
              if (mode.endsWith("while busy")) session.time = { busy: session.time!.busy }
            }
            if (mode === "early finish renewed" || tied) await idle(true)
          } finally { release() }
          await completion
          await nextTurn()
          if (paused || changed || exhausted) {
            assert.equal(sessionFailures, 3)
            if (paused) await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
            if (changed) session.time = { busy: DateTime.makeUnsafe(++now) }
            await delay(700)
            assert.deepEqual([doc().status, doc().autonomy.turns, h.prompts.length, sessionFailures],
              [paused ? "paused" : "running", 0, 1, exhausted ? 5 : 3])
            if (!paused) assert.equal(doc().autonomy.backgroundAt, backgroundAt)
            return
          }
          if (mode.includes("storage replaced")) {
            assert.ok(failures >= 2)
            session.time = { busy: DateTime.makeUnsafe(mode.endsWith("before observation") ? created : ++now) }
            await delay(550)
            assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [backgroundAt, 0, 1])
            return
          }
          if (mode.endsWith("nested Goal")) await waitUntil(() => nested && h.prompts.length === 2, 650)
          if (mode.endsWith("nested Goal work")) {
            await waitUntil(() => nested)
            await nextTurn()
            assert.deepEqual([!!doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [true, 0, 1])
            await idle(false)
          }
          if (mode.startsWith("early finish clear")) {
            assert.ok(clears)
            await waitUntil(() => h.prompts.length === 2, 850)
            await nextTurn()
          }
          if (cleared || lateRenewal) {
            await h.callRpc("control", { missionID: child.id, action: "pause", graceful: true })
            await nextTurn()
          }
          if (mode.endsWith("outage")) {
            if (mode.endsWith("session outage")) assert.equal(sessionFailures, 3)
            else assert.ok(failures >= 2)
            await waitUntil(() => h.prompts.length === 2, 850)
          }
          if (mode.startsWith("early finish renewed") || mode === "early finish old busy" || stale || mode.endsWith("stale end")) {
            assert.ok(doc().autonomy.backgroundAt)
            assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
            await idle(false)
          }
          assert.deepEqual([doc().status, doc().runs[0].id, doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length],
            ["running", receipt.runID, undefined, 1, 2])
          assert.deepEqual(ids, [receipt.messageID, receipt.messageID])
          assert.equal(h.prompts.filter(row => row.text === receipt.text).length, 1)
          return
        }
        if (mode === "early failed release") {
          target = missionDocKey(store.projectToken, m.id)
          await h.callRpc("control", { missionID: root.id, action: "resume" })
          assert.equal(failures, 2)
          assert.deepEqual(doc().pendingInstruction, receipt)
          await h.callRpc("control", { missionID: root.id, action: "resume" })
          assert.deepEqual(ids, [receipt.messageID, receipt.messageID])
        } else if (mode === "early release") await h.callRpc("control", { missionID: root.id, action: "resume" })
        else await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        await delay(30)
        visible = true
      }
      await waitUntil(() => !doc().pendingInstruction || doc().status === "paused", 600)
      await nextTurn()
      const advance = early || mode === "prior delivery" || finished || replaced || otherWork
      assert.deepEqual(ids, [receipt.messageID, receipt.messageID])
      assert.deepEqual([doc().status, !!doc().pendingInstruction, doc().autonomy.turns, h.prompts.length],
        [foreign ? "paused" : "running", foreign, Number(advance), 1 + Number(advance)])
      if (background) {
        const waiting = !priorBusy && !foreign && !advance && !undated
        assert.equal(!!doc().autonomy.backgroundAt, waiting)
        if (waiting) {
          await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
          assert.deepEqual([doc().autonomy.turns, doc().autonomy.backgroundAt, h.prompts.length], [1, undefined, 2])
        }
      }
    } finally { await h.dispose() }
  })
}
