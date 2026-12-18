import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn, setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { childInterrupts } from "./runtime-locks"
import { missionDocKey } from "./schema"
import { createMockPluginHarness, suspendCalendar, tickArgs, waitUntil, type MockHarness } from "./test-harness"
import { brief, schedules, holdOpening, runtimeFor } from "./test-opening-control"

for (const closing of ["sender", "sender after startup", "peer", "sender after retry", "sender after two retries",
  "confirmation write", "confirmation write with child",
  "peer read failure", "sender after peer read failure", "sender at deadline"]) {
  it(`the surviving Location confirms the same delayed opening (closing: ${closing})`, async () => {
    let now = Date.now()
    const options = { autonomous: true, now: () => ++now }
    let target = "", failedReads = 0
    const h = await createMockPluginHarness({ ...options, skipStartupReconcile: true,
      failStorageGet: key => key === target && failedReads++ < 2 })
    let peer: MockHarness | undefined
    let writing = false, release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const m = await h.callRpc("create", { ...brief, parentID: root.id, schedules })
      const child = closing.endsWith("with child") && await h.callRpc("create", { ...brief, parentID: m.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt: "Child", trigger: { type: "at", at: "in 1 minute" } }] })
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
      if (child) {
        const one = child.schedules[0].automationID, args = tickArgs(h, one)
        now += 60_000
        h.automations.delete(one)
        assert.equal((await h.callTool("codenomad_mission_tick", args, child.sessionID, one)).reason, "calendar-suspended")
      }
      let visible = false, checks = 0, unavailable = 0, attempts = 0
      const context = () => Effect.succeed(visible ? [{ type: "user", id: saved.messageID }] : [])
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => {
          attempts++
          return prompt(i).pipe(Effect.andThen(Effect.fail(new Error("lost"))))
        },
        context,
      })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      assert.equal(h.prompts.length, 1)
      h.sessions.get(m.sessionID)!.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
      if (closing === "sender") await h.dispose()
      const failPeer = closing.endsWith("read failure")
      let armed = false, errors = 0
      peer = await createMockPluginHarness({ ...options, sessions: h.sessions, storageData: h.storageData, skipStartupReconcile: failPeer,
        failStorageGet: key => armed && key.endsWith(`/${m.id}`) && errors++ < 2 })
      const peerPrompt = peer.ctx.session.prompt
      Object.assign(peer.ctx.session, {
        context: () => { checks++; return context() },
        prompt: (i: Parameters<typeof prompt>[0]) => { if (i.sessionID === m.sessionID) attempts++; return peerPrompt(i) },
      })
      if (failPeer) {
        // Arm after the startup inventory and before its deferred receipt check.
        await runtimeFor(peer, m).reconcileStartup({ missionIDs: [m.id] })
        armed = true
        await waitUntil(() => errors === 2, 150)
        assert.equal(checks, 0)
        if (closing.startsWith("sender")) await h.dispose()
      } else await waitUntil(() => checks > 0)
      await nextTurn()
      assert.ok(doc().pendingInstruction)
      if (closing === "sender at deadline") {
        target = missionDocKey(store.projectToken, m.id)
        await waitUntil(() => failedReads === 2, 600)
        await nextTurn()
        await h.dispose()
      }
      if (closing.endsWith("retry") || closing.endsWith("retries")) {
        const failures = closing.endsWith("retry") ? 1 : 2
        Object.assign(h.ctx.session, { context: () => { unavailable++; return Effect.fail(new Error("offline")) } })
        await waitUntil(() => unavailable === failures, 600)
        await nextTurn()
        await h.dispose()
      }
      if (closing === "sender after startup") await h.dispose()
      if (closing === "peer") await peer.dispose()
      if (closing.startsWith("confirmation write")) {
        const { set } = h.ctx.storage
        Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
          if (!args[0].endsWith(`/${m.id}`) || (args[1] as any).pendingInstruction) return set(...args)
          writing = true
          return Effect.promise(() => gate).pipe(Effect.andThen(set(...args)))
        } })
        const deferred = child && (await store.get(child.id))!.deferredTicks![0]!
        visible = true
        await waitUntil(() => writing, 600)
        await h.dispose()
        release()
        await waitUntil(() => !doc().pendingInstruction, 600)
        assert.equal(doc().runs[0].id, runID)
        if (child) {
          await waitUntil(() => peer!.prompts.length > 0, 600)
          await nextTurn()
          const launched = (await store.get(child.id))!
          assert.deepEqual([launched.launches, launched.runs[0]?.id, launched.deferredTicks], [1, deferred.runID, undefined])
          assert.deepEqual(peer.prompts.map(row => row.sessionID), [child.sessionID])
          assert.equal(attempts, 1)
          assert.equal(h.prompts.length, 1)
          return
        }
      }
      visible = true
      await waitUntil(() => doc().autonomy.turns === 1, 600)
      await nextTurn()
      assert.deepEqual([doc().runs[0].id, doc().pendingInstruction, doc().autonomy.turns], [runID, undefined, 1])
      const prompts = [...h.prompts, ...peer.prompts]
      assert.equal(attempts, 1)
      assert.equal(prompts.filter(p => p.text === saved.text).length, 1)
      assert.equal(prompts.length, 2)
    } finally { release(); await peer?.dispose(); await h.dispose() }
  })
}

