import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn, setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { childInterrupts } from "./runtime-locks"
import { missionDocKey } from "./schema"
import { createMockPluginHarness, suspendCalendar, tickArgs, waitUntil, type MockHarness } from "./test-harness"
import { brief, conflict, schedules, holdOpening, runtimeFor } from "./test-opening-control"

for (const mode of ["manual", "every", "shell", "revoked"]) {
  it(`a calendar edit fences child admission and requeue activity (${mode})`, async () => {
    let now = Date.now(), shells = 0
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now,
      runShell: async () => { shells++; return { exitCode: 0, output: "done" } } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const parent = await h.callRpc("create", { ...brief, parentID: root.id, schedules })
      const rule = mode === "shell" ? { ...schedules[0], kind: "shell", command: "echo test" } : schedules[0]
      const child = mode !== "revoked" && await h.callRpc("create", { ...brief, parentID: parent.id,
        ...(mode === "manual" ? { start: false } : { schedules: [rule] }) })
      const { store } = runtimeFor(h, parent)
      const parentDoc = () => h.storageData.get(missionDocKey(store.projectToken, parent.id)) as any
      const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: root.id, scheduleEnabled })
      const { prompt } = h.ctx.session
      const opening = holdOpening(h)
      const id = parent.schedules[0].automationID
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), parent.sessionID, id)
      try {
        await opening.waiting
        await edit(false)
      } finally { opening.release() }
      await tick
      const saved = parentDoc().pendingInstruction
      const busy = DateTime.makeUnsafe(++now)
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => i.sessionID === parent.sessionID
        ? prompt(i).pipe(Effect.andThen(mode === "revoked" ? Effect.never : Effect.fail(new Error("lost")))) : prompt(i) })
      await edit(true)
      await waitUntil(() => h.prompts.length === 1)
      assert.deepEqual(parentDoc().pendingInstruction, saved)
      const launch = () => {
        if (mode === "manual") return h.callRpc("control", { missionID: child.id, action: "start" })
        const aid = child.schedules[0].automationID
        return h.callTool("codenomad_mission_tick", tickArgs(h, aid), child.sessionID, aid)
      }
      if (child) {
        await launch().catch(() => undefined)
        const current = (await store.get(child.id))!
        assert.deepEqual([current.status, current.launches, current.runs.length, shells, h.prompts.length],
          [mode === "manual" ? "draft" : "idle", 0, 0, 0, 1])
      } else {
        await edit(false)
        await nextTurn()
        assert.equal(parentDoc().status, "running")
        h.sessions.get(parent.sessionID)!.time = { busy, idle: DateTime.makeUnsafe(++now) }
      }
      Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: saved.messageID }]) })
      if (!child) await edit(true)
      await waitUntil(() => !parentDoc().pendingInstruction, 600)
      await nextTurn()
      assert.deepEqual([parentDoc().autonomy.turns, h.prompts.length], [0, 1])
      if (child) {
        await launch()
        assert.deepEqual([(await store.get(child.id))?.launches, shells, h.prompts.length],
          [1, Number(mode === "shell"), mode === "shell" ? 1 : 2])
      }
    } finally { await h.dispose() }
  })
}

