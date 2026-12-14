import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { withMissionLifecycleLock } from "./runtime-locks"
import { createMockPluginHarness, harnessStore, suspendCalendar, tickArgs, waitUntil, type MockHarness, type MockHarnessOptions } from "./test-harness"

const brief = { title: "Review", objective: "Verify" }
const conflict = { data: { code: "conflict" } }
const calendarRule = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }
const schedules = [calendarRule]

const setup = async (options?: MockHarnessOptions) => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, ...options })
  const create = (parentID?: string) => h.callRpc("create", { title: "Test", objective: "Verify", parentID })
  const read = async (id: string) => (await h.callRpc("document", { missionID: id })).mission
  return { h, create, read }
}

function holdOpening(h: MockHarness) {
  let entered!: () => void, release!: () => void
  let attempts = 0
  const waiting = new Promise<void>(resolve => { entered = resolve })
  const hold = new Promise<void>(resolve => { release = resolve })
  const prompt = h.ctx.session.prompt
  Object.assign(h.ctx.session, {
    prompt: (i: Parameters<typeof prompt>[0]) => Effect.promise(() => { attempts++; entered(); return hold }).pipe(Effect.andThen(prompt(i))),
  })
  return { waiting, release, get attempts() { return attempts } }
}

function runtimeFor(h: MockHarness, root: { projectID: string; projectCanonical: string }) {
  return new MissionRuntimeV3(h.ctx, harnessStore(h, root))
}

for (const descendantFail of [false, true]) for (const parentKind of ["autonomous", "native"] as const) {
  it(`inventory-resolve: report(blocked) reports notifiedParent and isolates descendant pause failure (fail: ${descendantFail}, parent: ${parentKind})`, async () => {
    const { h, create, read } = await setup()
    try {
      if (parentKind === "native") h.sessions.set("ses_native_parent", { id: "ses_native_parent", title: "Parent", projectID: "prj_demo" })
      const p = parentKind === "native"
        ? await h.callRpc("create", { title: "Parent", objective: "Check", sessionID: "ses_native_parent" })
        : await create()
      const c = await create(p.id)
      const leaf = await create(c.id)
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID)
      assert.equal(wait.waitingForChildren, true)
      if (descendantFail) {
        const { interrupt } = h.ctx.session
        Object.assign(h.ctx.session, {
          interrupt: (i: Parameters<typeof interrupt>[0]) => i.sessionID === leaf.sessionID
            ? Effect.fail(new Error("interrupt failed")) : interrupt(i),
        })
      }
      const res = await h.callTool("mission_report", { outcome: "blocked", summary: "Need access" }, c.sessionID)
      assert.equal(res.notifiedParent, true)
      const childDoc = await read(c.id)
      assert.deepEqual([childDoc.status, childDoc.autonomy.phase], ["paused", "blocked"])
      const parentDoc = await read(p.id)
      assert.equal(parentDoc.nodes[0].status, "blocked")
      if (parentKind === "autonomous") {
        assert.deepEqual([parentDoc.autonomy.phase, parentDoc.autonomy.turns], ["working", 1])
        assert.equal(h.prompts.filter(row => row.sessionID === p.sessionID).length, 2)
      } else {
        assert.equal(h.commands.filter(cmd => cmd.sessionID === p.sessionID && cmd.text === "resume").length, 1)
      }
      assert.equal((await read(leaf.id)).status, descendantFail ? "running" : "paused")
    } finally { await h.dispose() }
  })
}

for (const source of ["report", "interrupt"] as const) {
  it(`inventory-resolve: autonomous pause cascade never re-pauses a concurrently resumed Mission (${source})`, async () => {
    const { h, create, read } = await setup()
    try {
      const p = await create()
      const leaf = await create(p.id)
      const { interrupt } = h.ctx.session
      const { set } = h.ctx.storage
      const pKey = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
      let resumed: Promise<unknown> | undefined
      Object.assign(h.ctx.storage, {
        set: (key: string, value: Parameters<typeof set>[1]) => set(key, value).pipe(Effect.tap(() => Effect.sync(() => {
          const cur = value as any
          if (!resumed && key === pKey && cur?.status === "paused"
            && cur.autonomy?.phase === (source === "report" ? "blocked" : "interrupted")) {
            // Queue user resume as soon as pause commits, racing the descendant pause cascade.
            resumed = h.callRpc("control", { missionID: p.id, action: "resume" })
          }
        }))),
      })
      let leafInterrupts = 0
      Object.assign(h.ctx.session, {
        interrupt: (i: Parameters<typeof interrupt>[0]) => {
          if (i.sessionID === leaf.sessionID) leafInterrupts++
          return interrupt(i)
        },
      })
      if (source === "report") {
        await h.callTool("mission_report", { outcome: "blocked", summary: "Need access" }, p.sessionID)
      } else {
        await h.emitUserInterrupt(p.sessionID)
        await waitUntil(() => !!resumed, 600)
      }
      assert.ok(resumed)
      await resumed
      await setImmediate()
      assert.equal((await read(p.id)).status, "running")
      assert.equal((await read(leaf.id)).status, "running")
      assert.equal(leafInterrupts, 0)
    } finally { await h.dispose() }
  })
}