for (const mode of ["handoff", "handoff after close", "handoff during retry", "handoff during send", "refused",
  "refused with idle", "refused settlement", "late proof"]) {
  it(`a reload shares the publication window and the refusal decision (${mode})`, async () => {
    let now = Date.now(), entered = false, checks = 0, visible = false
    const options = { autonomous: true, now: () => ++now }
    const first = await createMockPluginHarness({ ...options, skipStartupReconcile: true,
      failPrompt: () => { entered = true; return "hang" } })
    const m = await first.callRpc("create", { ...brief, schedules })
    const id = m.schedules[0].automationID, sid = m.sessionID
    const tick = first.callTool("codenomad_mission_tick", tickArgs(first, id), sid, id)
    try { await waitUntil(() => entered) } finally { await first.dispose() }
    const { runID } = await tick
    const { store } = runtimeFor(first, m)
    const doc = () => first.storageData.get(missionDocKey(store.projectToken, m.id)) as any
    const saved = doc().pendingInstruction
    assert.equal(saved.runID, runID)
    let armed = false, faults = 0
    const reload = () => createMockPluginHarness({ ...options, sessions: first.sessions, storageData: first.storageData,
      failStorageGet: key => armed && key.endsWith(`/${m.id}`) && faults++ < 2 })
    const a = await reload()
    let b: MockHarness | undefined
    try {
      const handoff = mode.startsWith("handoff"), rejected = mode.startsWith("refused")
      const duringSend = mode === "handoff during send"
      const attempts: Array<string | undefined> = []
      const bind = (h: MockHarness) => {
        const { prompt } = h.ctx.session
        Object.assign(h.ctx.session, {
          prompt: (i: Parameters<typeof prompt>[0]) => {
            attempts.push(i.id)
            const fail = Effect.fail(new Error("no reply"))
            if (duringSend) return prompt(i).pipe(Effect.andThen(Effect.never))
            return rejected ? fail : prompt(i).pipe(Effect.andThen(fail))
          },
          context: () => {
            checks++
            if (duringSend && checks === 1) return Effect.fail(new Error("offline"))
            if (mode === "refused settlement" && checks === 4) armed = true
            if (mode === "handoff during retry" && h === a) {
              if (checks === 1) return Effect.fail(new Error("offline"))
              if (checks >= 3) return Effect.never
            }
            if (checks === 3 && !handoff) return Effect.fail(new Error("offline"))
            return Effect.succeed(visible ? [{ type: "user", id: saved.messageID }] : [])
          },
        })
      }
      bind(a)
      await waitUntil(() => duringSend ? a.prompts.length === 1 : checks >= 3)
      if (!rejected || mode.endsWith("idle")) a.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
      if (handoff) {
        if (mode === "handoff after close") await a.dispose()
        b = await reload()
        bind(b)
        await delay(20)
        if (mode === "handoff" || mode === "handoff during retry" || duringSend) await a.dispose()
        await delay(30)
        if (mode === "handoff during retry" || duringSend) {
          assert.equal(a.prompts.length, 1)
          assert.deepEqual([doc().status, doc().runs[0].status, !!doc().pendingInstruction], ["running", "running", true])
        }
      }
      if (mode.endsWith("idle")) await Effect.runPromise(a.idleHooks[0]!({ sessionID: sid, background: [] }))
      visible = !rejected
      await waitUntil(() => doc().status !== "running" || doc().autonomy.turns === 1 || attempts.length > 1, 600)
      await nextTurn()
      assert.deepEqual(attempts, [saved.messageID])
      assert.equal(doc().runs[0].id, runID)
      if (mode === "refused" || mode === "refused settlement") {
        if (mode === "refused settlement") assert.ok(faults >= 2)
        assert.deepEqual([doc().status, doc().runs[0].status, doc().pendingInstruction, a.automations.size], ["idle", "failed", undefined, 1])
      } else if (rejected) {
        assert.deepEqual([doc().status, doc().runs[0].status, doc().pendingInstruction, a.automations.size], ["paused", "running", saved, 0])
      } else {
        const prompts = [...a.prompts, ...b?.prompts ?? []]
        assert.deepEqual([doc().status, doc().pendingInstruction, doc().autonomy.turns], ["running", undefined, 1])
        assert.equal(prompts.filter(p => p.text === saved.text).length, 1)
        assert.equal(prompts.length, 2)
      }
    } finally { await b?.dispose(); await a.dispose() }
  })
}

