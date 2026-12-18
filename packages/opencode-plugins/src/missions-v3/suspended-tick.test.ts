import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate, setTimeout as delay } from "node:timers/promises"
import { Effect } from "effect"
import { conditionKey } from "./events"
import { withScheduleTickLock } from "./runtime-locks"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, suspendCalendar as suspend, tickArgs, waitUntil } from "./test-harness"
import { brief, daily, once } from "./test-suspended-tick"

for (const timing of ["before", "during", "after", "failed", "manual"]) {
  it(`zero: toggling the last rule preserves the ancestor's suspension (${timing})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const p = await h.callRpc("create", { ...brief, schedules: [daily] })
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, c.sessionID, id)
      const edit = (enabled: boolean) => h.callRpc("update", { missionID: p.id, schedules: [{ ...daily, enabled }] })
      const manual = timing === "manual"
      if (manual) await h.callRpc("control", { missionID: p.id, action: "pause" })
      else if (timing === "failed") await suspend(h, p.id)
      else await h.callRpc("update", { missionID: p.id, scheduleEnabled: false })
      if (timing !== "before") await edit(false)
      if (timing === "after" || manual) await edit(true)
      now += 60_000
      h.automations.delete(id)
      const result = await tick()
      if (manual) assert.equal(result.outcome, "skipped")
      else assert.equal(result.reason, "calendar-suspended")
      if (timing === "before") await edit(false)
      if (timing !== "after" && !manual) await edit(true)
      assert.equal(h.prompts.length, 0)
      await h.callRpc("control", { missionID: p.id, action: "resume" })
      await setImmediate()
      assert.equal((await tick()).outcome, "skipped")
      assert.deepEqual(h.prompts.map(row => row.text), manual ? [] : [once.prompt])
      if (!manual) await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
    } finally { await h.dispose() }
  })
}

it("calendar: confirms the reactivation write before releasing the deferred child exactly once", async () => {
  let now = 1_760_000_000_000
  const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now })
  try {
    const p = await h.callRpc("create", { ...brief, start: false })
    const root = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [daily] })
    const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [once] })
    const id = child.schedules[0].automationID, args = tickArgs(h, id)
    await h.callRpc("update", { missionID: root.id, scheduleEnabled: false })
    h.automations.delete(id)
    now += 60_000
    const tick = () => h.callTool("codenomad_mission_tick", args, child.sessionID, id)
    assert.equal((await tick()).reason, "calendar-suspended")
    const { set } = h.ctx.storage
    let writes = 0
    Object.assign(h.ctx.storage, { set: (...input: Parameters<typeof set>) => {
      if (!input[0].endsWith(`/${root.id}`) || ++writes !== 1) return set(...input)
      return set(...input).pipe(Effect.andThen(Effect.fail(new Error("lost acknowledgement"))))
    } })
    const saved = await h.callRpc("update", { missionID: root.id, title: "Released", scheduleEnabled: true })
    assert.equal(saved.status, "idle")
    assert.equal(writes, 1)
    assert.equal((await h.callRpc("document", { missionID: p.id })).mission.nodes[0].title, "Released")
    await waitUntil(() => h.prompts.length > 0, 700)
    assert.equal((await tick()).reason, "already-consumed")
    assert.deepEqual(h.prompts.map(row => row.text), [once.prompt])
    assert.equal(h.commands.length, 1)
  } finally { await h.dispose() }
})

for (const action of ["edit", "reload", "pause", "graceful", "replace failed", "replace manual"]) {
  it(`${action.startsWith("replace") ? "guarantees" : "integration"}: keeps a grandchild's verified one-shot only for calendar suspension (${action})`, async () => {
    let now = 1_760_000_000_000
    const options = { autonomous: true, skipStartupReconcile: true, now: () => now }
    let h = await createMockPluginHarness(options)
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const p = await h.callRpc("create", { ...brief, parentID: root.id })
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      const read = async (missionID: string) => (await h.callRpc("document", { missionID })).mission
      const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: root.id, scheduleEnabled })
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      assert.equal((await read(p.id)).autonomy.phase, "children")
      const manual = action === "pause" || action === "graceful" || action === "replace manual"
      if (manual) await h.callRpc("control", { missionID: root.id, action: "pause", graceful: action === "graceful" })
      else if (action === "replace failed") await suspend(h, root.id)
      else await edit(false)
      if (action.startsWith("replace")) {
        await h.callRpc("update", { missionID: root.id, scheduleEnabled: false, schedules: [{ ...daily, id: "replacement" }] })
        if (manual) assert.ok(!(await read(root.id)).calendarSuspended)
      }
      if (action === "reload") {
        const { sessions, storageData, automations } = h
        await h.dispose()
        h = await createMockPluginHarness({ ...options, sessions, storageData: structuredClone(storageData) })
        for (const [k, rule] of automations) h.automations.set(k, rule)
      }
      const count = h.prompts.length
      now += 60_000
      h.automations.delete(id)
      const tick = () => h.callTool("codenomad_mission_tick", args, c.sessionID, id)
      const result = await tick()
      assert.equal(h.prompts.length, count)
      const receipt = (await read(c.id)).deferredTicks?.[0]
      if (manual) {
        assert.equal(result.outcome, "skipped")
        assert.equal(receipt, undefined)
        return
      }
      assert.equal(result.reason, "calendar-suspended")
      assert.ok(receipt)
      assert.equal((await read(c.id)).runs.length, 0)
      assert.equal((await read(p.id)).autonomy.phase, "children")
      await edit(true)
      await waitUntil(() => h.prompts.length > count, 600)
      assert.equal((await tick()).reason, "already-consumed")
      assert.deepEqual(h.prompts.slice(count).map(p => p.text), [once.prompt])
      assert.equal((await read(c.id)).runs[0].id, receipt.runID)
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
      assert.equal((await read(p.id)).autonomy.turns, 1)
      assert.deepEqual(h.prompts.slice(count).map(p => p.sessionID), [c.sessionID, p.sessionID])
    } finally { await h.dispose() }
  })
}