for (const mode of ["restart", "nested", "paused", "still waiting", "same pass", "confirmed", "new child pass"]) {
  it(`rechecks a descendant's own child wait after a delayed branch inventory (${mode})`, async () => {
    let now = Date.now()
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const p = await h.callRpc("create", { ...brief, parentID: root.id, schedules })
      const branch = mode === "nested" ? await h.callRpc("create", { ...brief, parentID: p.id }) : p
      const c = await h.callRpc("create", { ...brief, parentID: branch.id })
      const leaf = await h.callRpc("create", { ...brief, parentID: c.id })
      const peer = await h.callRpc("create", { ...brief, parentID: p.id })
      const { store } = runtimeFor(h, p)
      const parent = () => h.storageData.get(missionDocKey(store.projectToken, p.id)) as any
      const child = () => h.storageData.get(missionDocKey(store.projectToken, c.id)) as any
      const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: root.id, scheduleEnabled })
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: c.sessionID, background: [] }))
      const run = child().runs.at(-1).id
      assert.deepEqual([child().autonomy.phase, child().autonomy.waiting], ["children", [leaf.id]])
      const { prompt } = h.ctx.session
      const opening = holdOpening(h)
      const id = p.schedules[0].automationID
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), p.sessionID, id)
      try {
        await opening.waiting
        await edit(false)
      } finally { opening.release() }
      const { runID } = await tick
      assert.equal(parent().pendingInstruction.runID, runID)
      const count = h.prompts.length
      if (mode !== "still waiting") {
        await h.callRpc("delete", { missionID: leaf.id, deleteSessions: false })
        await nextTurn()
        await nextTurn()
        assert.equal(await store.get(leaf.id), undefined)
      }
      assert.deepEqual([child().autonomy.phase, child().autonomy.waiting, child().autonomy.turns, h.prompts.length],
        ["children", [leaf.id], 0, count])
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => i.sessionID === p.sessionID
        ? prompt(i).pipe(Effect.andThen(mode === "confirmed" ? Effect.void : Effect.fail(new Error("lost reply")))) : prompt(i) })
      const { scan } = h.ctx.storage
      let failures = 0
      Object.assign(h.ctx.storage, { scan: (...args: Parameters<typeof scan>) => {
        if (parent().pendingInstruction || failures === 2) return scan(...args)
        failures++
        return Effect.fail(new Error("release inventory unavailable"))
      } })
      await edit(true)
      await waitUntil(() => h.prompts.slice(count).some(row => row.sessionID === p.sessionID))
      if (mode === "confirmed") await waitUntil(() => failures === 2, 600)
      else assert.ok(parent().pendingInstruction)
      await h.callTool("mission_report", { outcome: "failed", summary: "Failed" }, p.sessionID)
      assert.deepEqual([parent().status, parent().runs[0].status], ["idle", "failed"])
      Object.assign(h.ctx.session, { prompt })
      if (mode !== "same pass") await h.callRpc("control", { missionID: p.id, action: "start" })
      const restarted = parent().runs.at(-1).id
      assert.equal(restarted !== runID, mode !== "same pass")
      if (mode === "paused") await h.callRpc("control", { missionID: c.id, action: "pause", graceful: true })
      if (mode === "new child pass") {
        await h.callTool("mission_report", { outcome: "failed", summary: "Done" }, c.sessionID)
        await h.callRpc("control", { missionID: c.id, action: "start" })
        assert.notEqual(child().runs.at(-1).id, run)
        h.sessions.get(c.sessionID)!.time = { idle: DateTime.makeUnsafe(++now) }
      }
      const currentRun = child().runs.at(-1).id
      if (mode !== "same pass") h.sessions.get(peer.sessionID)!.time = { idle: DateTime.makeUnsafe(++now) }
      const sibling = await h.callRpc("create", { ...brief, parentID: p.id })
      h.sessions.get(sibling.sessionID)!.time = { idle: DateTime.makeUnsafe(++now) }
      assert.equal(failures, 2)
      const offset = h.prompts.length
      await delay(350)
      const advance = mode !== "paused" && mode !== "still waiting" && mode !== "new child pass"
      assert.deepEqual([child().runs.at(-1).id, child().autonomy.turns, h.prompts.slice(offset).map(row => row.sessionID)],
        [currentRun, Number(advance), advance ? [c.sessionID] : []])
      if (mode !== "new child pass") assert.equal(currentRun, run)
      if (advance) assert.deepEqual([child().autonomy.phase, child().autonomy.waiting], ["working", undefined])
      assert.equal((await store.get(peer.id))!.autonomy!.turns, 0)
      assert.equal((await store.get(sibling.id))!.autonomy!.turns, 0)
      assert.equal(parent().runs.at(-1).id, restarted)
    } finally { await h.dispose() }
  })
}