it("an asynchronous queued opening retains dispatch across a delayed user interruption", async () => {
  let now = Date.now(), entered = false, reserved = false, release!: () => void
  const gate = new Promise<void>(resolve => { release = resolve })
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
  try {
    const other = await h.callRpc("create", brief)
    const root = await h.callRpc("create", { ...brief, schedules })
    const m = await h.callRpc("create", { ...brief, parentID: root.id, schedules })
    const { store } = runtimeFor(h, m)
    const doc = () => h.storageData.get(missionDocKey(store.projectToken, m.id)) as any
    const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: root.id, scheduleEnabled })
    const { prompt, get } = h.ctx.session
    const opening = holdOpening(h)
    const id = m.schedules[0].automationID
    const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID, id)
    try {
      await opening.waiting
      await edit(false)
    } finally { opening.release() }
    await tick
    const saved = doc().pendingInstruction
    const busy = DateTime.makeUnsafe(++now)
    Object.assign(h.ctx.session, {
      get: (i: Parameters<typeof get>[0]) => i.sessionID === other.sessionID
        ? Effect.promise(async () => { entered = true; await gate }).pipe(Effect.andThen(get(i))) : get(i),
      prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.tap(() => Effect.promise(async () => {
        await h.emitUserInterrupt(m.sessionID)
        await waitUntil(() => [...childInterrupts].some(event => event.sessionID === m.sessionID))
        reserved = true
      }))),
    })
    await h.emitSessionEvent("session.execution.failed", { sessionID: other.sessionID, error: { status: 429 } })
    await waitUntil(() => entered)
    await edit(true)
    await waitUntil(() => reserved)
    await nextTurn()
    assert.equal(doc().status, "running")
    release()
    await waitUntil(() => doc().status === "paused" && ![...childInterrupts].some(event => event.sessionID === m.sessionID))
    assert.deepEqual(doc().pendingInstruction, saved)
    h.sessions.get(m.sessionID)!.time = { busy, idle: DateTime.makeUnsafe(++now) }
    Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: saved.messageID }]) })
    await h.callRpc("control", { missionID: m.id, action: "resume" })
    await nextTurn()
    assert.deepEqual([doc().pendingInstruction, doc().autonomy.turns, h.prompts.filter(p => p.sessionID === m.sessionID).length],
      [undefined, 0, 1])
  } finally { release(); await h.dispose() }
})