for (const manual of [true, false]) {
  it(`join: removing a suspended calendar releases descendants only for manual conversion (${manual})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [once] })
      await suspend(h, root.id)
      now += 60_000
      const id = child.schedules[0].automationID
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)).reason, "calendar-suspended")
      const before = (await h.callRpc("document", { missionID: root.id })).mission
      const saved = await h.callRpc("update", { missionID: root.id, schedules: [], compact: true,
        expectedRevision: before.revision, ...(!manual ? { scheduleEnabled: false } : {}) })
      assert.equal(saved.status, manual ? "draft" : "paused")
      if (manual) {
        await waitUntil(() => h.prompts.length > 0)
        assert.deepEqual(h.prompts.map(p => p.text), [once.prompt])
      } else {
        await setImmediate()
        const stop = await h.callRpc("control", { missionID: root.id, action: "stop", expectedRevision: saved.revision })
        assert.equal(stop.mission.status, "stopped")
        const doc = (await h.callRpc("document", { missionID: child.id })).mission
        assert.deepEqual([doc.status, doc.runs.length, h.prompts.length, h.commands.length], ["stopped", 0, 0, 0])
      }
    } finally { await h.dispose() }
  })
}

for (const action of ["resume", "start", "detach", "move branch"]) {
  it(`admits the verified one-shot exactly once after ${action} releases the calendar`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const branch = action === "move branch" && await h.callRpc("create", { ...brief, parentID: root.id, start: false })
      const rule = action === "resume" ? { ...once, trigger: { type: "at", at: new Date(now + 60_000).toISOString() } } : once
      const child = await h.callRpc("create", { ...brief, parentID: branch ? branch.id : root.id, schedules: [rule] })
      const sid = child.sessionID, id = child.schedules[0].automationID
      const key = missionDocKey(projectTokenFor(child.projectID, child.projectCanonical), child.id)
      const read = () => h.storageData.get(key) as MissionDocV3
      const args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, sid, id)
      await suspend(h, root.id)
      assert.equal(read().status, "idle")
      now += 60_000
      // The one-shot can leave native inventory before its invocation returns.
      h.automations.delete(id)
      const blocked = await tick()
      assert.deepEqual(blocked, { outcome: "waiting", reason: "calendar-suspended" })
      assert.equal(read().schedules[0]?.lastTickAt, now)
      assert.equal(read().schedules[0]?.lastOutcome, "waiting")
      assert.equal((await tick()).reason, "already-consumed")
      assert.equal(read().runs.length, 0)
      assert.equal(h.commands.length + h.prompts.length, 0)
      now += 60_000
      if (branch) await h.callRpc("update", { missionID: branch.id, parentID: null })
      else if (action === "detach") await h.callRpc("update", { missionID: child.id, parentID: null })
      else await h.callRpc("control", { missionID: root.id, action })
      await waitUntil(() => h.prompts.some(p => p.sessionID === sid), 600)
      const saved = read()
      assert.equal(saved.status, "running")
      assert.equal(saved.runs[0]?.scheduleID, once.id)
      assert.equal(saved.schedules[0]?.lastRunID, saved.runs[0]?.id)
      assert.equal(saved.schedules[0]?.lastOutcome, "fired")
      assert.equal(saved.deferredTicks, undefined)
      assert.equal(h.commands.filter(c => c.sessionID === sid).length, 1)
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sid)
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      assert.equal((await tick()).outcome, "skipped")
      assert.equal(read().launches, 1)
      assert.equal(read().runs.length, 1)
      assert.deepEqual(h.prompts.filter(p => p.sessionID === sid).map(p => p.text), [once.prompt])
    } finally { await h.dispose() }
  })
}

for (const stage of ["admission", "startup", "parent publication", "goal receipt", "prompt delivery"]) {
  it(`recovers a single failed deferred one-shot read at ${stage}`, async () => {
    let now = 1_760_000_000_000, target = "", failed = false
    let inject = (_key: string) => false
    const failStorageGet = (key: string) => {
      if (failed || !inject(key)) return false
      failed = true
      return true
    }
    let h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now, failStorageGet,
      failSessionGet: sid => {
        if (sid === target) inject = id => id === key
        return false
      } })
    let key = ""
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [once] })
      const token = projectTokenFor(child.projectID, child.projectCanonical)
      key = missionDocKey(token, child.id)
      const id = child.schedules[0].automationID, args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, child.sessionID, id)
      await suspend(h, root.id)
      now += 60_000
      h.automations.delete(id)
      assert.equal((await tick()).reason, "calendar-suspended")
      const receipt = (h.storageData.get(key) as MissionDocV3).deferredTicks![0]!
      if (stage === "admission") target = child.sessionID
      if (stage === "parent publication") inject = id => id === missionDocKey(token, root.id)
        && (h.storageData.get(key) as MissionDocV3).status === "running"
      if (stage === "goal receipt") inject = id => id === key && h.commands.some(c => c.sessionID === child.sessionID)
      if (stage === "prompt delivery") inject = id => id === key && !!(h.storageData.get(key) as MissionDocV3).goal?.dispatchedAt
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      if (stage === "startup") {
        // Unload before the queued release can take the tick lock.
        await h.dispose()
        const { storageData, sessions } = h
        inject = id => id === key
        h = await createMockPluginHarness({ now: () => now, storageData: structuredClone(storageData), failStorageGet })
        for (const [sid, session] of sessions) h.sessions.set(sid, session)
      }
      await waitUntil(() => failed)
      await waitUntil(() => h.prompts.length > 0, 1000)
      assert.equal((await tick()).reason, "already-consumed")
      const saved = h.storageData.get(key) as MissionDocV3
      assert.equal(saved.deferredTicks, undefined)
      assert.deepEqual(saved.runs.map(r => r.id), [receipt.runID])
      assert.equal(saved.launches, 1)
      assert.deepEqual(h.prompts.map(p => p.text), [once.prompt])
      assert.equal(h.commands.filter(c => c.sessionID === child.sessionID).length, 1)
    } finally { await h.dispose() }
  })
}

for (const mode of ["retry", "restart", "edit"]) {
  it(`rechecks a deferred one-shot after an unavailable session read (${mode})`, async () => {
    let now = 1_760_000_000_000, target = "", failures = 0
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now,
      failSessionGet: sid => sid === target && (mode === "restart" || !failures) && ++failures > 0 })
    let active = h
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [once] })
      const id = child.schedules[0].automationID, args = tickArgs(h, id)
      const key = missionDocKey(projectTokenFor(child.projectID, child.projectCanonical), child.id)
      const read = () => active.storageData.get(key) as MissionDocV3
      const tick = () => active.callTool("codenomad_mission_tick", args, child.sessionID, id)
      const resume = () => active.callRpc("control", { missionID: root.id, action: "resume" })
      await suspend(h, root.id)
      now += 60_000
      h.automations.delete(id)
      assert.equal((await tick()).reason, "calendar-suspended")
      const receipt = read().deferredTicks![0]!
      target = child.sessionID
      await resume()
      await waitUntil(() => failures > 0)
      if (mode === "edit") {
        await h.callRpc("update", { missionID: child.id, schedules: [{ ...once, prompt: "Different" }] })
        await delay(500)
        assert.equal(read().deferredTicks, undefined)
        assert.equal(read().launches, 0)
        assert.equal(h.commands.length + h.prompts.length, 0)
        return
      }
      if (mode === "restart") {
        await delay(700)
        assert.equal(failures, 3)
        assert.deepEqual(read().deferredTicks, [receipt])
        assert.equal(h.prompts.length, 0)
        await h.dispose()
        active = await createMockPluginHarness({ now: () => now, storageData: structuredClone(h.storageData) })
        for (const [sid, session] of h.sessions) active.sessions.set(sid, session)
      }
      await waitUntil(() => active.prompts.length > 0, 1000)
      assert.equal((await tick()).reason, "already-consumed")
      await resume()
      await setImmediate()
      await withScheduleTickLock(projectTokenFor(child.projectID, child.projectCanonical), child.id, async () => {})
      assert.deepEqual(read().runs.map(r => r.id), [receipt.runID])
      assert.equal(read().deferredTicks, undefined)
      assert.equal(read().launches, 1)
      assert.deepEqual(active.prompts.map(p => p.text), [once.prompt])
    } finally { await active.dispose() }
  })
}

for (const revoke of [
  "pause", "stop", "edit", "disable", "replace", "session", "previous pass", "expired", "limit", "foreign owner", "registration",
]) {
  it(`revokes a blocked one-shot on ${revoke}`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [once] })
      const id = child.schedules[0].automationID
      const key = missionDocKey(projectTokenFor(child.projectID, child.projectCanonical), child.id)
      const read = () => h.storageData.get(key) as MissionDocV3
      if (revoke === "expired") h.storageData.set(key, { ...child, launchEndsAt: now + 90_000 })
      await suspend(h, root.id)
      now += 60_000
      assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)).outcome, "waiting")
      if (revoke === "pause" || revoke === "stop") {
        await h.callRpc("control", { missionID: child.id, action: revoke })
      } else if (revoke === "edit" || revoke === "disable" || revoke === "replace") {
        const change = revoke === "edit" ? { prompt: "New work" } : revoke === "disable" ? { enabled: false }
          : { trigger: { type: "at", at: "in 2 minutes" } }
        await h.callRpc("update", { missionID: child.id, schedules: [{ ...once, ...change }] })
      } else if (revoke === "foreign owner") {
        h.sessions.get(child.sessionID)!.metadata = { "codenomad.mission": { missionID: "different" } }
      } else if (revoke === "registration") {
        h.storageData.set(key, JSON.parse(JSON.stringify({ ...read(), schedules: [{ ...read().schedules[0], automationID: "new" }] })))
      } else {
        const change = revoke === "session" ? { sessionID: "different" } : revoke === "limit" ? { launchLimit: 0 }
          : revoke === "previous pass" ? { runs: [{ id: "other", trigger: "manual", startedAt: now, status: "completed" }] } : {}
        h.storageData.set(key, JSON.parse(JSON.stringify({ ...read(), ...change })))
      }
      now += 60_000
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      await setImmediate()
      await setImmediate()
      if (revoke === "expired" || revoke === "limit") {
        await waitUntil(() => read().status === "completed", 600)
        assert.equal(read().schedules[0]?.lastOutcome, "skipped")
      }
      if (["pause", "stop", "edit", "disable", "replace"].includes(revoke)) assert.equal(read().deferredTicks, undefined)
      assert.equal(read().runs.length, revoke === "previous pass" ? 1 : 0)
      assert.equal(h.prompts.length + h.commands.length, 0)
    } finally { await h.dispose() }
  })
}

for (const mode of ["sibling", "subfolder", "moved", "unknown", "missing receipt directory", "wrong origin"]) {
  it(`binds the deferred shell run to the original coordinator directory (${mode})`, async () => {
    let now = 1_760_000_000_000
    const origin = mode === "subfolder" ? "/repo/demo" : "/repo/demo/A"
    const other = mode === "subfolder" ? "/repo/demo/subdir" : "/repo/demo/B"
    const calls: string[] = []
    const options = { skipStartupReconcile: true, now: () => now,
      runShell: async (_command: string, cwd: string) => { calls.push(cwd); return { exitCode: 0, output: "Done" } } }
    const a = await createMockPluginHarness(options)
    const b = await createMockPluginHarness({ ...options, storageData: a.storageData })
    try {
      Object.assign(a.ctx.location, { directory: origin })
      Object.assign(b.ctx.location, { directory: other })
      const root = await a.callRpc("create", { ...brief, schedules: [daily] })
      const child = await a.callRpc("create", { ...brief, parentID: root.id,
        schedules: [{ ...once, kind: "shell", command: "synthetic" }] })
      for (const [id, session] of a.sessions) b.sessions.set(id, session)
      const sid = child.sessionID, id = child.schedules[0].automationID
      const key = missionDocKey(projectTokenFor(child.projectID, child.projectCanonical), child.id)
      const read = () => a.storageData.get(key) as MissionDocV3
      const session = a.sessions.get(sid)!
      assert.equal(session.location?.directory, origin)
      await suspend(a, root.id)
      now += 60_000
      if (mode === "wrong origin") session.location = { directory: other }
      const args = tickArgs(a, id)
      const decision = await a.callTool("codenomad_mission_tick", args, sid, id)
      if (mode === "wrong origin") {
        assert.equal(decision.outcome, "skipped")
        session.location = { directory: origin }
      } else assert.equal(decision.outcome, "waiting")
      if (mode === "moved") session.location = { directory: other }
      if (mode === "unknown") delete session.location
      if (mode === "missing receipt directory") {
        const prior = JSON.parse(JSON.stringify(read()))
        delete prior.deferredTicks[0].directory
        a.storageData.set(key, prior)
      }
      assert.deepEqual(calls, [])
      await b.callRpc("control", { missionID: root.id, action: "resume" })
      await setImmediate()
      // Drain the same tick lock after the release, without sending a new tick.
      await withScheduleTickLock(projectTokenFor(child.projectID, child.projectCanonical), child.id, async () => {})
      const allowed = mode === "sibling" || mode === "subfolder"
      assert.deepEqual(calls, allowed ? [origin] : [])
      assert.equal(read().launches, allowed ? 1 : 0)
      assert.equal(read().runs.length, allowed ? 1 : 0)
      assert.equal((await b.callRpc("document", { missionID: child.id })).mission.status, "idle")
    } finally { await b.dispose(); await a.dispose() }
  })
}

it("claims one shell run when two releases race, and never starts under a second suspended ancestor", async () => {
  let now = 1_760_000_000_000, calls = 0, release!: () => void
  const hold = new Promise<void>(resolve => { release = resolve })
  const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now,
    runShell: async () => { calls++; await hold; return { exitCode: 0, output: "Done" } } })
  try {
    const root = await h.callRpc("create", { ...brief, schedules: [daily] })
    const branch = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [daily] })
    const child = await h.callRpc("create", { ...brief, parentID: branch.id,
      schedules: [{ ...once, kind: "shell", command: "synthetic" }] })
    const id = child.schedules[0].automationID
    const args = tickArgs(h, id)
    const tick = () => h.callTool("codenomad_mission_tick", args, child.sessionID, id)
    await suspend(h, branch.id)
    await suspend(h, root.id)
    now += 60_000
    assert.equal((await tick()).outcome, "waiting")
    await h.callRpc("control", { missionID: child.id, action: "resume" })
    await setImmediate()
    assert.equal(calls, 0)
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    await waitUntil(() => calls > 0, 600)
    release()
    assert.equal((await tick()).reason, "already-consumed")
    const { mission } = await h.callRpc("document", { missionID: child.id })
    assert.equal(calls, 1)
    assert.equal(mission.runs.length, 1)
    assert.equal(mission.runs[0].status, "completed")
    assert.equal(h.prompts.length + h.commands.length, 0)
  } finally { release(); await h.dispose() }
})

it("preserves the verified condition and its original summary until the run is claimed", async () => {
  let now = 1_760_000_000_000, checks = 0
  const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now,
    runGit: async () => (++checks === 1 ? "b" : "c").repeat(40) })
  try {
    const root = await h.callRpc("create", { ...brief, schedules: [daily] })
    const condition = { kind: "branch-commits" as const, ref: "refs/heads/main" }
    const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [{ ...once, conditions: [condition] }] })
    const key = missionDocKey(projectTokenFor(child.projectID, child.projectCanonical), child.id)
    const read = () => h.storageData.get(key) as MissionDocV3
    const checkpoint = { key: conditionKey(condition), kind: condition.kind, fingerprint: "a".repeat(40), updatedAt: now }
    h.storageData.set(key, { ...child, schedules: [{ ...child.schedules[0], checkpoints: [checkpoint] }] })
    const id = child.schedules[0].automationID
    await suspend(h, root.id)
    now += 60_000
    assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)).outcome, "waiting")
    assert.deepEqual(read().schedules[0]?.checkpoints, [checkpoint])
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    await waitUntil(() => h.prompts.length === 1, 600)
    assert.equal(checks, 1)
    assert.match(h.prompts[0]!.text, /Event: Branch refs\/heads\/main moved to bbbbbbbbbb/)
    assert.equal(read().schedules[0]?.checkpoints?.[0]?.fingerprint, "b".repeat(40))
  } finally { await h.dispose() }
})

for (const mode of ["no tick", "early", "wrong caller", "wrong generation"]) {
  it(`never infers a launch from a past date on calendar resume (${mode})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [once] })
      const id = child.schedules[0].automationID
      const args = tickArgs(h, id)
      await suspend(h, root.id)
      if (mode !== "early") now += 60_000
      if (mode !== "no tick") {
        const tick = await h.callTool("codenomad_mission_tick", mode === "wrong generation" ? { ...args, generation: 99 } : args,
          child.sessionID, mode === "wrong caller" ? "aut_old" : id)
        assert.equal(tick.outcome, "skipped")
      }
      now += 60_000
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      await setImmediate()
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.status, "idle")
      assert.equal(mission.schedules[0].lastTickAt, undefined)
      assert.equal(mission.runs.length + h.commands.length + h.prompts.length, 0)
    } finally { await h.dispose() }
  })
}