for (const action of ["resume", "edit", "detach", "deferred tick", "late proof", "deferred tick with proof",
  "deferred tick preflight read",
  "deferred tick committed confirmation",
  "deferred tick committed report", "deferred tick rejected report",
  "deferred tick restart after report", "deferred tick restart after confirmation", "deferred tick restart with revoked child",
  "deferred tick quota", "deferred tick scan", "deferred tick double scan", "deferred tick provider", "deferred tick profile", "deferred tick report"]) {
  it(`a pending parent gates child activity after release (${action})`, async () => {
    let now = Date.now()
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const profile = action.endsWith("profile"), provider = action.endsWith("provider")
      const p = await h.callRpc("create", { ...brief, schedules, parentID: root.id,
        ...(profile ? { profiles: { coordinator: { agent: "plan" } } } : {}) })
      const deferred = action.startsWith("deferred tick")
      const c = await h.callRpc("create", { ...brief, parentID: p.id, ...(deferred ? { schedules: [
        { ...schedules[0], kind: "prompt", prompt: "Child", trigger: { type: "at", at: "in 1 minute" } },
      ] } : {}) })
      const { store } = runtimeFor(h, p)
      const doc = () => h.storageData.get(missionDocKey(store.projectToken, p.id)) as any
      const { prompt } = h.ctx.session
      const opening = holdOpening(h)
      const id = p.schedules[0].automationID
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), p.sessionID, id)
      try {
        await opening.waiting
        await h.callRpc("update", { missionID: root.id, scheduleEnabled: false })
      } finally { opening.release() }
      await tick
      const saved = doc().pendingInstruction
      assert.ok(saved)
      if (deferred) {
        const one = c.schedules[0].automationID, args = tickArgs(h, one)
        h.automations.delete(one)
        now += 60_000
        assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID, one)).reason, "calendar-suspended")
        assert.ok((await store.get(c.id))?.deferredTicks?.length)
      } else h.sessions.get(c.sessionID)!.time = { idle: DateTime.makeUnsafe(++now) }
      const count = h.prompts.length
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => i.sessionID === p.sessionID
        ? prompt(i).pipe(Effect.andThen(Effect.fail(new Error("lost reply")))) : prompt(i) })
      const resume = (missionID: string) => h.callRpc("control", { missionID, action: "resume" })
      if (action === "deferred tick preflight read") {
        const key = missionDocKey(store.projectToken, p.id)
        const receipt = (await store.get(c.id))!.deferredTicks![0]!
        const { get } = h.ctx.storage
        let failures = 0
        Object.assign(h.ctx.session, { prompt })
        await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
        Object.assign(h.ctx.storage, { get: (k: string) => {
          if (k !== key || failures >= 2) return get(k)
          failures++
          return Effect.fail(new Error("offline"))
        } })
        await waitUntil(() => failures === 2, 600)
        await delay(500)
        const launched = (await store.get(c.id))!
        assert.deepEqual([launched.launches, launched.runs[0]?.id, !!launched.deferredTicks?.length, !!doc().pendingInstruction],
          [1, receipt.runID, false, false])
        assert.deepEqual(h.prompts.slice(count).map(row => row.sessionID), [p.sessionID, c.sessionID])
        return
      }
      if (action === "deferred tick committed report" || action === "deferred tick rejected report") {
        const key = missionDocKey(store.projectToken, p.id)
        const receipt = (await store.get(c.id))!.deferredTicks![0]!
        const committed = action === "deferred tick committed report"
        await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
        await waitUntil(() => h.prompts.length > count)
        assert.deepEqual(doc().pendingInstruction, saved)
        const { get, set } = h.ctx.storage
        let writes = 0, failed = 0, reportRevision = 0
        Object.assign(h.ctx.storage, {
          set: (...args: Parameters<typeof set>) => {
            const next = args[1] as any
            if (args[0] !== key || next.reportedRunID !== saved.runID) return set(...args)
            // Launching the child later updates its node on a different revision.
            reportRevision ||= next.revision
            if (next.revision !== reportRevision) return set(...args)
            writes++
            const lost = Effect.fail(new Error("lost report reply"))
            return committed ? set(...args).pipe(Effect.andThen(lost)) : lost
          },
          get: (id: string) => {
            if (!writes || id !== key || failed >= 2) return get(id)
            failed++
            return Effect.fail(new Error("offline"))
          },
        })
        const report = h.callTool("mission_report", { outcome: "failed", summary: "Failed" }, p.sessionID)
        if (!committed) {
          await assert.rejects(report)
          assert.deepEqual([writes, failed, doc().pendingInstruction, doc().reports.length], [1, 2, saved, 0])
          assert.deepEqual((await store.get(c.id))!.deferredTicks, [receipt])
          assert.deepEqual(h.prompts.slice(count).map(row => row.sessionID), [p.sessionID])
          return
        }
        const reply = await report.catch(() => undefined)
        await delay(350)
        const launched = (await store.get(c.id))!
        assert.deepEqual([failed, doc().status, doc().runs[0].status, doc().pendingInstruction, doc().reportedRunID],
          [2, "idle", "failed", undefined, saved.runID])
        assert.deepEqual([launched.launches, launched.runs[0]?.id, launched.deferredTicks], [1, receipt.runID, undefined])
        assert.deepEqual(h.prompts.slice(count).map(row => row.sessionID), [p.sessionID, c.sessionID])
        assert.deepEqual([writes, doc().reports.length, reply?.report.id], [1, 1, doc().coordinatorReportID])
        return
      }
      if (action === "deferred tick committed confirmation") {
        const key = missionDocKey(store.projectToken, p.id)
        const receipt = (await store.get(c.id))!.deferredTicks![0]!
        const { get, set } = h.ctx.storage
        let lost = false, failed = 0
        Object.assign(h.ctx.storage, {
          set: (...args: Parameters<typeof set>) => {
            if (lost || args[0] !== key || (args[1] as any).pendingInstruction) return set(...args)
            return set(...args).pipe(Effect.tap(() => Effect.sync(() => { lost = true })), Effect.andThen(Effect.fail(new Error("lost write"))))
          },
          get: (id: string) => lost && id === key && failed++ < 2 ? Effect.fail(new Error("offline")) : get(id),
        })
        await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
        await waitUntil(() => h.prompts.length > count)
        Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: saved.messageID }]) })
        await waitUntil(() => failed >= 2, 600)
        assert.deepEqual([doc().runs[0].id, doc().status, doc().pendingInstruction], [saved.runID, "running", undefined])
        await waitUntil(() => h.prompts.length > count + 1, 600)
        const launched = (await store.get(c.id))!
        assert.deepEqual([launched.launches, launched.runs[0]?.id, launched.deferredTicks], [1, receipt.runID, undefined])
        assert.deepEqual(h.prompts.slice(count).map(row => row.sessionID), [p.sessionID, c.sessionID])
        return
      }
      if (action.startsWith("deferred tick restart")) {
        const receipt = (await store.get(c.id))!.deferredTicks![0]!
        const { scan } = h.ctx.storage
        let failures = 0
        Object.assign(h.ctx.storage, { scan: (...args: Parameters<typeof scan>) => {
          if (doc().pendingInstruction || failures === 2) return scan(...args)
          failures++
          return Effect.fail(new Error("release inventory unavailable"))
        } })
        await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
        await waitUntil(() => h.prompts.length > count)
        const confirmation = action.endsWith("confirmation")
        if (confirmation) {
          Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: saved.messageID }]) })
          await waitUntil(() => failures === 2, 600)
          assert.deepEqual([doc().status, doc().pendingInstruction], ["running", undefined])
        } else assert.deepEqual(doc().pendingInstruction, saved)
        await h.callTool("mission_report", { outcome: "failed", summary: "Failed" }, p.sessionID)
        assert.deepEqual([failures, doc().status, doc().runs[0].status], [2, "idle", "failed"])
        Object.assign(h.ctx.session, { prompt, context: () => Effect.succeed([]) })
        await h.callRpc("control", { missionID: p.id, action: "start" })
        const restarted = doc().runs.at(-1).id
        assert.notEqual(restarted, saved.runID)
        assert.deepEqual([doc().status, doc().pendingInstruction], ["running", undefined])
        assert.deepEqual((await store.get(c.id))!.deferredTicks, [receipt])
        const revoked = action.endsWith("revoked child")
        if (revoked) await h.callRpc("control", { missionID: c.id, action: "pause", graceful: true })
        const sibling = await h.callRpc("create", { ...brief, parentID: p.id })
        h.sessions.get(sibling.sessionID)!.time = { idle: DateTime.makeUnsafe(++now) }
        await delay(350)
        assert.equal((await store.get(sibling.id))!.autonomy!.turns, 0)
        assert.equal(doc().runs.at(-1).id, restarted)
        const current = (await store.get(c.id))!
        assert.deepEqual([current.launches, current.runs[0]?.id, !!current.deferredTicks?.length],
          [Number(!revoked), revoked ? undefined : receipt.runID, false])
        assert.deepEqual(h.prompts.slice(count).map(row => row.sessionID),
          [p.sessionID, p.sessionID, sibling.sessionID, ...(revoked ? [] : [c.sessionID])])
        return
      }
      const report = action.endsWith("report")
      if (profile || provider || report) {
        if (profile) {
          h.sessions.get(p.sessionID)!.agent = "build"
          Object.assign(h.ctx.session, { switchAgent: () => Effect.fail(new Error("refused")) })
        }
        const deferredRun = (await store.get(c.id))!.deferredTicks![0]!.runID
        await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
        if (report) {
          await waitUntil(() => h.prompts.length > count)
          await h.callTool("mission_report", { outcome: "failed", summary: "Failed" }, p.sessionID)
        } else if (provider) {
          await waitUntil(() => h.prompts.length > count)
          h.sessions.get(p.sessionID)!.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
          await h.emitSessionEvent("session.execution.failed", { sessionID: p.sessionID, error: { status: 400, message: "Failed" } })
        }
        await waitUntil(() => doc().status === "idle", 600)
        assert.deepEqual([doc().runs[0].status, doc().pendingInstruction], ["failed", undefined])
        await waitUntil(() => h.prompts.some(row => row.sessionID === c.sessionID), 600)
        const launched = (await store.get(c.id))!
        assert.deepEqual([launched.launches, launched.runs[0]?.id, launched.deferredTicks], [1, deferredRun, undefined])
        assert.deepEqual(h.prompts.slice(count).map(row => row.sessionID), profile ? [c.sessionID] : [p.sessionID, c.sessionID])
        return
      }
      if (action === "edit") await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
      else if (action === "detach") await h.callRpc("update", { missionID: p.id, parentID: null })
      else await resume(root.id).catch(error => assert.equal(error.data.code, "conflict"))
      const quota = action.endsWith("quota"), scan = action.endsWith("scan")
      const late = quota || scan || action.endsWith("proof")
      if (late) await delay(50)
      else await waitUntil(() => doc().status === "paused", 600)
      assert.deepEqual(h.prompts.slice(count).map(p => p.sessionID), [p.sessionID])
      let failed = false, scans = 0
      if (scan) {
        const read = h.ctx.storage.scan
        Object.assign(h.ctx.storage, { scan: (...args: Parameters<typeof read>) => {
          if (doc().pendingInstruction || scans === (action.endsWith("double scan") ? 2 : 1)) return read(...args)
          scans++
          failed = true
          return Effect.fail(new Error("inventory unavailable"))
        } })
      }
      if (quota) {
        h.sessions.get(p.sessionID)!.time = { busy: DateTime.makeUnsafe(++now), idle: DateTime.makeUnsafe(++now) }
        await h.emitSessionEvent("session.execution.failed", { sessionID: p.sessionID, error: { status: 429, message: "Quota" } })
        await waitUntil(() => doc().autonomy.phase === "quota")
        assert.equal(doc().pendingInstruction, undefined)
      } else Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: saved.messageID }]) })
      if (!late) await resume(p.id)
      await waitUntil(() => h.prompts.length > count + 1, 600)
      assert.equal(failed, scan)
      if (action.endsWith("double scan")) assert.equal(scans, 2)
      if (quota) assert.equal(doc().autonomy.phase, "quota")
      assert.equal(doc().pendingInstruction, undefined)
      assert.deepEqual(h.prompts.slice(count).map(p => p.sessionID), [p.sessionID, c.sessionID])
    } finally { await h.dispose() }
  })
}