it("a failed settlement read still pauses a released opening without retrying the send", async () => {
  let target = "", reads = 0, faults = 0, attempts = 0
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
    failStorageGet: key => key === target && faults++ < 2 })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const m = await h.callRpc("create", { ...brief, parentID: root.id, schedules })
    const { store } = runtimeFor(h, m)
    const key = missionDocKey(store.projectToken, m.id)
    const doc = () => h.storageData.get(key) as any
    const opening = holdOpening(h)
    const id = m.schedules[0].automationID
    const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID, id)
    try {
      await opening.waiting
      await suspendCalendar(h, root.id)
    } finally { opening.release() }
    await tick
    const receipt = doc().pendingInstruction
    assert.ok(receipt)
    Object.assign(h.ctx.session, {
      prompt: () => { attempts++; return Effect.fail(new Error("refused")) },
      context: () => { if (++reads === 4) target = key; return Effect.succeed([]) },
    })
    await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
    await waitUntil(() => faults >= 2, 600)
    await waitUntil(() => doc().status === "paused", 600)
    await nextTurn()
    assert.deepEqual([doc().runs[0].status, doc().pendingInstruction, attempts], ["running", receipt, 1])
    assert.equal([...h.automations.values()].some(a => a.sessionID === m.sessionID), false)
  } finally { await h.dispose() }
})

it("a waiting peer retains the acknowledgement across unload and failed confirmation reads", async () => {
  let now = Date.now(), failures = 0, release!: () => void
  const gate = new Promise<void>(resolve => { release = resolve })
  const options = { autonomous: true, now: () => ++now }
  const a = await createMockPluginHarness({ ...options, skipStartupReconcile: true })
  let peer: MockHarness | undefined
  try {
    const root = await a.callRpc("create", { ...brief, schedules })
    const m = await a.callRpc("create", { ...brief, parentID: root.id, schedules })
    const key = missionDocKey(runtimeFor(a, m).store.projectToken, m.id)
    const doc = () => a.storageData.get(key) as any
    const edit = (scheduleEnabled: boolean) => a.callRpc("update", { missionID: root.id, scheduleEnabled })
    const { prompt } = a.ctx.session
    const opening = holdOpening(a)
    const id = m.schedules[0].automationID
    const tick = a.callTool("codenomad_mission_tick", tickArgs(a, id), m.sessionID, id)
    try {
      await opening.waiting
      await edit(false)
    } finally { opening.release() }
    const { runID } = await tick
    const saved = doc().pendingInstruction
    assert.equal(saved.runID, runID)
    const attempts: Array<string | undefined> = []
    const { get } = a.ctx.storage
    Object.assign(a.ctx.storage, { get: (k: string) => {
      if (k !== key || !a.prompts.length || failures >= 2) return get(k)
      failures++
      return Effect.promise(() => gate).pipe(Effect.andThen(Effect.fail(new Error("offline"))))
    } })
    Object.assign(a.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
      attempts.push(i.id)
      return prompt(i).pipe(Effect.tap(() => Effect.promise(async () => {
        const b = peer = await createMockPluginHarness({ ...options, sessions: a.sessions, storageData: a.storageData })
        const send = b.ctx.session.prompt
        Object.assign(b.ctx.session, { context: () => Effect.succeed([]), prompt: (input: Parameters<typeof prompt>[0]) => {
          attempts.push(input.id)
          return send(input)
        } })
        await nextTurn()
        await nextTurn()
      })))
    } })
    const old = DateTime.makeUnsafe(++now)
    await edit(true)
    await waitUntil(() => failures === 1)
    assert.equal(a.prompts.length, 1)
    assert.deepEqual(doc().pendingInstruction, saved)
    a.sessions.get(m.sessionID)!.time = { busy: old, idle: DateTime.makeUnsafe(++now) }
    await a.dispose()
    release()
    await waitUntil(() => failures === 2 && !doc().pendingInstruction, 600)
    await nextTurn()
    assert.deepEqual(attempts, [saved.messageID])
    assert.deepEqual([doc().status, doc().runs[0].id, doc().autonomy.turns, peer!.prompts.length], ["running", runID, 0, 0])
  } finally { release(); await peer?.dispose(); await a.dispose() }
})