for (const ruleKind of ["every", "future at"] as const) {
  it(`inventory-resolve: waitForChildren reopens a failed child link inline for ${ruleKind} without a spurious turn`, async () => {
    const now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const p = await h.callRpc("create", { title: "Parent", objective: "Check" })
      const trigger = ruleKind === "every"
        ? { type: "every", every: "1 hour" }
        : { type: "at", at: new Date(now + 60_000).toISOString() }
      const c = await h.callRpc("create", { parentID: p.id, title: "Child", objective: "Check", start: false,
        schedules: [{ ...calendarRule, trigger }] })
      const pKey = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
      const raw = h.storageData.get(pKey) as any
      h.storageData.set(pKey, { ...raw, nodes: raw.nodes.map((n: any) => ({ ...n, status: "failed" })) })
      const promptsBefore = h.prompts.filter(row => row.sessionID === p.sessionID).length
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID)
      assert.equal(wait.waitingForChildren, true)
      const after = (await h.callRpc("document", { missionID: p.id })).mission
      assert.deepEqual([after.status, after.autonomy.phase, after.autonomy.turns, after.nodes[0].status],
        ["running", "children", 0, "ready"])
      assert.equal(h.prompts.filter(row => row.sessionID === p.sessionID).length, promptsBefore)
    } finally { await h.dispose() }
  })
}

for (const present of [true, false]) for (const mode of ["normal", "unload", "edit", "ready edit", "offline"]) {
  it(`inventory-resolve: deferred reopen check keeps waiting until confirmed (present: ${present}, ${mode})`, async () => {
    const now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const p = await h.callRpc("create", { title: "Parent", objective: "Check" })
      const c = await h.callRpc("create", { parentID: p.id, title: "Child", objective: "Check", start: false,
        schedules: [{ ...calendarRule, trigger: { type: "at", at: "in 1 minute" } }] })
      const pKey = [...h.storageData.keys()].find(k => k.endsWith(`/${p.id}`))!
      const cKey = [...h.storageData.keys()].find(k => k.endsWith(`/${c.id}`))!
      const rawP = h.storageData.get(pKey) as any
      const initial = mode === "ready edit" ? "ready" : "failed"
      h.storageData.set(pKey, { ...rawP, nodes: rawP.nodes.map((n: any) => ({ ...n, status: initial })) })
      const rawC = h.storageData.get(cKey) as any
      h.storageData.set(cKey, { ...rawC, schedules: rawC.schedules.map(({ oneShotDueAt: _, ...s }: any) => s) })
      if (!present) h.automations.delete(c.schedules[0].automationID)
      const api = h.ctx.experimental.automation
      const list = api.list
      let failedReads = 0
      if (mode === "offline") Object.assign(api, {
        list: () => { failedReads++; return Effect.fail(new Error("offline")) },
      })

      // The first observation precedes the optional edit under the child's lock.
      let enteredLock!: () => void, releaseLock!: () => void
      const lockEntered = new Promise<void>(resolve => { enteredLock = resolve })
      const lockHold = new Promise<void>(resolve => { releaseLock = resolve })
      const projectToken = cKey.split("/")[1]!
      const holding = withMissionLifecycleLock(projectToken, c.id, async () => {
        enteredLock()
        await lockHold
        if (mode.endsWith("edit")) await harnessStore(h, c).update(c.id, undefined, cur => ({ ...cur, notes: "Edited" }))
      })
      await lockEntered
      const promptsBefore = h.prompts.filter(row => row.sessionID === p.sessionID).length
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID)
      assert.equal(wait.waitingForChildren, true)
      // Another Location can observe the parent while this one waits for the child's lock.
      const peer = new MissionRuntimeV3(h.ctx, harnessStore(h, p), { now: () => now })
      try {
        assert.equal(await peer.autonomy.childChanged(p.id), false)
        const mid = (await h.callRpc("document", { missionID: p.id })).mission
        assert.deepEqual([mid.autonomy.phase, mid.autonomy.turns, mid.nodes[0].status], ["children", 0, initial])
        assert.equal(h.prompts.filter(row => row.sessionID === p.sessionID).length, promptsBefore)
        if (mode === "unload") await h.dispose()
      } finally { releaseLock() }

      await holding
      if (mode === "offline") {
        await waitUntil(() => failedReads >= 2, 600)
        await withMissionLifecycleLock(projectToken, p.id, async () => {
          const pending = h.storageData.get(pKey) as any
          assert.deepEqual([pending.autonomy.phase, pending.nodes[0].status], ["children", "failed"])
        })
        Object.assign(api, { list })
        await peer.autonomy.childChanged(p.id)
      }
      if (present) {
        await waitUntil(() => (h.storageData.get(pKey) as any)?.nodes?.[0]?.status === "ready", 600)
        const after = h.storageData.get(pKey) as any
        assert.deepEqual([after.autonomy.phase, after.autonomy.turns, after.nodes[0].status], ["children", 0, "ready"])
        assert.equal(h.prompts.filter(row => row.sessionID === p.sessionID).length, promptsBefore)
      } else {
        await waitUntil(() => (h.storageData.get(pKey) as any)?.autonomy?.turns === 1, 600)
        const after = h.storageData.get(pKey) as any
        assert.deepEqual([after.autonomy.phase, after.autonomy.turns, after.nodes[0].status], ["working", 1, "failed"])
        assert.equal(h.prompts.filter(row => row.sessionID === p.sessionID).length, promptsBefore + 1)
      }
    } finally { await h.dispose() }
  })
}