for (const mode of ["reload", "resume", "prompt interrupt", "profile interrupt", "accepted interrupt", "queued interrupt"]) {
  it(`restored opening waits for publication or a user interruption (${mode})`, async () => {
    let now = Date.now()
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
    try {
      const m = await h.callRpc("create", { ...brief, schedules, profiles: { coordinator: { agent: "plan" } } })
      const { store } = runtimeFor(h, m)
      const id = m.schedules[0].automationID, sid = m.sessionID
      const { prompt } = h.ctx.session
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      try {
        await opening.waiting
        if (mode === "reload") await h.dispose()
        else await h.callRpc("control", { missionID: m.id, action: "pause" })
      } finally { opening.release() }
      const { runID } = await tick
      const doc = () => h.storageData.get(missionDocKey(store.projectToken, m.id)) as any
      const saved = doc().pendingInstruction
      assert.equal(saved.runID, runID)
      const next = mode === "reload" ? await createMockPluginHarness({
        autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => ++now,
      }) : h
      try {
        const resume = () => h.callRpc("control", { missionID: m.id, action: "resume" })
        if (mode.endsWith("interrupt")) {
          let reserved = false
          const reject = () => Effect.promise(async () => {
            await h.emitUserInterrupt(sid)
            await waitUntil(() => [...childInterrupts].some(event => event.sessionID === sid))
            reserved = true
          }).pipe(Effect.andThen(mode === "queued interrupt" ? Effect.void : Effect.fail(new Error("refused"))))
          h.sessions.get(sid)!.agent = "build"
          const busy = DateTime.makeUnsafe(++now)
          const accepted = mode === "accepted interrupt" || mode === "queued interrupt"
          Object.assign(h.ctx.session, mode === "profile interrupt" ? { switchAgent: reject } : {
            prompt: (i: Parameters<typeof prompt>[0]) => accepted ? prompt(i).pipe(Effect.andThen(reject())) : reject(),
          })
          await assert.rejects(resume(), conflict)
          await waitUntil(() => ![...childInterrupts].some(event => event.sessionID === sid))
          assert.ok(reserved)
          assert.deepEqual([doc().status, doc().autonomy.phase, doc().runs[0].status, doc().pendingInstruction, h.automations.size],
            ["paused", "interrupted", "running", saved, 0])
          if (accepted) {
            h.sessions.get(sid)!.time = { busy, idle: DateTime.makeUnsafe(++now) }
            Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: saved.messageID }]) })
            await resume()
            await nextTurn()
            assert.deepEqual([doc().pendingInstruction, doc().autonomy.turns, h.prompts.length], [undefined, 0, 1])
          }
          return
        }
        let visible = false, checks = 0
        const send = mode === "reload" ? next.ctx.session.prompt : prompt
        Object.assign(next.ctx.session, {
          prompt: (i: Parameters<typeof prompt>[0]) => send(i).pipe(Effect.andThen(Effect.fail(new Error("lost reply")))),
          context: () => {
            if (++checks === 3) void nextTurn().then(() => nextTurn()).then(() => { visible = true })
            return Effect.succeed(visible ? [{ type: "user", id: saved.messageID }] : [])
          },
        })
        const resumed = mode === "reload" ? undefined : resume().then(() => true, () => false)
        await waitUntil(() => visible)
        next.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++now) }
        await Effect.runPromise(next.idleHooks[0]!({ sessionID: sid, background: [] }))
        if (resumed) assert.ok(await resumed)
        await waitUntil(() => doc().status !== "running" || doc().autonomy.turns === 1, 600)
        assert.deepEqual([doc().status, doc().runs[0].id, doc().runs[0].status, doc().pendingInstruction, doc().autonomy.turns],
          ["running", runID, "running", undefined, 1])
        assert.deepEqual(next.prompts.filter(p => p.text === saved.text).map(p => p.sessionID), [sid])
      } finally { if (next !== h) await next.dispose() }
    } finally { await h.dispose() }
  })
}