for (const interrupt of [false, true]) {
  it(`persists an acknowledged opening across unload during confirmation (interrupt: ${interrupt})`, async () => {
    let now = Date.now(), entered = false, release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    const options = { autonomous: true, skipStartupReconcile: true, now: () => ++now }
    const a = await createMockPluginHarness(options)
    let peer: MockHarness | undefined
    try {
      const root = await a.callRpc("create", { ...brief, schedules })
      const m = await a.callRpc("create", { ...brief, parentID: root.id, schedules })
      const { store } = runtimeFor(a, m)
      const key = missionDocKey(store.projectToken, m.id)
      const doc = () => a.storageData.get(key) as any
      const edit = (scheduleEnabled: boolean) => a.callRpc("update", { missionID: root.id, scheduleEnabled })
      const { prompt } = a.ctx.session
      const opening = holdOpening(a)
      const id = m.schedules[0].automationID
      const tick = a.callTool("codenomad_mission_tick", tickArgs(a, id), m.sessionID, id)
      try {
        await opening.waiting
        await edit(false)
      } finally { opening.release() }
      const { runID } = await tick
      const saved = doc().pendingInstruction
      assert.equal(saved.runID, runID)
      const b = peer = await createMockPluginHarness({ ...options, sessions: a.sessions, storageData: a.storageData })
      const attempts: Array<string | undefined> = []
      const { get } = a.ctx.storage
      Object.assign(a.ctx.storage, { get: (k: string) => {
        if (k !== key || !a.prompts.length || entered) return get(k)
        entered = true
        return Effect.promise(() => gate).pipe(Effect.andThen(get(k)))
      } })
      for (const [h, send] of [[a, prompt], [b, b.ctx.session.prompt]] as const) {
        Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
          attempts.push(i.id)
          return send(i)
        } })
      }
      const old = DateTime.makeUnsafe(++now)
      await edit(true)
      await waitUntil(() => entered)
      assert.equal(a.prompts.length, 1)
      if (interrupt) {
        await b.emitUserInterrupt(m.sessionID)
        await waitUntil(() => [...childInterrupts].some(event => event.sessionID === m.sessionID))
      }
      await a.dispose()
      release()
      await store.get(m.id)
      await nextTurn()
      if (interrupt) {
        await waitUntil(() => doc().status === "paused", 600)
        assert.deepEqual([doc().autonomy.phase, doc().pendingInstruction], ["interrupted", saved])
      }
      b.sessions.get(m.sessionID)!.time = { busy: old, idle: DateTime.makeUnsafe(++now) }
      await runtimeFor(b, m).reconcileStartup({ missionIDs: [m.id] })
      await nextTurn()
      await nextTurn()
      assert.deepEqual(attempts, [saved.messageID])
      assert.deepEqual([doc().status, doc().runs[0].id, !!doc().pendingInstruction, doc().autonomy.turns],
        [interrupt ? "paused" : "running", runID, interrupt, 0])
      assert.equal(b.prompts.length, 0)
    } finally { release(); await peer?.dispose(); await a.dispose() }
  })
}

