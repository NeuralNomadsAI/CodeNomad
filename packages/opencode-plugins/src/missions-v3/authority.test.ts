import assert from "node:assert/strict"
import { it } from "node:test"
import { Effect } from "effect"
import type { MissionDocV3 } from "./schema"
import { createMockPluginHarness, waitUntil, type MockHarness } from "./test-harness"

const brief = { title: "Check", objective: "Verify" }
const worker = "ses_shared"
const done = { outcome: "completed", summary: "Ready" }
const conflict = { data: { code: "conflict" } }
const read = async (h: MockHarness, missionID: string): Promise<MissionDocV3> => (await h.callRpc("get", { missionID })).mission
const stop = (h: MockHarness, missionID: string) => h.callRpc("control", { missionID, action: "stop" })

async function setup(h: MockHarness, linked: boolean | "detached" = false, parentFirst = false) {
  const parent = parentFirst ? await h.callRpc("create", brief) : undefined
  const a = await h.callRpc("create", brief)
  const b = parent ?? await h.callRpc("create", brief)
  h.sessions.set(worker, { id: worker, projectID: a.projectID, title: "Shared" })
  await h.callTool("mission_task", { action: "create", key: "old", status: "running", sessionID: worker }, a.sessionID)
  const child = linked ? await h.callRpc("create", { ...brief, parentID: b.id }) : undefined
  if (!child) await h.callTool("mission_task", { action: "create", key: "gate", status: "running" }, b.sessionID)
  const gate = (await read(h, b.id)).nodes[0]!.key
  // A pending dependency may name a future link. Detach before adding it:
  // a live prerequisite cannot be removed while it still blocks work.
  if (linked === "detached") await h.callRpc("update", { missionID: child.id, parentID: null })
  await h.callTool("mission_task", { action: "create", key: "new", sessionID: worker, blockedBy: [gate] }, b.sessionID)
  return { a, b, child }
}

async function duringStop(h: MockHarness, id: string, run: () => Promise<void>) {
  const interrupt = h.ctx.session.interrupt
  let overlap: Promise<void> | undefined
  Object.assign(h.ctx.session, {
    interrupt: (input: Parameters<typeof interrupt>[0]) => input.sessionID === worker
      ? Effect.promise(() => (overlap = run()).catch(() => undefined)).pipe(Effect.andThen(interrupt(input)))
      : interrupt(input),
  })
  try {
    await stop(h, id)
    assert.ok(overlap)
    await overlap
  } finally { Object.assign(h.ctx.session, { interrupt }) }
}

for (const action of ["interrupt", "pause", "stop"]) for (const outcome of ["succeeds", "fails", "fails early"]) {
  it(`finishes ${action} while deletion of the deferred owner ${outcome}`, async () => {
    const removed = outcome === "succeeds"
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    let release!: () => void, entered!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    const deleting = new Promise<void>(resolve => { entered = resolve })
    let deletion: Promise<unknown> | undefined
    try {
      const { a, b, child } = await setup(h, true)
      const interrupt = h.ctx.session.interrupt
      const remove = h.ctx.storage.remove
      Object.assign(h.ctx.storage, {
        remove: (key: string) => !removed && key.endsWith(`/${b.id}`) ? Effect.die(new Error("Removal refused")) : remove(key),
      })
      Object.assign(h.ctx.session, {
        interrupt: (input: Parameters<typeof interrupt>[0]) => Effect.promise(async () => {
          if (input.sessionID === worker) {
            await h.callTool("mission_report", done, child.sessionID)
            deletion = h.callRpc("delete", { missionID: b.id, deleteSessions: false })
            if (outcome === "fails early") await deletion.catch(() => undefined)
            else await deleting
          } else if (input.sessionID === b.sessionID) {
            entered()
            if (outcome !== "fails early") await gate
          }
        }).pipe(Effect.andThen(interrupt(input))),
      })
      if (action === "interrupt") await h.callTool("mission_task", { action, key: "old" }, a.sessionID)
      else await h.callRpc("control", { missionID: a.id, action })
      const source = await read(h, a.id)
      assert.equal(source.status, action === "interrupt" ? "running" : action === "pause" ? "paused" : "stopped")
      assert.equal(source.nodes[0]?.status, action === "pause" ? "running" : "cancelled")
      assert.equal(h.interruptedSessions.filter(s => s === worker).length, 1)
      assert.ok(deletion)
      release()
      if (removed) await deletion
      else {
        await assert.rejects(deletion, /Removal refused/)
        if (action === "pause") await assert.rejects(h.callTool("mission_report", done, worker), /ambiguous/i)
        else {
          assert.equal((await h.callTool("mission_report", done, worker)).report.nodeKey, "new")
          Object.assign(h.ctx.storage, { remove })
          await h.callRpc("delete", { missionID: b.id, deleteSessions: false })
          await assert.rejects(h.callTool("mission_report", done, worker))
          assert.deepEqual((await read(h, a.id)).reports, [])
        }
      }
    } finally {
      release()
      await deletion?.catch(() => undefined)
      await h.dispose()
    }
  })
}