for (const response of ["refused", "lost", "restart", "restart with paused child", "restart with independent Goal"])
it(`two running openings require parent confirmation first (${response})`, async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const parent = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
    const child = await h.callRpc("create", { ...brief, schedules, parentID: parent.id })
    const { store } = runtimeFor(h, parent)
    const { prompt } = h.ctx.session
    const opening = holdOpening(h)
    const ticks = [parent, child].map(m => {
      const id = m.schedules[0].automationID
      return h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID, id)
    })
    try {
      await waitUntil(() => opening.attempts === 2)
      await suspendCalendar(h, root.id)
    } finally { opening.release() }
    await Promise.all(ticks)
    const receipts = await Promise.all([parent, child].map(async m => (await store.get(m.id))!.pendingInstruction!))
    const attempts: Array<string | undefined> = []
    if (response.startsWith("restart")) {
      const { scan } = h.ctx.storage
      const doc = () => h.storageData.get(missionDocKey(store.projectToken, parent.id)) as any
      let failures = 0, inventoried = false
      Object.assign(h.ctx.storage, { scan: (...args: Parameters<typeof scan>) => {
        if (!doc().pendingInstruction && failures < 2) {
          failures++
          return Effect.fail(new Error("release inventory unavailable"))
        }
        return scan(...args)
      } })
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
        if (i.sessionID === child.sessionID) attempts.push(i.id)
        return prompt(i)
      } })
      const offset = h.prompts.length
      await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
      await waitUntil(() => failures === 2, 600)
      assert.deepEqual([doc().status, doc().pendingInstruction, doc().runs[0].id], ["running", undefined, receipts[0].runID])
      assert.deepEqual((await store.get(child.id))?.pendingInstruction, receipts[1])
      await h.callTool("mission_report", { outcome: "failed", summary: "Failed" }, parent.sessionID)
      assert.deepEqual([doc().status, doc().runs[0].status], ["idle", "failed"])
      await h.callRpc("control", { missionID: parent.id, action: "start" })
      const restarted = doc().runs.at(-1).id
      assert.notEqual(restarted, receipts[0].runID)
      const paused = response.endsWith("paused child"), independent = response.endsWith("Goal")
      if (paused) await h.callRpc("control", { missionID: child.id, action: "pause", graceful: true })
      const manual = { id: "independent", objective: "Manual", status: "active" as const, updatedAt: Date.now(), boot: "manual", rounds: 0, maxRounds: 10 }
      if (independent) h.goals.set(child.sessionID, manual)
      const sibling = await h.callRpc("create", { ...brief, parentID: parent.id })
      h.sessions.get(sibling.sessionID)!.time = { idle: DateTime.makeUnsafe(Date.now() + 1) }
      assert.deepEqual((await store.get(child.id))?.pendingInstruction, receipts[1])
      Object.assign(h.ctx.storage, { scan: (...args: Parameters<typeof scan>) => {
        inventoried = true
        return scan(...args)
      } })
      await waitUntil(() => inventoried, 600)
      await delay(350)
      const current = (await store.get(child.id))!
      assert.equal(doc().runs.at(-1).id, restarted)
      assert.equal((await store.get(sibling.id))!.autonomy!.turns, 0)
      const held = paused || independent
      assert.deepEqual([current.status, current.launches, current.runs[0]?.id, current.pendingInstruction],
        [held ? "paused" : "running", 1, receipts[1].runID, held ? receipts[1] : undefined])
      if (independent) assert.deepEqual(h.goals.get(child.sessionID), manual)
      assert.deepEqual(attempts, held ? [] : [receipts[1].messageID])
      assert.deepEqual(h.prompts.slice(offset).map(row => row.sessionID),
        [parent.sessionID, parent.sessionID, sibling.sessionID, ...(held ? [] : [child.sessionID])])
      return
    }
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
      attempts.push(i.id)
      if (attempts.length > 1 || i.sessionID !== parent.sessionID) return prompt(i)
      const fail = Effect.fail(new Error(response))
      return response === "lost" ? prompt(i).pipe(Effect.andThen(fail)) : fail
    } })
    const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
    await resume().catch(error => assert.equal(error.data.code, "conflict"))
    await waitUntil(() => (h.storageData.get(missionDocKey(store.projectToken, parent.id)) as any).status === "paused", 600)
    assert.deepEqual(attempts, [receipts[0].messageID])
    assert.deepEqual((await store.get(child.id))?.pendingInstruction, receipts[1])
    if (response === "lost") Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: receipts[0].messageID }]) })
    await resume()
    assert.deepEqual(h.prompts.map(p => p.sessionID), [parent.sessionID, child.sessionID])
    assert.equal((await store.get(child.id))?.pendingInstruction, undefined)
  } finally { await h.dispose() }
})