for (const retry of ["release", "late proof", "acknowledged", "scheduled proof", "acknowledged interrupt", "acknowledged pause",
  "acknowledged calendar", "acknowledged calendar reload", "acknowledged calendar quota", "acknowledged calendar old quota",
  "acknowledged calendar release quota"]) {
  it(`a failed boundary write preserves a single opening until confirmation (${retry})`, async () => {
    let now = Date.now(), failures = 0, target = "", visible = false
    let onGoal: (() => Promise<void>) | undefined
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now,
      beforeGoalRead: retry.endsWith("release quota") ? async () => { const once = onGoal; onGoal = undefined; await once?.() } : undefined,
      failStorageGet: key => key === target && failures++ < 2 })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const m = await h.callRpc("create", { ...brief, parentID: root.id, schedules })
      const { store } = runtimeFor(h, m)
      const key = missionDocKey(store.projectToken, m.id)
      const doc = () => h.storageData.get(key) as any
      const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: root.id, scheduleEnabled })
      const { prompt } = h.ctx.session
      const opening = holdOpening(h)
      const id = m.schedules[0].automationID
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID, id)
      try {
        await opening.waiting
        await edit(false)
      } finally { opening.release() }
      const { runID } = await tick
      const saved = doc().pendingInstruction
      const busy = DateTime.makeUnsafe(++now)
      const attempts: Array<string | undefined> = []
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => {
          attempts.push(i.id)
          return prompt(i).pipe(Effect.tap(() => Effect.sync(() => {
            if (retry !== "scheduled proof") target = key
          })), Effect.andThen(retry.startsWith("acknowledged") ? Effect.void : Effect.fail(new Error("lost"))))
        },
        context: () => {
          if (visible && retry === "scheduled proof" && !failures) target = key
          return Effect.succeed(visible ? [{ type: "user", id: saved.messageID }] : [])
        },
      })
      await edit(true)
      if (retry === "scheduled proof") {
        await waitUntil(() => attempts.length > 0)
        await delay(30)
        visible = true
      }
      await waitUntil(() => failures >= 2)
      target = ""
      assert.deepEqual(doc().pendingInstruction, saved)
      h.sessions.get(m.sessionID)!.time = { busy, idle: DateTime.makeUnsafe(++now) }
      const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
      if (retry.startsWith("acknowledged calendar")) {
        await edit(false)
        await delay(250)
        assert.deepEqual([doc().status, doc().pendingInstruction, h.prompts.length], ["running", saved, 1])
        if (retry.endsWith("quota")) {
          const old = retry.endsWith("old quota")
          const session = h.sessions.get(m.sessionID)!
          assert.equal(doc().acknowledgedOpeningID, saved.messageID)
          assert.ok(DateTime.toEpochMillis(busy) < doc().autonomy.openingSince)
          session.time = { busy: old ? busy : DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
          session.outcome = "failed"
          const { context } = h.ctx.session
          Object.assign(h.ctx.session, { context: () => Effect.fail(new Error("offline")) })
          let deadline: number | undefined, observed = false
          const quota = async () => {
            await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 429, message: "Quota" } })
            await nextTurn()
            await nextTurn()
            deadline = doc().autonomy.retryAt
            observed = true
            Object.assign(h.ctx.session, { context })
          }
          if (retry.endsWith("release quota")) onGoal = quota
          else await quota()
          await edit(true)
          await waitUntil(() => observed && !doc().pendingInstruction, 600)
          await nextTurn()
          assert.deepEqual([doc().status, doc().runs[0].id, doc().runs[0].status, doc().autonomy.phase, doc().autonomy.attempts],
            ["running", runID, "running", old ? "working" : "quota", old ? 0 : 1])
          if (old) assert.equal(deadline, undefined)
          else assert.ok(deadline && deadline > now + 59_000)
          assert.deepEqual([doc().autonomy.retryAt, doc().autonomy.turns, attempts, h.prompts.length], [deadline, 0, [saved.messageID], 1])
          return
        }
        if (retry.endsWith("reload")) {
          await h.dispose()
          const peer = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now,
            storageData: h.storageData, sessions: h.sessions })
          try {
            const send = peer.ctx.session.prompt
            Object.assign(peer.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
              attempts.push(i.id)
              return send(i)
            } })
            await peer.callRpc("update", { missionID: root.id, scheduleEnabled: true })
            await waitUntil(() => !doc().pendingInstruction, 600)
            await nextTurn()
            assert.deepEqual(attempts, [saved.messageID])
            assert.deepEqual([doc().status, doc().runs[0].id, doc().autonomy.turns, peer.prompts.length], ["running", runID, 0, 0])
          } finally { await peer.dispose() }
          return
        }
        await edit(true)
        await waitUntil(() => !doc().pendingInstruction, 600)
      } else if (retry.startsWith("acknowledged ")) {
        if (retry.endsWith("interrupt")) await h.emitUserInterrupt(m.sessionID)
        else await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
        await waitUntil(() => doc().status === "paused" && ![...childInterrupts].some(event => event.sessionID === m.sessionID), 600)
        await delay(250)
        assert.deepEqual(doc().pendingInstruction, saved)
        await resume()
      }
      if (retry === "release" || retry === "acknowledged") await resume()
      assert.deepEqual(attempts, [saved.messageID])
      visible = !retry.startsWith("acknowledged")
      if (retry === "late proof") await resume()
      await waitUntil(() => !doc().pendingInstruction, 600)
      await nextTurn()
      assert.deepEqual([doc().status, doc().runs[0].id, doc().autonomy.turns, h.prompts.length], ["running", runID, 0, 1])
      h.sessions.get(m.sessionID)!.time = { busy: DateTime.makeUnsafe(++now) }
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: m.sessionID, background: [] }))
      assert.deepEqual([doc().autonomy.turns, h.prompts.length], [1, 2])
    } finally { await h.dispose() }
  })
}