it("inventory-resolve: published absence releases a wait before the child lock drains", async () => {
  const { h, create, read } = await setup()
  try {
    const parent = await create()
    const child = await h.callRpc("create", { ...brief, parentID: parent.id, start: false,
      schedules: [{ ...calendarRule, trigger: { type: "at", at: "in 1 minute" } }] })
    const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, parent.sessionID)
    assert.equal(wait.waitingForChildren, true)
    const key = [...h.storageData.keys()].find(k => k.endsWith(`/${child.id}`))!
    const raw = h.storageData.get(key) as any
    // An inherited countdown must retain its ID even after confirmed absence.
    h.storageData.set(key, { ...raw, schedules: raw.schedules.map(({ oneShotDueAt: _, ...s }: any) => s) })
    const id = child.schedules[0].automationID
    assert.ok(h.automations.delete(id))
    await runtimeFor(h, child).reconcileStartup({ missionIDs: [child.id] })
    const after = await read(parent.id)
    assert.deepEqual([after.nodes[0].status, after.autonomy.phase, after.autonomy.turns], ["failed", "working", 1])
    assert.equal((await read(child.id)).schedules[0].automationID, id)
  } finally { await h.dispose() }
})

it("inventory-resolve: stale budget pause does not re-pause a resumed Mission", async () => {
  const { h, read } = await setup()
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check", tokenBudget: 100 })
    const child = await h.callRpc("create", { parentID: root.id, title: "Child", objective: "Check", tokenBudget: 10 })
    const childKey = [...h.storageData.keys()].find(k => k.endsWith(`/${child.id}`))!
    const rootKey = [...h.storageData.keys()].find(k => k.endsWith(`/${root.id}`))!
    const { set } = h.ctx.storage
    let resumed: Promise<unknown> | undefined
    Object.assign(h.ctx.storage, {
      set: (key: string, value: Parameters<typeof set>[1]) => set(key, value).pipe(Effect.tap(() => Effect.sync(() => {
        const cur = value as any
        // Once child's budget exhaustion commits, pause+resume child while charge is charging root.
        if (!resumed && key === childKey && cur?.status === "running" && cur.autonomy?.phase === "budget") {
          resumed = h.callRpc("control", { missionID: child.id, action: "pause" })
            .then(() => h.callRpc("control", { missionID: child.id, action: "resume" }))
        }
      }))),
    })
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: child.sessionID, system: [] }))
    await h.emitSessionEvent("session.step.ended", { sessionID: child.sessionID, cost: 0.1,
      tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
    await waitUntil(() => !!resumed && (h.storageData.get(rootKey) as any)?.autonomy?.tokens === 10, 600)
    await resumed
    await setImmediate()
    const after = await read(child.id)
    assert.deepEqual([after.status, after.autonomy.phase], ["running", "working"])
  } finally { await h.dispose() }
})