it("keeps a manually admitted child when its parent reloads during final admission", async () => {
  const options = { autonomous: true, skipStartupReconcile: true, now: Date.now }
  const a = await createMockPluginHarness(options)
  let release!: () => void, entered = false, peer: MockHarness | undefined
  const gate = new Promise<void>(resolve => { release = resolve })
  try {
    const p = await a.callRpc("create", { ...brief, schedules })
    const c = await a.callRpc("create", { ...brief, parentID: p.id, start: false })
    const b = peer = await createMockPluginHarness({ ...options, sessions: a.sessions, storageData: a.storageData,
      beforeGoalRead: async sid => {
        if (sid !== c.sessionID || entered) return
        entered = true
        await gate
      } })
    for (const [id, rule] of a.automations) b.automations.set(id, rule)
    const { store } = runtimeFor(b, p)
    const { prompt } = b.ctx.session
    const ids: Array<string | undefined> = []
    Object.assign(b.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => { ids.push(i.id); return prompt(i) } })
    const opening = holdOpening(a)
    const id = p.schedules[0].automationID
    const tick = a.callTool("codenomad_mission_tick", tickArgs(a, id), p.sessionID, id)
    await opening.waiting
    const start = b.callRpc("control", { missionID: c.id, action: "start" })
    try {
      await waitUntil(() => entered)
      const admitted = (await store.get(c.id))!
      assert.deepEqual([admitted.status, admitted.launches, admitted.pendingInstruction], ["running", 1, undefined])
      await a.dispose()
      await tick
      const parent = (await store.get(p.id))!
      assert.equal(parent.status, "running")
      assert.ok(parent.pendingInstruction)
      release()
      await start
      const child = (await store.get(c.id))!
      assert.equal(ids.length, 0)
      assert.equal(child.pendingInstruction?.runID, admitted.runs[0]!.id)
      await b.callRpc("control", { missionID: p.id, action: "resume" })
      await waitUntil(() => b.prompts.length === 2, 600)
      await nextTurn()
      assert.deepEqual(ids, [parent.pendingInstruction.messageID, child.pendingInstruction!.messageID])
      assert.deepEqual(b.prompts.map(row => row.sessionID), [p.sessionID, c.sessionID])
      assert.equal(a.prompts.length, 0)
      for (const m of [p, c]) {
        const current = (await store.get(m.id))!
        assert.deepEqual([current.status, current.launches, current.pendingInstruction], ["running", 1, undefined])
      }
    } finally { opening.release(); release() }
  } finally { release(); await peer?.dispose(); await a.dispose() }
})