for (const action of ["blocked", "pause", "stop", "delete", "tick", "report"]) {
  it(`preserves independent ${action} while a ready worker awaits release`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { a, b, child } = await setup(h, true)
      const schedule = { id: "sch_daily", name: "Daily", enabled: true, kind: "mission", trigger: { type: "every", every: "1 hour" } }
      const other = await h.callRpc("create", { ...brief, parentID: b.id, schedules: action === "tick" ? [schedule] : [] })
      if (action === "report") {
        h.sessions.set("ses_other", { id: "ses_other", projectID: b.projectID, title: "Other" })
        await h.callTool("mission_task", { action: "create", key: "other", status: "running", sessionID: "ses_other" }, b.sessionID)
      }
      const prompts = h.prompts.length
      await duringStop(h, a.id, async () => {
        await h.callTool("mission_report", done, child.sessionID)
        if (action === "blocked") await h.callTool("mission_report", { ...done, outcome: "blocked" }, other.sessionID)
        else if (action === "report") await h.callTool("mission_report", done, "ses_other")
        else if (action === "tick") {
          const tick = await h.callTool("codenomad_mission_tick", { missionID: other.id, scheduleID: schedule.id }, other.sessionID)
          assert.equal(tick.outcome, "fired")
          assert.equal(h.prompts.slice(prompts).filter(p => p.sessionID === other.sessionID).length, 1)
        } else await h.callRpc("control", { missionID: other.id, action })
        await assert.rejects(h.callTool("mission_task", { action: "update", key: "new", status: "running" }, b.sessionID))
        await assert.rejects(h.callTool("mission_report", { ...done, taskKey: "new" }, b.sessionID))
      })
      const next = await createMockPluginHarness({ storageData: h.storageData, goals: h.goals, skipStartupReconcile: true })
      try {
        for (const [sid, session] of h.sessions) next.sessions.set(sid, session)
        const parent = await read(next, b.id)
        const link = parent.nodes.find(n => n.kind === "mission" && n.childMissionID === other.id)
        if (action === "report") {
          assert.equal(parent.nodes.find(n => n.key === "other")?.status, "completed")
          assert.deepEqual(parent.reports.map(r => r.nodeKey), ["other"])
        } else if (action === "delete") assert.equal(link, undefined)
        else assert.equal(link?.status, action === "stop" ? "cancelled" : action === "tick" ? "running" : "blocked")
        assert.equal((await next.callTool("mission_report", done, worker)).report.nodeKey, "new")
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

for (const mode of ["running", "paused", "withdrawn", "pending"]) {
  it(`recovers only eligible worker handoffs on restart before release (${mode})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { a, b, child } = await setup(h, true, true)
      let snapshot: MockHarness["storageData"] | undefined
      const set = h.ctx.storage.set
      Object.assign(h.ctx.storage, {
        set: (...args: Parameters<typeof set>) => set(...args).pipe(Effect.tap(() => Effect.sync(() => {
          if (!snapshot && args[0].endsWith(`/${a.id}`) && (args[1] as unknown as MissionDocV3).status === "stopped") {
            snapshot = structuredClone(h.storageData)
          }
        }))),
      })
      await duringStop(h, a.id, async () => {
        await h.callTool("mission_report", done, child.sessionID)
        if (mode === "paused") await h.callRpc("control", { missionID: b.id, action: "pause", graceful: true })
        if (mode === "withdrawn") await h.callTool("mission_task", { action: "update", key: "new", status: "cancelled" }, b.sessionID)
        if (mode === "pending") await h.callTool("mission_task", { action: "update", key: "new", blockedBy: ["later"] }, b.sessionID)
      })
      assert.ok(snapshot)
      let reachedChild = false
      const next = await createMockPluginHarness({
        storageData: snapshot, goals: h.goals,
        failStorageGet: key => {
          if (key.endsWith(`/${child.id}`)) reachedChild = true
          return false
        },
      })
      try {
        for (const [sid, session] of h.sessions) next.sessions.set(sid, session)
        await waitUntil(() => reachedChild)
        assert.equal(next.commands.length + next.prompts.length + next.interruptedSessions.length, 0)
        const parent = await read(next, b.id)
        assert.equal(parent.revision, (await read(h, b.id)).revision)
        assert.equal(parent.status, mode === "paused" ? "paused" : "running")
        const eligible = mode === "running" || mode === "paused"
        assert.equal((await next.callTool("mission_report", done, worker)).report.nodeKey, eligible ? "new" : "old")
        if (eligible) {
          await next.callRpc("delete", { missionID: b.id, deleteSessions: false })
          await assert.rejects(next.callTool("mission_report", done, worker))
        }
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

async function refuseStop(h: MockHarness, id: string) {
  const interrupt = h.ctx.session.interrupt
  Object.assign(h.ctx.session, {
    interrupt: (input: Parameters<typeof interrupt>[0]) =>
      input.sessionID === worker ? Effect.fail(new Error("Busy")) : interrupt(input),
  })
  try { await assert.rejects(stop(h, id), conflict) }
  finally { Object.assign(h.ctx.session, { interrupt }) }
}

function failWrite(h: MockHarness, id: string, landed: boolean, gate = false) {
  const set = h.ctx.storage.set
  let injected = false
  Object.assign(h.ctx.storage, {
    set: (...args: Parameters<typeof set>) => {
      if (injected || !args[0].endsWith(`/${id}`)) return set(...args)
      if (gate && (args[1] as unknown as MissionDocV3).nodes[0]?.status !== "completed") return set(...args)
      injected = true
      return (landed ? set(...args) : Effect.void).pipe(Effect.andThen(Effect.die(new Error("Storage unavailable"))))
    },
  })
  return () => injected
}

for (const failure of ["none", "revocation", "parent", "parent receipt", "child", "moved owner"]) {
  it(`transfers the parent's worker on reattachment with rollback (${failure})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { a, b, child } = await setup(h, "detached")
      const move = (parentID: string | null) => h.callRpc("update", { missionID: child.id, parentID })
      if (failure === "moved owner") {
        await h.callTool("mission_report", done, worker)
        await h.callTool("mission_task", { action: "create", key: "prior", status: "running", sessionID: worker }, child.sessionID)
        await h.callTool("mission_report", done, worker)
      } else await refuseStop(h, a.id)
      await h.callTool("mission_report", done, child.sessionID)
      await h.callTool("mission_report", done, b.sessionID)
      await h.callRpc("control", { missionID: b.id, action: "start" })
      if (failure !== "none") {
        const docsOnly = (data: MockHarness["storageData"]) =>
          new Map([...data.entries()].filter(([key]) => !key.endsWith("/_epoch")))
        const before = structuredClone(docsOnly(h.storageData))
        const injected = failWrite(h, failure === "revocation" ? a.id : failure === "child" ? child.id : b.id, failure === "parent receipt")
        await assert.rejects(move(b.id), /Storage unavailable/)
        assert.ok(injected())
        assert.deepEqual(docsOnly(h.storageData), before)
      }
      await move(b.id)
      assert.equal((await read(h, b.id)).nodes.find(n => n.key === "new")?.status, "ready")
      assert.equal((await h.callTool("mission_report", done, worker)).report.nodeKey, "new")
      if (failure === "moved owner") await move(null)
      await h.callRpc("delete", { missionID: b.id, deleteSessions: false })
      if (failure === "moved owner") await assert.rejects(h.callTool("mission_report", done, worker))
      else await assert.rejects(stop(h, a.id), conflict)
      assert.ok(!h.interruptedSessions.includes(worker))
    } finally { await h.dispose() }
  })
}

for (const mode of ["interrupt", "refused interrupt", "parent read", "parent write", "lost receipt", "release write", "revocation"]) {
  it(`synchronizes a reattached child's direct completion once across ${mode}`, async () => {
    let failRead: string | undefined
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      failStorageGet: key => {
        if (!failRead || !key.endsWith(`/${failRead}`)) return false
        failRead = undefined
        return true
      },
    })
    try {
      const { a, b, child } = await setup(h, "detached")
      await h.callRpc("update", { missionID: child.id, parentID: b.id })
      const before = await read(h, b.id)
      const prompts = h.prompts.length
      const finish = (host: MockHarness) => host.callTool("mission_report", done, child.sessionID)
      let injected: (() => boolean) | undefined
      let receipt: Awaited<ReturnType<typeof finish>>
      if (mode === "revocation") {
        await refuseStop(h, a.id)
        injected = failWrite(h, a.id, false)
        receipt = await finish(h)
      } else {
        const interrupt = h.ctx.session.interrupt
        Object.assign(h.ctx.session, {
          interrupt: (input: Parameters<typeof interrupt>[0]) => {
            if (input.sessionID !== worker) return interrupt(input)
            return Effect.promise(async () => {
              if (mode === "parent read") failRead = b.id
              if (mode === "parent write" || mode === "lost receipt") injected = failWrite(h, b.id, mode === "lost receipt")
              receipt = await finish(h)
              if (mode === "release write") injected = failWrite(h, b.id, false)
            }).pipe(Effect.andThen(mode === "refused interrupt" ? Effect.fail(new Error("Busy")) : interrupt(input)))
          },
        })
        if (mode === "refused interrupt") await assert.rejects(stop(h, a.id), conflict)
        else await stop(h, a.id)
      }
      assert.equal(receipt?.notifiedParent, true)
      assert.equal(failRead, undefined)
      if (injected) assert.ok(injected())
      assert.deepEqual(h.prompts.slice(prompts).map(p => p.sessionID), [b.sessionID])
      assert.equal(h.commands.filter(c => c.sessionID === child.sessionID && c.text === "clear").length, 1)
      const parent = await read(h, b.id)
      assert.equal(parent.revision, before.revision + 1)
      assert.equal(parent.nodes.find(n => n.kind === "mission")?.status, "completed")
      assert.equal(parent.nodes.find(n => n.key === "new")?.status, "ready")
      const closed = await read(h, child.id)
      assert.equal(closed.status, "completed")
      assert.deepEqual(closed.reports.map(r => r.id), [receipt.report.id])
      const next = await createMockPluginHarness({ storageData: h.storageData, goals: h.goals, skipStartupReconcile: true })
      try {
        for (const [sid, session] of h.sessions) next.sessions.set(sid, session)
        assert.equal((await finish(next)).notifiedParent, false)
        assert.deepEqual(await read(next, b.id), parent)
        assert.equal(next.commands.length + next.prompts.length, 0)
        assert.equal((await next.callTool("mission_report", done, worker)).report.nodeKey, "new")
        if (mode === "refused interrupt" || mode === "revocation") await assert.rejects(stop(next, a.id), conflict)
        assert.ok(!next.interruptedSessions.includes(worker))
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}

for (const mode of ["interrupt", "refused interrupt", "withdraw during interrupt", "revocation", "revocation receipt", "publication", "publication receipt"]) {
  it(`applies an acknowledged gate report exactly once across ${mode}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { a, b } = await setup(h)
      const concurrent = mode.includes("interrupt")
      if (!concurrent) await refuseStop(h, a.id)
      await h.callRpc("control", { missionID: b.id, action: "pause", graceful: true })
      let receipt: string | undefined, injected: (() => boolean) | undefined
      const { command, interrupt } = h.ctx.session
      const resume = () => h.callRpc("control", { missionID: b.id, action: "resume" })
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
          if (input.sessionID !== b.sessionID || input.text !== "resume") return
          const result = await h.callTool("mission_report", { ...done, taskKey: "gate" }, b.sessionID)
          receipt = result.report.id
          if (!concurrent) injected = failWrite(h, mode.startsWith("revocation") ? a.id : b.id, mode.endsWith("receipt"), mode.startsWith("publication"))
        }))),
      })
      if (concurrent) {
        // The native interruption waits for B's resume, so replay cannot wait
        // on the reservation held by A.
        const overlap = async () => {
          await resume()
          if (mode === "withdraw during interrupt") {
            await h.callTool("mission_task", { action: "update", key: "new", status: "cancelled" }, b.sessionID)
          }
        }
        Object.assign(h.ctx.session, {
          interrupt: (input: Parameters<typeof interrupt>[0]) => input.sessionID !== worker ? interrupt(input)
            : Effect.promise(overlap).pipe(Effect.andThen(mode === "interrupt" ? interrupt(input) : Effect.fail(new Error("Busy")))),
        })
        if (mode === "interrupt") await stop(h, a.id)
        else await assert.rejects(stop(h, a.id), conflict)
        Object.assign(h.ctx.session, { interrupt })
      } else {
        await resume()
        assert.ok(injected?.())
      }
      assert.ok(receipt)
      const next = await createMockPluginHarness({ storageData: h.storageData, goals: h.goals, skipStartupReconcile: true })
      try {
        for (const [sid, session] of h.sessions) next.sessions.set(sid, session)
        const saved = await read(next, b.id)
        assert.deepEqual(saved.reports.map(r => r.id), [receipt])
        assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
        if (mode === "withdraw during interrupt") {
          assert.deepEqual(saved.nodes.map(n => n.status), ["completed", "cancelled"])
          assert.equal((await stop(next, a.id)).mission.status, "stopped")
          assert.equal((await next.callTool("mission_report", done, worker)).report.nodeKey, "old")
          return
        }
        assert.deepEqual(saved.nodes.map(n => n.status), ["completed", "ready"])
        assert.equal((await next.callTool("mission_report", done, worker)).report.nodeKey, "new")
        if (mode !== "interrupt") await assert.rejects(stop(next, a.id), conflict)
        assert.ok(!next.interruptedSessions.includes(worker))
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}