for (const mode of ["interrupt refused", "mixed goal refused", "succeeds"] as const) {
  it(`inventory-resolve: preserves an autonomous opening until pause succeeds (${mode})`, async () => {
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
    try {
      const mixed = mode === "mixed goal refused"
      if (mixed) h.sessions.set("ses_root", { id: "ses_root", title: "Root", projectID: "prj_demo" })
      const root = await h.callRpc("create", { ...brief, ...(mixed ? { sessionID: "ses_root" } : {}) })
      const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false })
      const { store } = runtimeFor(h, child)
      const opening = holdOpening(h)
      const launch = h.callRpc("control", { missionID: child.id, action: "start" })
      try {
        await opening.waiting
        const { command, interrupt } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => mixed && i.text === "pause" && i.sessionID === root.sessionID
            ? Effect.fail(new Error("pause refused")) : command(i),
          interrupt: (i: Parameters<typeof interrupt>[0]) => mode === "interrupt refused" && i.sessionID === child.sessionID
            ? Effect.fail(new Error("interrupt refused")) : interrupt(i),
        })
        const pause = h.callRpc("control", { missionID: root.id, action: "pause", graceful: mixed })
        if (mode === "succeeds") await pause
        else await assert.rejects(pause, conflict)
      } finally { opening.release() }
      await launch
      const after = (await store.get(child.id))!
      const prompts = () => h.prompts.filter(p => p.sessionID === child.sessionID)
      if (mode === "succeeds") {
        assert.equal(after.status, "paused")
        assert.ok(after.pendingInstruction)
        assert.equal(prompts().length, 0)
        await h.callRpc("control", { missionID: root.id, action: "resume" })
        const resumed = (await store.get(child.id))!
        assert.deepEqual([resumed.status, resumed.pendingInstruction, prompts().length], ["running", undefined, 1])
      } else {
        await waitUntil(() => prompts().length === 1)
        assert.deepEqual([after.status, after.pendingInstruction, prompts().length], ["running", undefined, 1])
      }
    } finally { await h.dispose() }
  })
}