for (const overlap of [false, true, "held", "read error", "interrupt during confirmation", "interrupt during recognition",
  "interrupt while paused", "interrupt before publication", "interrupt with lost write reply", "interrupt then reload",
]) it(`a running parent must recover its opening before a paused child resumes (overlap: ${overlap})`, async () => {
  let target = "", failures = 0
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
    failStorageGet: key => key === target && failures++ < 2 })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const parent = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
    const child = await h.callRpc("create", { ...brief, parentID: parent.id })
    const { store } = runtimeFor(h, parent)
    const { prompt } = h.ctx.session
    const recognized = overlap === "interrupt during recognition"
    if (recognized) Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) =>
      prompt(i).pipe(Effect.andThen(Effect.never)) })
    const opening = holdOpening(h)
    const id = parent.schedules[0].automationID
    const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), parent.sessionID, id)
    try {
      await opening.waiting
      if (recognized) {
        opening.release()
        await waitUntil(() => h.prompts.some(row => row.sessionID === parent.sessionID))
      }
      await suspendCalendar(h, root.id)
    } finally { opening.release() }
    const { runID } = await tick
    await h.callRpc("control", { missionID: child.id, action: "pause", graceful: true })
    const before = (await store.get(parent.id))!
    assert.equal(before.status, "running")
    assert.equal(before.pendingInstruction?.runID, runID)
    const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
    if (typeof overlap === "string") {
      const link = async () => (await store.get(root.id))!.nodes.find(n => n.kind === "mission" && n.childMissionID === parent.id)?.status
      assert.equal(await link(), "running")
      const offset = h.prompts.length
      Object.assign(h.ctx.session, { prompt })
      if (overlap.startsWith("interrupt")) {
        const key = missionDocKey(store.projectToken, parent.id)
        const saved = before.pendingInstruction!
        if (overlap === "interrupt while paused") await h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
        let writing = false, release!: () => void
        const gate = new Promise<void>(resolve => { release = resolve })
        const { set } = h.ctx.storage
        const attempts: Array<string | undefined> = []
        const context = () => Effect.succeed([{ type: "user", id: saved.messageID }])
        Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
          if (i.sessionID === parent.sessionID) attempts.push(i.id)
          return prompt(i)
        } })
        if (recognized) Object.assign(h.ctx.session, { context })
        Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
          if (writing || args[0] !== key || (args[1] as any).pendingInstruction) return set(...args)
          writing = true
          const write = Effect.promise(() => gate).pipe(Effect.andThen(set(...args)))
          return overlap === "interrupt with lost write reply" ? write.pipe(Effect.andThen(Effect.fail(new Error("lost reply")))) : write
        } })
        const result = resume().then(() => "ok", error => error.data?.code)
        const reserved = () => [...childInterrupts].some(event => event.sessionID === parent.sessionID)
        try {
          await waitUntil(() => writing, 600)
          assert.deepEqual(attempts, recognized ? [] : [saved.messageID])
          await h.emitUserInterrupt(parent.sessionID)
          await waitUntil(reserved, 600)
        } finally { release() }
        const outcome = await result
        await waitUntil(() => !reserved(), 600)
        await nextTurn()
        const paused = (await store.get(parent.id))!
        assert.deepEqual(h.prompts.slice(offset).map(row => row.sessionID), recognized ? [] : [parent.sessionID])
        assert.equal(outcome, "conflict")
        assert.deepEqual([paused.status, paused.autonomy?.phase, paused.runs[0]?.id, (await store.get(child.id))?.status],
          ["paused", "interrupted", runID, "paused"])
        assert.deepEqual(paused.pendingInstruction, saved)
        assert.equal(await link(), "blocked")
        assert.equal([...h.automations.values()].some(rule => rule.sessionID === parent.sessionID), false)
        if (overlap === "interrupt then reload") {
          await h.dispose()
          const peer = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
            storageData: h.storageData, sessions: h.sessions })
          try {
            await peer.callRpc("control", { missionID: root.id, action: "resume" })
            await nextTurn()
            assert.deepEqual(peer.prompts.map(row => row.sessionID), [child.sessionID])
            assert.deepEqual([(await store.get(parent.id))?.pendingInstruction, (await store.get(child.id))?.status], [undefined, "running"])
          } finally { await peer.dispose() }
          return
        }
        if (overlap !== "interrupt before publication") Object.assign(h.ctx.session, { context })
        await resume()
        await nextTurn()
        assert.deepEqual(attempts, recognized ? [] : [saved.messageID])
        assert.deepEqual(h.prompts.slice(offset).map(row => row.sessionID),
          recognized ? [child.sessionID] : [parent.sessionID, child.sessionID])
        const active = (await store.get(parent.id))!
        assert.deepEqual([active.status, active.runs[0]?.id, active.pendingInstruction, (await store.get(child.id))?.status],
          ["running", runID, undefined, "running"])
        return
      }
      if (overlap === "held") {
        const second = holdOpening(h)
        try {
          await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
          await second.waiting
          await assert.rejects(resume(), conflict)
        } finally { second.release() }
      } else {
        target = missionDocKey(store.projectToken, parent.id)
        await assert.rejects(resume())
        assert.ok(failures >= 2)
        target = ""
      }
      await nextTurn()
      const paused = (await store.get(parent.id))!
      assert.deepEqual([paused.status, paused.pendingInstruction, (await store.get(child.id))?.status],
        ["paused", before.pendingInstruction, "paused"])
      assert.deepEqual(h.prompts.slice(offset).map(row => row.sessionID), [])
      assert.equal(await link(), "blocked")
      assert.equal([...h.automations.values()].some(rule => rule.sessionID === parent.sessionID), false)
      await resume()
      assert.equal(await link(), "running")
      assert.deepEqual(h.prompts.slice(offset).map(row => row.sessionID), [parent.sessionID, child.sessionID])
      assert.equal((await store.get(parent.id))!.pendingInstruction, undefined)
      return
    }
    const attempts: Array<string | undefined> = []
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
      if (i.sessionID !== parent.sessionID) return prompt(i)
      attempts.push(i.id)
      if (overlap) return prompt(i).pipe(Effect.andThen(Effect.fail(new Error("lost"))))
      return attempts.length === 1 ? Effect.fail(new Error("refused")) : prompt(i)
    } })
    const offset = h.prompts.length
    if (overlap) {
      await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
      await waitUntil(() => h.prompts.length > offset)
      await delay(20)
      const pending = resume().then(() => true, () => false)
      await delay(30)
      assert.equal((await store.get(child.id))?.status, "paused")
      Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: before.pendingInstruction!.messageID }]) })
      assert.ok(await pending)
      assert.deepEqual(attempts, [before.pendingInstruction!.messageID])
      assert.deepEqual(h.prompts.slice(offset).map(p => p.sessionID), [parent.sessionID, child.sessionID])
      assert.equal((await store.get(parent.id))!.pendingInstruction, undefined)
      return
    }
    await assert.rejects(resume(), conflict)
    const paused = (await store.get(parent.id))!
    assert.deepEqual([paused.status, paused.pendingInstruction, (await store.get(child.id))?.status],
      ["paused", before.pendingInstruction, "paused"])
    assert.equal(h.prompts.length, offset)
    await resume()
    assert.deepEqual(attempts, Array(2).fill(before.pendingInstruction!.messageID))
    assert.deepEqual(h.prompts.slice(offset).map(p => p.sessionID), [parent.sessionID, child.sessionID])
    assert.equal((await store.get(parent.id))!.pendingInstruction, undefined)
  } finally { await h.dispose() }
})