for (const mode of ["already confirmed", "confirm lock", "release lock", "context unavailable"] as const) {
  it(`inventory-resolve: resume keeps an already-running autonomous parent with pendingInstruction intact (${mode})`, async () => {
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const promptText = "Review release notes"
      const child = await h.callRpc("create", { ...brief, parentID: root.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt: promptText }] })
      const grand = await h.callRpc("create", { ...brief, parentID: child.id, start: true })
      await h.callRpc("control", { missionID: grand.id, action: "pause" })
      const runtime = runtimeFor(h, child)
      const { store } = runtime
      const id = child.schedules[0].automationID
      const { prompt: send } = h.ctx.session
      let messageID: string | undefined
      let attempts = 0
      const delivered = mode === "already confirmed" || mode === "confirm lock"
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof send>[0]) => {
          if (i.sessionID !== child.sessionID) return send(i)
          attempts++
          messageID ??= i.id
          if (attempts === 1) return delivered ? send(i).pipe(Effect.andThen(Effect.never)) : Effect.never
          return send(i)
        },
      })
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)
      await waitUntil(() => delivered ? h.prompts.some(p => p.sessionID === child.sessionID) : attempts === 1)
      await suspendCalendar(h, root.id)
      await tick
      const pending = (await store.get(child.id))!.pendingInstruction!
      assert.equal(pending.messageID, messageID)
      assert.equal((await store.get(child.id))!.status, "running")
      assert.equal((await store.get(grand.id))!.status, "paused")

      let releaseCtx!: () => void
      let enteredCtx!: () => void
      const ctxEntered = new Promise<void>(resolve => { enteredCtx = resolve })
      const ctxHold = new Promise<void>(resolve => { releaseCtx = resolve })
      let offline = mode === "context unavailable"
      let holdCall = mode === "confirm lock" ? 3 : mode === "release lock" ? 1 : 0
      let ctxCalls = 0
      Object.assign(h.ctx.session, {
        context: () => {
          if (offline) return Effect.fail(new Error("offline"))
          const rows = delivered ? [{ type: "user", id: messageID }] : []
          if (holdCall && ++ctxCalls === holdCall) {
            holdCall = 0
            return Effect.promise(() => { enteredCtx(); return ctxHold }).pipe(Effect.andThen(Effect.succeed(rows)))
          }
          return Effect.succeed(rows)
        },
      })

      const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
      if (mode === "already confirmed") {
        // Clear pendingInstruction concurrently after root resumes, before child's restoreInstruction reads it.
        const api = h.ctx.experimental.automation
        const list = api.list
        let cleared = false
        Object.assign(api, {
          list: (i: Parameters<typeof list>[0]) => {
            if (!cleared && i?.sessionID === root.sessionID) {
              cleared = true
              return Effect.promise(() => store.update(child.id, undefined, cur => ({ ...cur, pendingInstruction: undefined }), "retry"))
                .pipe(Effect.andThen(list(i)))
            }
            return list(i)
          },
        })
        await resume()
        assert.ok(cleared)
        assert.deepEqual([(await store.get(child.id))!.status, (await store.get(child.id))!.pendingInstruction, (await store.get(grand.id))!.status],
          ["running", undefined, "running"])
      } else if (mode === "confirm lock") {
        // Reactivate root in storage without triggering release so confirm-only holds instructionLock.
        const rootKey = [...h.storageData.keys()].find(k => k.endsWith(`/${root.id}`))!
        h.storageData.set(rootKey, { ...(h.storageData.get(rootKey) as object), status: "idle" })
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: child.sessionID, background: [] }))
        await ctxEntered
        const resuming = resume()
        await setImmediate()
        releaseCtx()
        await resuming
        assert.deepEqual([(await store.get(child.id))!.status, (await store.get(child.id))!.pendingInstruction, (await store.get(grand.id))!.status],
          ["running", undefined, "running"])
      } else if (mode === "release lock") {
        // Reactivate root in storage without triggering another check, then let startup release hold instructionLock.
        const rootKey = [...h.storageData.keys()].find(k => k.endsWith(`/${root.id}`))!
        h.storageData.set(rootKey, { ...(h.storageData.get(rootKey) as object), status: "idle" })
        await runtime.reconcileStartup({ missionIDs: [child.id] })
        await ctxEntered
        await assert.rejects(resume(), conflict)
        const mid = (await store.get(child.id))!
        assert.deepEqual([mid.status, mid.autonomy?.phase, mid.pendingInstruction?.messageID, (await store.get(grand.id))!.status],
          ["paused", "interrupted", messageID, "paused"])
        releaseCtx()
        await setImmediate()
        assert.equal(h.prompts.filter(p => p.sessionID === child.sessionID && p.text === promptText).length, 0)
        await resume()
        assert.deepEqual([(await store.get(child.id))!.status, (await store.get(child.id))!.pendingInstruction, (await store.get(grand.id))!.status],
          ["running", undefined, "running"])
      } else {
        await assert.rejects(resume(), conflict)
        const mid = (await store.get(child.id))!
        assert.deepEqual([mid.status, mid.autonomy?.phase, mid.pendingInstruction?.messageID, (await store.get(grand.id))!.status],
          ["paused", "blocked", messageID, "paused"])
        offline = false
        await resume()
        assert.deepEqual([(await store.get(child.id))!.status, (await store.get(child.id))!.pendingInstruction, (await store.get(grand.id))!.status],
          ["running", undefined, "running"])
      }
      assert.equal(h.prompts.filter(p => p.sessionID === child.sessionID && p.text === promptText).length, 1)
    } finally { await h.dispose() }
  })
}

it("inventory-resolve: saveScheduleEdit isolates rollback errors so the original error surfaces", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", { ...brief, start: false, schedules })
    const api = h.ctx.experimental.automation
    const { delete: del, create } = api
    let removed = false
    Object.assign(api, {
      delete: (i: Parameters<typeof del>[0]) => {
        removed = true
        return del(i)
      },
      create: (i: Parameters<typeof create>[0]) => removed
        ? Effect.fail(new Error("rollback register failed"))
        : create(i),
    })
    const { set } = h.ctx.storage
    let failedSets = 0
    Object.assign(h.ctx.storage, {
      set: (key: string, value: Parameters<typeof set>[1]) => removed
        ? Effect.fail(new Error(++failedSets === 1 ? "original commit failed" : "rollback commit failed"))
        : set(key, value),
    })
    await assert.rejects(
      h.callRpc("update", { missionID: m.id, schedules: [{ ...schedules[0], enabled: false }] }),
      (error: any) => String(error?.message ?? error).includes("original commit failed"),
    )
    assert.equal(removed, true)
    assert.ok(failedSets >= 2)
  } finally { await h.dispose() }
})
