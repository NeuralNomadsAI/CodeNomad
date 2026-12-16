import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate, setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { conditionKey } from "./events"
import { withScheduleTickLock } from "./runtime-locks"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, suspendCalendar as suspend, tickArgs, waitUntil, type MockHarness } from "./test-harness"

const brief = { title: "Check", objective: "Verify" }
const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }
const once = { ...daily, id: "once", kind: "prompt", prompt: "Check the release", trigger: { type: "at", at: "in 1 minute" } }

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

for (const resume of ["edit", "control"]) {
  it(`closure: a revoked deferred tick releases the link when the child resumes (${resume})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const p = await h.callRpc("create", { ...brief, parentID: root.id })
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [once] })
      const read = async (missionID: string) => (await h.callRpc("document", { missionID })).mission
      const edit = (missionID: string, scheduleEnabled: boolean) => h.callRpc("update", { missionID, scheduleEnabled })
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, c.sessionID, id)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      assert.deepEqual((await read(p.id)).autonomy.waiting, [c.id])
      await edit(root.id, false)
      now += 60_000
      h.automations.delete(id)
      assert.equal((await tick()).reason, "calendar-suspended")
      await edit(c.id, false)
      assert.equal((await read(c.id)).deferredTicks, undefined)
      assert.equal((await read(p.id)).autonomy.turns, 0)
      await edit(root.id, true)
      await waitUntil(() => h.prompts.length === 2)
      if (resume === "edit") await edit(c.id, true)
      else await h.callRpc("control", { missionID: c.id, action: "resume" })
      assert.equal((await tick()).outcome, "skipped")
      const child = await read(c.id), rule = child.schedules[0], parent = await read(p.id)
      assert.deepEqual([child.launches, child.runs.length, rule.lastTickAt, rule.lastOutcome], [0, 0, now, "skipped"])
      assert.deepEqual([parent.nodes[0].status, parent.autonomy.turns], ["failed", 1])
      assert.deepEqual(h.prompts.map(row => row.sessionID), [p.sessionID, p.sessionID])
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, p.sessionID)
      assert.equal((await read(p.id)).status, "completed")
    } finally { await h.dispose() }
  })
}

for (const prior of ["none", "completed", "failed"]) {
  it(`closure: a new countdown reopens only a failure without an admitted pass (${prior})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const p = await h.callRpc("create", brief)
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [once], start: prior !== "none" })
      const parent = async () => (await h.callRpc("document", { missionID: p.id })).mission
      const finish = (sid: string, outcome = "completed") => h.callTool("mission_report", { outcome, summary: "Result" }, sid)
      if (prior !== "none") await finish(c.sessionID, prior)
      await h.callRpc("control", { missionID: c.id, action: "pause" })
      now += 60_001
      await h.callRpc("control", { missionID: c.id, action: "resume" })
      assert.equal((await parent()).nodes[0].status, prior === "none" ? "failed" : prior)
      const next = await h.callRpc("update", { missionID: c.id, schedules: [{ ...once, trigger: { type: "at", at: "in 2 minutes" } }] })
      const link = (await parent()).nodes[0]
      assert.deepEqual([link.status, link.summary], prior === "none" ? ["ready", undefined] : [prior, "Result"])
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, p.sessionID)
      assert.equal(wait.waitingForChildren, prior === "none")
      now += 120_000
      const id = next.schedules[0].automationID, args = tickArgs(h, id)
      h.automations.delete(id)
      const tick = () => h.callTool("codenomad_mission_tick", args, c.sessionID, id)
      assert.equal((await tick()).outcome, "fired")
      assert.equal((await parent()).nodes[0].status, "running")
      await finish(c.sessionID)
      assert.equal((await tick()).outcome, "skipped")
      assert.equal((await parent()).autonomy.turns, Number(prior === "none"))
      await finish(p.sessionID)
      assert.equal((await parent()).status, "completed")
    } finally { await h.dispose() }
  })
}

for (const path of ["control", "edit", "rule", "rule with sibling"]) {
  it(`expiry: reactivating a missed one-shot publishes its link before the parent finishes (${path})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const individual = path.startsWith("rule"), remaining = path === "rule with sibling"
      const parent = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: parent.id, schedules: individual ? [once, daily] : [once] })
      const read = async (missionID: string) => (await h.callRpc("document", { missionID })).mission
      const id = child.schedules[0].automationID, args = tickArgs(h, id)
      if (individual) {
        const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, parent.sessionID)
        assert.ok(wait.waitingForChildren)
      }
      const toggle = (enabled: boolean) => path === "control"
        ? h.callRpc("control", { missionID: child.id, action: enabled ? "resume" : "pause" })
        : h.callRpc("update", { missionID: child.id, ...(individual
          ? { schedules: [{ ...once, enabled }, ...(!enabled || remaining ? [daily] : [])] }
          : { scheduleEnabled: enabled }) })
      await toggle(false)
      assert.equal((await read(parent.id)).autonomy.turns, 0)
      now += 60_001
      await toggle(true)
      const saved = await read(child.id), p = await read(parent.id)
      assert.deepEqual([saved.status, saved.launches, saved.runs.length, h.automations.size], ["idle", 0, 0, Number(remaining)])
      assert.deepEqual([saved.schedules[0].automationID, saved.schedules[0].lastTickAt], [undefined, undefined])
      assert.deepEqual([p.nodes[0].status, p.autonomy.turns], [remaining ? "ready" : "failed", Number(individual && !remaining)])
      assert.equal((await h.callTool("codenomad_mission_tick", args, child.sessionID, id)).outcome, "skipped")
      const finish = (sid: string) => h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sid)
      if (remaining) {
        const other = saved.schedules[1].automationID
        assert.equal((await h.callTool("codenomad_mission_tick", tickArgs(h, other), child.sessionID, other)).outcome, "fired")
        await finish(child.sessionID)
      }
      assert.equal((await read(parent.id)).autonomy.turns, Number(individual))
      await finish(parent.sessionID)
      assert.equal((await read(parent.id)).status, "completed")
    } finally { await h.dispose() }
  })
}

for (const date of ["absolute", "relative", "checkpoint", "shell", "shell launch", "deferred", "absolute without receipt", "past sibling"]) {
  const shell = date.startsWith("shell")
  const sibling = shell || ["checkpoint", "deferred", "past sibling"].includes(date)
  const group = date === "shell launch" ? "availability" : date === "past sibling" ? "invariants" : sibling ? "contract" : date === "absolute without receipt" ? "guarantees" : "calendar"
  it(`${group}: retires a withdrawn one-shot that expires before an edit is refused (${date})`, async () => {
    let now = 1_760_000_000_000
    const commands: string[] = []
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now,
      runShell: async command => { commands.push(command); return { exitCode: 0, output: "Done" } },
      runGit: async () => "a".repeat(40) })
    try {
      const root = date === "deferred" && await h.callRpc("create", { ...brief, schedules: [daily] })
      const p = await h.callRpc("create", { ...brief, parentID: root ? root.id : null })
      const trigger = date.startsWith("absolute") ? { type: "at", at: new Date(now + 60_000).toISOString() } : once.trigger
      const other = shell ? { ...daily, kind: "shell", command: "echo test" }
        : { ...once, id: "first", trigger: { type: "at", at: new Date(now + (date === "past sibling" ? -1 : 1_000)).toISOString() },
          ...(date === "checkpoint" ? { conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] } : {}) }
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [{ ...once, trigger }, ...(sibling ? [other] : [])] })
      const old = c.schedules[0].automationID, args = tickArgs(h, old)
      const read = async (missionID: string) => (await h.callRpc("document", { missionID })).mission
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      assert.equal((await read(p.id)).autonomy.phase, "children")
      if (date === "absolute without receipt") {
        const key = missionDocKey(projectTokenFor(c.projectID, c.projectCanonical), c.id)
        const doc = h.storageData.get(key) as MissionDocV3
        h.storageData.set(key, JSON.parse(JSON.stringify({ ...doc, schedules: [{ ...once, trigger }] })))
      }
      if (root) await h.callRpc("update", { missionID: root.id, scheduleEnabled: false })
      now += 59_999
      if (date === "checkpoint" || date === "deferred") {
        const first = c.schedules[1].automationID, input = tickArgs(h, first)
        h.automations.delete(first)
        const result = await h.callTool("codenomad_mission_tick", input, c.sessionID, first)
        assert.equal(result.reason, root ? "calendar-suspended" : "conditions-unchanged")
        assert.equal((await read(c.id)).schedules[1].enabled, true)
        assert.equal((await read(p.id)).autonomy.phase, "children")
      }
      const { set } = h.ctx.storage
      let failed = false
      Object.assign(h.ctx.storage, { set: (...input: Parameters<typeof set>) => {
        if (failed || !input[0].endsWith(`/${c.id}`)) return set(...input)
        failed = true
        assert.ok(!h.automations.has(old))
        now += 2
        return Effect.fail(new Error("refused edit"))
      } })
      await assert.rejects(h.callRpc("update", { missionID: c.id, schedules: [sibling && date !== "past sibling" ? other : daily] }), /refused edit/)
      const saved = await read(c.id)
      assert.equal(saved.schedules[0].automationID, undefined)
      assert.equal(saved.schedules[0].lastOutcome, "failed")
      assert.equal(saved.schedules[0].lastTickAt, undefined)
      assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID, old)).outcome, "skipped")
      assert.deepEqual([h.automations.size, saved.launches, saved.runs.length], [shell ? 1 : 0, 0, 0])
      const parent = await read(p.id)
      if (shell) {
        assert.equal(saved.status, "idle")
        const id = saved.schedules[1].automationID
        assert.ok(h.automations.has(id))
        assert.deepEqual(commands, [])
        assert.deepEqual([parent.nodes[0].status, parent.autonomy.turns], ["failed", 1])
        if (date === "shell launch") {
          now += 86_400_000
          const result = await h.callTool("codenomad_mission_tick", tickArgs(h, id), c.sessionID, id)
          assert.equal(result.outcome, "fired")
          assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID, old)).outcome, "skipped")
          assert.deepEqual(commands, ["echo test"])
          const next = await read(c.id), link = await read(p.id)
          assert.deepEqual([next.status, next.launches, next.runs[0].id], ["idle", 1, result.runID])
          assert.deepEqual([link.nodes[0].status, link.autonomy.turns], ["completed", 1])
        }
      }
      if (root) {
        assert.equal(saved.status, "idle")
        assert.equal(parent.autonomy.turns, 0)
        await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
        await waitUntil(() => h.prompts.some(row => row.sessionID === c.sessionID))
        assert.equal((await read(c.id)).launches, 1)
        return
      }
      if (date === "checkpoint") assert.equal(saved.schedules[1].checkpoints.length, 1)
      assert.deepEqual([parent.nodes[0].status, parent.autonomy.turns], ["failed", 1])
      assert.deepEqual(h.prompts.map(row => row.sessionID), [p.sessionID, p.sessionID])
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, p.sessionID)
      assert.equal((await read(p.id)).status, "completed")
    } finally { await h.dispose() }
  })
}

for (const mode of ["rename", "generation only", "deferred", "early", "prompt", "kind", "condition", "trigger", "deadline", "wrong generation", "wrong id"]) {
  it(`delivery: a countdown fires during a sibling withdrawal through mission.manage (${mode})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const root = mode === "deferred" && await h.callRpc("create", { ...brief, schedules: [daily] })
      const p = await h.callRpc("create", { ...brief, parentID: root ? root.id : null })
      const manage = (input: Record<string, unknown>) => h.callTool("mission_manage", input, p.sessionID)
      const initial = await manage({ action: "create", ...brief, schedules: mode === "generation only" ? [daily] : [once, daily] })
      const c = mode === "generation only"
        ? await manage({ action: "update", missionID: initial.id, schedules: [once, daily] }) : initial
      const key = missionDocKey(projectTokenFor(c.projectID, c.projectCanonical), c.id)
      const child = () => h.storageData.get(key) as MissionDocV3
      const parent = async () => (await h.callRpc("document", { missionID: p.id })).mission
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      assert.deepEqual((await parent()).autonomy.waiting, [c.id])
      if (root) await h.callRpc("update", { missionID: root.id, scheduleEnabled: false })
      const [original, sibling] = child().schedules
      const id = original!.automationID!, args = tickArgs(h, id)
      if (mode === "generation only") assert.ok(original!.generation)
      if (mode === "deadline") Object.assign(h.automations.get(id)!, { nextDueAt: DateTime.makeUnsafe(original!.oneShotDueAt! - 1) })
      const tick = () => h.callTool("codenomad_mission_tick",
        mode === "wrong generation" ? { ...args, generation: 42 } : args, c.sessionID,
        mode === "generation only" ? undefined : mode === "wrong id" ? "another" : id)
      const api = h.ctx.experimental.automation, remove = api.delete
      let pending: Promise<any> | undefined, observed = ""
      Object.assign(api, { delete: (i: Parameters<typeof remove>[0]) => i.automationID !== sibling!.automationID
        ? remove(i) : remove(i).pipe(Effect.tap(() => Effect.promise(async () => {
          now = original!.oneShotDueAt! - Number(mode === "early")
          if (mode !== "early") h.automations.delete(id)
          pending = tick()
          await setImmediate()
          observed = child().schedules[0]!.name
          now += 500
        }))) })
      const change = mode === "prompt" ? { prompt: "New work" } : mode === "kind" ? { kind: "mission" }
        : mode === "condition" ? { conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] }
        : mode === "trigger" ? { trigger: { type: "at", at: "in 2 minutes" } } : {}
      const edited = await manage({ action: "update", missionID: c.id, expectedRevision: c.revision,
        schedules: [{ ...once, name: "Renamed", ...change }] })
      assert.equal(observed, original!.name)
      assert.equal(edited.schedules.length, 1)
      assert.ok(pending)
      const result = await pending
      const current = child().schedules[0]!
      assert.equal(current.name, "Renamed")
      const obsolete = ["prompt", "kind", "condition"].includes(mode)
      if (mode === "deadline") assert.equal(current.oneShotDueAt, original!.oneShotDueAt! - 1)
      else if (obsolete) {
        assert.equal(result.reason, "schedule-changed")
        assert.equal(current.oneShotDueAt, original!.oneShotDueAt)
        assert.equal(current.automationID, undefined)
        assert.equal(current.lastTickAt, undefined)
        assert.equal((await tick()).outcome, "skipped")
        const saved = await parent()
        assert.deepEqual([child().launches, child().runs.length, saved.nodes[0].status, saved.autonomy.turns], [0, 0, "failed", 1])
        assert.deepEqual(h.prompts.map(row => row.sessionID), [p.sessionID, p.sessionID])
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, p.sessionID)
        assert.equal((await parent()).status, "completed")
        return
      } else if (mode !== "trigger") {
        assert.deepEqual([current.automationID, current.generation, current.oneShotDueAt],
          [id, original!.generation, original!.oneShotDueAt])
      }
      if (root) {
        assert.equal(result.reason, "calendar-suspended")
        assert.equal(child().deferredTicks?.[0]?.receivedAt, original!.oneShotDueAt)
        await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
        await waitUntil(() => h.prompts.some(row => row.sessionID === c.sessionID))
        assert.equal(child().schedules[0]!.lastTickAt, original!.oneShotDueAt)
      } else if (mode === "early") {
        assert.equal(result.reason, "not-due")
        assert.equal(current.lastTickAt, undefined)
        assert.equal((await tick()).outcome, "fired")
      } else if (mode === "rename" || mode === "generation only") {
        assert.equal(result.outcome, "fired")
        assert.equal(child().runs[0]?.id, result.runID)
      } else {
        assert.equal(result.outcome, "skipped")
        assert.deepEqual([child().launches, current.lastTickAt, h.prompts.length], [0, undefined, 1])
        return
      }
      assert.equal((await tick()).reason, "already-consumed")
      assert.deepEqual([child().launches, (await parent()).autonomy.turns], [1, 0])
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
      assert.equal((await parent()).autonomy.turns, 1)
      assert.deepEqual(h.prompts.map(row => row.sessionID), [p.sessionID, c.sessionID, p.sessionID])
      assert.equal(h.prompts[1]!.text, once.prompt)
    } finally { await h.dispose() }
  })
}

for (const mode of ["listed", "queued", "duplicate"]) {
  it(`release: a stale dispatch leaves authority to the live countdown or another verified caller (${mode})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const p = await h.callRpc("create", brief)
      const manage = (input: Record<string, unknown>) => h.callTool("mission_manage", input, p.sessionID)
      const c = await manage({ action: "create", ...brief, schedules: [once, daily] })
      const token = projectTokenFor(c.projectID, c.projectCanonical)
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, c.sessionID, id)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      const api = h.ctx.experimental.automation, remove = api.delete
      let first!: ReturnType<typeof tick>, second: ReturnType<typeof tick> | undefined
      Object.assign(api, { delete: (i: Parameters<typeof remove>[0]) => remove(i).pipe(Effect.tap(() => Effect.promise(async () => {
        now += 60_000
        if (mode !== "listed") h.automations.delete(id)
        first = tick()
        if (mode === "duplicate") second = tick()
        await setImmediate()
      }))) })
      await withScheduleTickLock(token, c.id, async () => {
        await manage({ action: "update", missionID: c.id, schedules: [{ ...once, prompt: "Published" }] })
        if (mode === "queued") { second = tick(); await setImmediate() }
      })
      assert.equal((await first).reason, "schedule-changed")
      if (mode === "listed") {
        assert.ok(h.automations.delete(id))
        second = tick()
      }
      assert.equal((await second!).outcome, mode === "duplicate" ? "skipped" : "fired")
      if (mode !== "duplicate") {
        assert.deepEqual(h.prompts.slice(1).map(row => row.text), ["Published"])
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
      }
      const saved = (await h.callRpc("document", { missionID: p.id })).mission
      assert.deepEqual([saved.nodes[0].status, saved.autonomy.turns], [mode === "duplicate" ? "failed" : "completed", 1])
      assert.equal(h.prompts.filter(row => row.sessionID === c.sessionID).length, Number(mode !== "duplicate"))
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, p.sessionID)
    } finally { await h.dispose() }
  })
}

for (const mode of ["rename", "rename twice", "rename during release", "content", "condition"]) {
  it(`release: editing a deferred countdown through mission.manage preserves only its original decision (${mode})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const p = await h.callRpc("create", { ...brief, parentID: root.id })
      const manage = (input: Record<string, unknown>) => h.callTool("mission_manage", input, p.sessionID)
      const c = await manage({ action: "create", ...brief, schedules: [once] })
      const token = projectTokenFor(c.projectID, c.projectCanonical)
      const read = (id: string) => h.storageData.get(missionDocKey(token, id)) as MissionDocV3
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, c.sessionID, id)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      await h.callRpc("update", { missionID: root.id, scheduleEnabled: false })
      now += 60_000
      h.automations.delete(id)
      assert.equal((await tick()).reason, "calendar-suspended")
      const receipt = read(c.id).deferredTicks![0]!
      const edit = (name: string) => manage({ action: "update", missionID: c.id, schedules: [
        { ...once, name, ...(mode === "content" ? { prompt: "Replacement" } : {}),
          ...(mode === "condition" ? { conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] } : {}) },
      ] })
      const during = mode === "rename during release"
      let renamed = false
      if (during) {
        const { get } = h.ctx.session
        Object.assign(h.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
          if (input.sessionID !== c.sessionID || renamed) return get(input)
          renamed = true
          return Effect.promise(() => edit("Renamed")).pipe(Effect.andThen(get(input)))
        } })
      } else await edit("Renamed")
      if (mode === "rename twice") await edit("Final name")
      const retained = mode.startsWith("rename")
      assert.equal(read(c.id).deferredTicks?.[0]?.runID, retained ? receipt.runID : undefined)
      assert.equal(read(p.id).autonomy?.turns, 0)
      now += 120_000
      await h.callRpc("update", { missionID: root.id, scheduleEnabled: true })
      await setImmediate()
      await withScheduleTickLock(token, c.id, async () => {})
      assert.equal(renamed, during)
      assert.equal((await tick()).outcome, "skipped")
      assert.equal(read(c.id).deferredTicks, undefined)
      assert.equal(read(c.id).schedules[0]?.lastTickAt, receipt.receivedAt)
      if (retained) {
        assert.equal(read(c.id).runs[0]?.id, receipt.runID)
        assert.equal(read(p.id).autonomy?.turns, 0)
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
      }
      await waitUntil(() => read(p.id).autonomy?.turns === 1, 600)
      assert.equal(read(p.id).nodes[0]?.status, retained ? "completed" : "failed")
      assert.equal(read(c.id).launches, Number(retained))
      assert.deepEqual(h.prompts.filter(row => row.sessionID === c.sessionID).map(row => row.text), retained ? [once.prompt] : [])
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, p.sessionID)
      assert.equal(read(p.id).status, "completed")
    } finally { await h.dispose() }
  })
}

for (const mode of ["native tick", "no tick", "wrong id", "wrong generation", "early", "generation only", "no proof", "explicit zero", "implicit zero"]) {
  const edited = mode === "generation only" || mode === "no proof"
  const initial = mode.endsWith("zero")
  it(`${initial ? "proofs" : edited ? "links" : "receipts"}: distinguishes an in-flight one-shot from an expired withdrawal (${mode})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const created = await h.callRpc("create", { ...brief, schedules: [edited ? daily : once] })
      const m = edited ? await h.callRpc("update", { missionID: created.id, schedules: [once] }) : created
      const old = m.schedules[0].automationID, args = tickArgs(h, old)
      if (edited) assert.ok(args.generation)
      if (initial) assert.equal(args.generation, 0)
      const api = h.ctx.experimental.automation, { list, delete: remove } = api
      const { set } = h.ctx.storage
      let reads = 0, refused = false, delivered: Promise<any> | undefined
      const tick = () => h.callTool("codenomad_mission_tick", mode === "wrong generation" ? { ...args, generation: 99 }
        : mode === "no proof" || mode === "implicit zero" ? { missionID: m.id, scheduleID: once.id } : args,
        m.sessionID, edited || initial ? undefined : mode === "wrong id" ? "another" : old)
      Object.assign(api, {
        list: () => list().pipe(Effect.tap(() => Effect.promise(async () => {
          if (++reads !== 2) return
          now += mode === "early" ? 59_999 : 60_000
          if (mode === "no tick") return
          h.automations.delete(old)
          delivered = tick()
          await setImmediate()
        }))),
        delete: (i: Parameters<typeof remove>[0]) => h.automations.has(i.automationID)
          ? remove(i) : Effect.fail(new Error("already dispatched")),
      })
      Object.assign(h.ctx.storage, { set: (...input: Parameters<typeof set>) => {
        if (refused || !input[0].endsWith(`/${m.id}`)) return set(...input)
        refused = true
        now += 10
        return Effect.fail(new Error("refused edit"))
      } })
      await assert.rejects(h.callRpc("update", { missionID: m.id, schedules: [] }), /refused edit/)
      const accepted = mode === "native tick" || mode === "generation only" || mode === "explicit zero"
      if (delivered) assert.equal((await delivered).outcome, accepted ? "fired" : "skipped")
      assert.equal((await tick()).outcome, "skipped")
      const saved = (await h.callRpc("document", { missionID: m.id })).mission
      assert.equal(saved.status, accepted ? "running" : "failed")
      assert.equal(saved.launches, Number(accepted))
      assert.deepEqual(h.prompts.map(row => row.text), accepted ? [once.prompt] : [])
    } finally { await h.dispose() }
  })
}

for (const fault of ["applied", "refused", "sibling"]) {
  it(`verified: disabling a child's last launch rechecks its autonomous parent after a lost reply (${fault})`, async () => {
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
    try {
      const p = await h.callRpc("create", brief)
      const extra = fault === "sibling" ? [once] : []
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [daily, ...extra] })
      const read = async (id: string) => (await h.callRpc("document", { missionID: id })).mission
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      assert.equal((await read(p.id)).autonomy.phase, "children")
      const { set } = h.ctx.storage
      let writes = 0
      Object.assign(h.ctx.storage, { set: (...input: Parameters<typeof set>) => {
        if (!input[0].endsWith(`/${c.id}`) || ++writes !== 1) return set(...input)
        const failure = Effect.fail(new Error("lost edit reply"))
        return fault === "refused" ? failure : set(...input).pipe(Effect.andThen(failure))
      } })
      const edit = () => h.callRpc("update", { missionID: c.id, expectedRevision: c.revision,
        schedules: [{ ...daily, enabled: false }, ...extra] })
      const reply = await edit().catch(() => undefined)
      const child = await read(c.id), parent = await read(p.id)
      assert.equal(child.schedules[0].enabled, fault === "refused")
      assert.equal(child.status, "idle")
      assert.equal(parent.autonomy.phase, fault === "applied" ? "working" : "children")
      assert.equal(parent.autonomy.turns, Number(fault === "applied"))
      if (fault === "applied") {
        assert.equal(reply?.revision, c.revision + 1)
        assert.equal(writes, 1)
      }
      if (fault === "refused") assert.equal(reply, undefined)
      await assert.rejects(edit(), /revision conflict/)
      assert.deepEqual(h.prompts.map(row => row.sessionID), fault === "applied" ? [p.sessionID, p.sessionID] : [p.sessionID])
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

for (const deferred of [false, true]) for (const active of [false, true]) {
  it(`proofs: a scheduled autonomous opening respects a manual Goal (deferred: ${deferred}, active: ${active})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const p = await h.callRpc("create", { ...brief, schedules: [daily] })
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [once],
        profiles: { coordinator: { agent: "build", model: { providerID: "demo", id: "work" } } } })
      const sid = c.sessionID, session = h.sessions.get(sid)!
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, sid, id)
      if (deferred) await h.callRpc("update", { missionID: p.id, scheduleEnabled: false })
      now += 60_000
      h.automations.delete(id)
      if (deferred) assert.equal((await tick()).reason, "calendar-suspended")
      session.agent = "plan"
      session.model = { providerID: "demo", id: "manual" }
      const manual = { id: "other", status: "active" as const, objective: "Independent", boot: "boot", rounds: 1, maxRounds: 20, updatedAt: now }
      if (active) h.goals.set(sid, manual)
      if (deferred) {
        await h.callRpc("update", { missionID: p.id, scheduleEnabled: true })
        await setImmediate()
        await withScheduleTickLock(projectTokenFor(c.projectID, c.projectCanonical), c.id, async () => {})
      } else await tick()
      assert.equal(h.commands.length, 0)
      assert.deepEqual(h.goals.get(sid), active ? manual : undefined)
      assert.deepEqual(h.prompts.map(row => row.text), active ? [] : [once.prompt])
      assert.deepEqual([session.agent, session.model.id], active ? ["plan", "manual"] : ["build", "work"])
      assert.equal((await tick()).reason, "already-consumed")
      const saved = (await h.callRpc("document", { missionID: c.id })).mission
      assert.equal(saved.runs[0].status, active ? "failed" : "running")
    } finally { await h.dispose() }
  })
}

for (const proof of ["one read", "two reads", "wrong directory", "foreign marker", "listed", "queued", "missing", "foreign caller", "inventory offline"]) {
  it(`settlement: only a deliverable one-shot keeps the parent waiting after release (${proof})`, async () => {
    let now = 1_760_000_000_000, target = "", reads = 0, offline = false
    const failures = proof === "one read" ? 1 : proof === "wrong directory" || proof === "foreign marker" ? 0 : 2
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now,
      failSessionGet: sid => sid === target && ++reads <= failures })
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const p = await h.callRpc("create", { ...brief, parentID: root.id })
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      const token = projectTokenFor(c.projectID, c.projectCanonical)
      const read = async (missionID: string) => (await h.callRpc("document", { missionID })).mission
      const edit = (scheduleEnabled: boolean) => h.callRpc("update", { missionID: root.id, scheduleEnabled })
      const tick = () => h.callTool("codenomad_mission_tick", args, c.sessionID, id)
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
      assert.deepEqual((await read(p.id)).autonomy.waiting, [c.id])
      await edit(false)
      now += 60_000
      target = c.sessionID
      if (proof !== "listed") h.automations.delete(id)
      if (proof === "wrong directory") h.sessions.get(target)!.location = { directory: "/repo/other" }
      if (proof === "foreign marker") h.sessions.get(target)!.metadata = { "codenomad.mission": { missionID: p.id } }
      const api = h.ctx.experimental.automation, list = api.list
      Object.assign(api, { list: (input: Parameters<typeof list>[0]) => offline && input?.sessionID === c.sessionID
        ? Effect.fail(new Error("offline")) : list(input) })
      offline = proof === "inventory offline"
      const deferred = proof === "one read"
      const during = proof === "queued"
      const legitimate = deferred || during || proof === "listed"
      let queued: ReturnType<typeof tick> | undefined
      if (proof === "foreign caller") {
        await assert.rejects(h.callTool("codenomad_mission_tick", args, p.sessionID, id), /owning Mission session/)
      } else if (proof !== "missing" && !during) {
        const result = await tick()
        assert.equal(result.reason, deferred ? "calendar-suspended" : "unverified-directory")
        assert.equal(reads, failures ? 2 : 1)
      }
      target = ""
      offline = false
      const before = await read(c.id)
      assert.equal(before.launches, 0)
      assert.equal(before.schedules[0].lastTickAt, deferred ? now : undefined)
      assert.equal(before.deferredTicks?.length ?? 0, Number(deferred))
      assert.equal((await read(p.id)).autonomy.turns, 0)
      await withScheduleTickLock(token, c.id, async () => {
        if (during) { queued = tick(); await setImmediate() }
        await edit(true)
        await setImmediate()
        await setImmediate()
        if (legitimate) assert.equal((await read(p.id)).autonomy.turns, 0)
      })
      if (queued) assert.equal((await queued).outcome, "fired")
      if (proof === "listed") {
        assert.ok(h.automations.delete(id))
        assert.equal((await tick()).outcome, "fired")
      }
      await withScheduleTickLock(token, c.id, async () => {})
      const child = await read(c.id)
      assert.equal(child.launches, Number(legitimate))
      assert.equal(child.deferredTicks, undefined)
      assert.equal((await tick()).outcome, "skipped")
      if (legitimate) {
        if (deferred) assert.equal(child.runs[0].id, before.deferredTicks[0].runID)
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, c.sessionID)
      }
      const parent = await read(p.id)
      assert.deepEqual([parent.nodes[0].status, parent.autonomy.turns], [legitimate ? "completed" : "failed", 1])
      assert.deepEqual(h.prompts.map(row => row.sessionID), legitimate ? [p.sessionID, c.sessionID, p.sessionID] : [p.sessionID, p.sessionID])
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, p.sessionID)
      assert.equal((await read(p.id)).status, "completed")
    } finally { await h.dispose() }
  })
}

for (const fault of ["one read", "persistent", "wrong directory"]) {
  it(`projection: verifies the tick directory before deferral (${fault})`, async () => {
    let now = 1_760_000_000_000, target = "", reads = 0
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now,
      failSessionGet: sid => sid === target && (++reads === 1 || fault === "persistent") })
    try {
      const root = await h.callRpc("create", { ...brief, schedules: [daily] })
      const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [once] })
      await suspend(h, root.id)
      now += 60_000
      target = child.sessionID
      if (fault === "wrong directory") h.sessions.get(target)!.location = { directory: "/repo/other" }
      const id = child.schedules[0].automationID
      const args = tickArgs(h, id)
      h.automations.delete(id)
      const result = await h.callTool("codenomad_mission_tick", args, target, id)
      assert.equal(result.reason, fault === "one read" ? "calendar-suspended" : "unverified-directory")
      assert.equal(reads, 2)
      target = ""
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      await setImmediate()
      await withScheduleTickLock(projectTokenFor(child.projectID, child.projectCanonical), child.id, async () => {})
      assert.deepEqual(h.prompts.map(row => row.text), fault === "one read" ? [once.prompt] : [])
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

for (const autonomous of [true, false]) for (const stage of ["parent", "goal", "text"]) {
  if (autonomous && stage === "goal") continue
  it(`join: direct one-shot survives one failed ${stage} read (autonomous: ${autonomous})`, async () => {
    let now = 1_760_000_000_000, key = "", parent = "", failed = false
    const h = await createMockPluginHarness({ autonomous, skipStartupReconcile: true, now: () => now,
      failStorageGet: id => {
        if (failed || !key) return false
        const child = h.storageData.get(key) as MissionDocV3
        if (child.status !== "running") return false
        failed = stage === "parent" ? id === parent : id === key && (stage === "goal"
          ? h.commands.some(cmd => cmd.sessionID === child.sessionID) : autonomous || !!child.goal?.dispatchedAt)
        return failed
      } })
    try {
      const p = await h.callRpc("create", { ...brief, start: false })
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [once] })
      const token = projectTokenFor(c.projectID, c.projectCanonical)
      key = missionDocKey(token, c.id)
      parent = missionDocKey(token, p.id)
      now += 60_000
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, c.sessionID, id)
      assert.equal((await tick()).outcome, "fired")
      assert.ok(failed)
      assert.equal((await tick()).reason, "already-consumed")
      assert.deepEqual(h.prompts.map(p => p.text), [once.prompt])
      assert.equal(h.commands.length, autonomous ? 0 : 1)
      assert.equal((h.storageData.get(parent) as MissionDocV3).nodes[0]?.status, "running")
      assert.equal((h.storageData.get(key) as MissionDocV3).launches, 1)
    } finally { await h.dispose() }
  })
}

for (const destination of ["active", "paused", "paused during registration"]) {
  it(`contract: moves and activates an imported draft from a suspended branch (${destination})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const source = await h.callRpc("create", { ...brief, schedules: [daily] })
      const target = await h.callRpc("create", { ...brief, schedules: [daily] })
      const draft = await h.callRpc("create", { ...brief, parentID: source.id, start: false })
      const key = missionDocKey(projectTokenFor(draft.projectID, draft.projectCanonical), draft.id)
      const { sessionID, ...imported } = h.storageData.get(key) as MissionDocV3
      h.storageData.set(key, JSON.parse(JSON.stringify(imported)))
      h.sessions.delete(sessionID!)
      const read = async (missionID: string) => (await h.callRpc("document", { missionID })).mission
      const pause = (missionID: string) => h.callRpc("update", { missionID, scheduleEnabled: false })
      await pause(source.id)
      if (destination === "paused") await pause(target.id)
      let staged = false
      const api = h.ctx.experimental.automation, { create } = api
      Object.assign(api, { create: (input: Parameters<typeof create>[0]) => create(input).pipe(Effect.tap(() =>
        Effect.promise(async () => {
          staged = true
          if (destination === "paused during registration") await pause(target.id)
        }))) })
      const edit = h.callRpc("update", { missionID: draft.id, expectedRevision: draft.revision,
        parentID: target.id, schedules: [once], scheduleEnabled: true })
      if (destination !== "active") {
        await assert.rejects(edit, /paused/)
        assert.equal(staged, destination === "paused during registration")
        assert.equal((await read(source.id)).nodes[0].childMissionID, draft.id)
        assert.equal((await read(target.id)).nodes.length, 0)
        assert.equal((await read(draft.id)).revision, draft.revision)
        assert.deepEqual([h.automations.size, h.sessions.size], [0, 2])
        return
      }
      const saved = await edit
      assert.deepEqual([saved.parentID, saved.rootID, saved.status, saved.revision], [target.id, target.id, "idle", draft.revision + 1])
      assert.equal((await read(source.id)).nodes.length, 0)
      const link = (await read(target.id)).nodes[0]
      assert.deepEqual([link.childMissionID, link.sessionID, link.status], [draft.id, saved.sessionID, "ready"])
      assert.equal(h.automations.get(saved.schedules[0].automationID)?.sessionID, saved.sessionID)
      const marker = h.sessions.get(saved.sessionID)!.metadata?.["codenomad.mission"] as { rootID: string }
      assert.equal(marker.rootID, target.id)
    } finally { await h.dispose() }
  })
}

for (const missing of [true, false, "deleted"]) for (const native of [true, false]) {
  it(`${missing === "deleted" ? "contract" : missing ? "joint" : "join"}: reactivation admits a due tick during registration (native: ${native}, missing: ${missing})`, async () => {
    let now = 1_760_000_000_000, release!: () => void, entered!: () => void
    const ready = new Promise<void>(resolve => { entered = resolve })
    const wait = new Promise<void>(resolve => { release = resolve })
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now })
    try {
      const c = await h.callRpc("create", { ...brief, schedules: [once] })
      await h.callRpc("update", { missionID: c.id, scheduleEnabled: false })
      if (missing) {
        const key = missionDocKey(projectTokenFor(c.projectID, c.projectCanonical), c.id)
        const { sessionID: _, ...doc } = h.storageData.get(key) as MissionDocV3
        if (missing === "deleted") h.sessions.delete(c.sessionID)
        h.storageData.set(key, JSON.parse(JSON.stringify({ ...doc, migrationCalendarDirectory: "/repo/demo",
          ...(missing === "deleted" ? { sessionID: c.sessionID } : {}) })))
      }
      const api = h.ctx.experimental.automation, { create } = api
      Object.assign(api, { create: (input: Parameters<typeof create>[0]) =>
        create(input).pipe(Effect.tap(() => Effect.promise(() => { entered(); return wait }))) })
      const edit = h.callRpc("update", { missionID: c.id, scheduleEnabled: true })
      await ready
      const id = [...h.automations.keys()][0]!, args = tickArgs(h, id)
      const sid = h.automations.get(id)!.sessionID!
      if (missing) assert.notEqual(sid, c.sessionID)
      now += 60_000
      const tick = () => h.callTool("codenomad_mission_tick", native ? { missionID: c.id, scheduleID: once.id } : args,
        sid, native ? id : undefined)
      const due = tick().catch(error => ({ outcome: error.message }))
      await setImmediate()
      release()
      await edit
      assert.equal((await due).outcome, "fired")
      assert.equal((await tick()).reason, "already-consumed")
      assert.deepEqual(h.prompts.map(p => p.text), [once.prompt])
      assert.equal(h.prompts[0]?.sessionID, sid)
      if (missing) await assert.rejects(h.callTool("codenomad_mission_tick", args, c.sessionID, id))
    } finally { release(); await h.dispose() }
  })
}

for (const concurrent of ["read", "report"]) {
  it(`join: a refused withdrawal never publishes a temporary revision during a concurrent ${concurrent}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const p = await h.callRpc("create", brief)
      const other = await h.callRpc("create", brief)
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [daily] })
      const read = async (missionID: string) => (await h.callRpc("document", { missionID })).mission
      const api = h.ctx.experimental.automation, { delete: remove } = api
      const original = c.schedules[0].automationID
      let observed: MissionDocV3 | undefined
      Object.assign(api, { delete: (i: Parameters<typeof remove>[0]) => i.automationID !== original ? remove(i)
        : Effect.promise(async () => {
          if (observed) return
          observed = await read(c.id)
          if (concurrent === "report") await h.callTool("mission_report", { outcome: "progress", summary: "Concurrent" }, p.sessionID)
        }).pipe(Effect.andThen(Effect.fail(new Error("refused")))) })
      await assert.rejects(h.callRpc("update", { missionID: c.id, parentID: other.id, title: "Bad",
        expectedRevision: c.revision, schedules: [{ ...daily, name: "Replacement" }] }))
      const after = await read(c.id)
      const fresh = await h.callRpc("update", { missionID: c.id, title: "Fresh", expectedRevision: after.revision })
      assert.ok(observed)
      await assert.rejects(h.callRpc("update", { missionID: c.id, notes: "stale", expectedRevision: observed.revision }))
      assert.deepEqual(observed, c)
      assert.deepEqual(after, c)
      assert.equal(fresh.revision, c.revision + 1)
      assert.deepEqual([...h.automations.keys()], [original])
      assert.equal((await read(p.id)).nodes[0].childMissionID, c.id)
      assert.equal((await read(other.id)).nodes.length, 0)
      if (concurrent === "report") assert.equal((await read(p.id)).reports.at(-1).summary, "Concurrent")
    } finally { await h.dispose() }
  })
}

for (const stage of ["report", "new pass"]) {
  it(`review: a skipped one-shot preserves the completed parent link after a ${stage}`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now })
    try {
      const p = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [once], start: stage === "report" })
      const token = projectTokenFor(child.projectID, child.projectCanonical)
      const id = child.schedules[0].automationID, args = tickArgs(h, id)
      now += 60_000
      let tick!: Promise<{ outcome: string }>
      await withScheduleTickLock(token, child.id, async () => {
        tick = h.callTool("codenomad_mission_tick", args, child.sessionID, id)
        await setImmediate()
        if (stage === "new pass") await h.callRpc("control", { missionID: child.id, action: "start" })
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
      })
      assert.equal((await tick).outcome, "skipped")
      const [link] = (await h.callRpc("document", { missionID: p.id })).mission.nodes
      assert.deepEqual([link.status, link.summary], ["completed", "Done"])
    } finally { await h.dispose() }
  })
}

for (const failures of [1, 2]) {
  it(`publication: a scheduled opening settles when the last coordinator scan is unavailable (${failures})`, async () => {
    let key = "", scans = 0, now = 1_760_000_000_000
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => now,
      failStorageScan: () => !!key && (h.storageData.get(key) as MissionDocV3).status === "running"
        && ++scans > 1 && scans <= failures + 1 })
    try {
      const c = await h.callRpc("create", { ...brief, schedules: [once] })
      key = missionDocKey(projectTokenFor(c.projectID, c.projectCanonical), c.id)
      const id = c.schedules[0].automationID, args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, c.sessionID, id)
      h.automations.delete(id)
      now += 60_000
      const result = await tick()
      key = ""
      assert.ok(scans >= 3)
      const saved = (await h.callRpc("document", { missionID: c.id })).mission
      assert.equal(result.outcome, failures === 1 ? "fired" : "failed")
      assert.equal(saved.runs.at(-1).status, failures === 1 ? "running" : "failed")
      assert.equal((await tick()).reason, "already-consumed")
      assert.deepEqual(h.prompts.map(row => row.text), failures === 1 ? [once.prompt] : [])
      assert.equal(h.commands.length, 0)
    } finally { await h.dispose() }
  })
}

for (const collision of ["original", "replacement", "other message"]) {
  it(`resume-boundary: only the armed Goal and exact message can complete a missed admission (${collision})`, async () => {
    let key = "", scans = 0, checks = 0
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      failStorageScan: () => !!key && (h.storageData.get(key) as MissionDocV3)?.goal?.status === "active" && ++scans <= 2 })
    try {
      const m = await h.callRpc("create", { ...brief, schedules: [daily] })
      const sid = m.sessionID, id = m.schedules[0].automationID
      key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
      const saved = () => h.storageData.get(key) as MissionDocV3
      const { prompt } = h.ctx.session
      const attempts: Array<string | undefined> = []
      Object.assign(h.ctx.session, {
        context: () => {
          checks++
          const pending = saved().pendingInstruction!
          return Effect.succeed([{ type: "user", id: collision === "original" ? pending.messageID : "other", text: pending.text }])
        },
        prompt: (i: Parameters<typeof prompt>[0]) => { attempts.push(i.id); return prompt(i) },
      })
      const result = await h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      assert.equal(scans, 2)
      const held = saved().pendingInstruction
      assert.ok(held && held.goalID === h.goals.get(sid)?.id && held.runID === result.runID)
      if (collision === "replacement") h.goals.set(sid, { ...h.goals.get(sid)!, id: "manual" })
      await waitUntil(() => checks > 0)
      await setImmediate()
      assert.deepEqual(attempts, collision === "other message" ? [held.messageID] : [])
      assert.deepEqual(saved().pendingInstruction, collision === "replacement" ? held : undefined)
      assert.equal(h.goals.get(sid)?.id, collision === "replacement" ? "manual" : held.goalID)
      assert.equal(h.commands.length, 1)
    } finally { await h.dispose() }
  })
}

for (const driver of ["refused", "manual", "armed", "autonomous"]) for (const fault of ["one read", "both reads", "lost reply"]) {
  it(`resume-boundary: settles only the admitted opening without repeating dispatch (${driver}, ${fault})`, async () => {
    let now = 1_760_000_000_000, key = "", commands = 0, failures = 0
    const limit = fault === "one read" ? 1 : fault === "both reads" ? 2 : 0
    const h: MockHarness = await createMockPluginHarness({ autonomous: driver === "autonomous", skipStartupReconcile: true,
      now: () => now, failGoalCommand: () => { commands++; return driver === "refused" },
      failStorageGet: id => {
        if (id !== key || failures >= limit) return false
        const doc = h.storageData.get(key) as MissionDocV3
        if (doc.status !== "running" || (driver === "refused" ? !commands : !doc.autonomy && doc.goal?.status !== "active")) return false
        failures++
        return true
      } })
    try {
      const m = await h.callRpc("create", { ...brief, schedules: [once] })
      const sid = m.sessionID, id = m.schedules[0].automationID, args = tickArgs(h, id)
      const manual = { id: "independent", objective: "Independent", status: "active" as const,
        rounds: 2, maxRounds: 20, boot: "boot_1", updatedAt: now }
      if (driver === "manual") h.goals.set(sid, manual)
      key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
      const { prompt } = h.ctx.session
      const attempts: Array<string | undefined> = []
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
        attempts.push(i.id)
        return fault === "lost reply" ? prompt(i).pipe(Effect.andThen(Effect.fail(new Error("lost reply")))) : prompt(i)
      } })
      const tick = () => h.callTool("codenomad_mission_tick", args, sid, id)
      h.automations.delete(id)
      now += 60_000
      const result = await tick()
      assert.equal(failures, limit)
      const saved = () => h.storageData.get(key) as MissionDocV3
      const held = saved().pendingInstruction
      if (driver === "armed" && limit === 2) {
        assert.ok(held && held.goalID === h.goals.get(sid)?.id && held.runID === result.runID)
        await waitUntil(() => !saved().pendingInstruction, 600)
        assert.deepEqual(attempts, [held.messageID])
      } else assert.equal(held, undefined)
      const failed = driver !== "armed" && fault !== "one read"
      assert.deepEqual([result.outcome, result.reason], failed ? ["failed", "not-delivered"] : ["fired", undefined])
      assert.deepEqual(saved().runs.map(r => [r.id, r.status]), [[result.runID, failed ? "failed" : "running"]])
      assert.equal(saved().schedules[0]?.lastOutcome, result.outcome)
      assert.equal((await tick()).reason, "already-consumed")
      assert.equal(saved().launches, 1)
      assert.equal(commands, Number(driver === "armed" || driver === "refused"))
      if (driver === "manual") assert.deepEqual(h.goals.get(sid), manual)
      assert.equal(attempts.length, Number(limit !== 2 || driver === "armed"))
      assert.deepEqual(h.prompts.map(p => p.text), attempts.map(() => once.prompt))
    } finally { await h.dispose() }
  })
}

for (const fault of ["one read", "both reads", "persistent", "lost reply"]) {
  it(`review: a direct autonomous one-shot settles without replaying delivery (${fault})`, async () => {
    let now = 1_760_000_000_000, key = "", failures = 0
    const h = await createMockPluginHarness({ autonomous: true, now: () => now, skipStartupReconcile: true,
      failStorageGet: id => id === key && (h.storageData.get(key) as MissionDocV3)?.status === "running"
        && failures < (fault === "one read" ? 1 : fault === "both reads" ? 2 : fault === "persistent" ? Infinity : 0) && !!++failures })
    try {
      const m = await h.callRpc("create", { ...brief, schedules: [once] })
      key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
      const id = m.schedules[0].automationID, args = tickArgs(h, id)
      const tick = () => h.callTool("codenomad_mission_tick", args, m.sessionID, id)
      if (fault === "lost reply") {
        const { prompt } = h.ctx.session
        Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) =>
          prompt(i).pipe(Effect.andThen(Effect.fail(new Error("lost acknowledgement")))) })
      }
      now += 60_000
      const result = await tick()
      assert.equal(result.outcome, fault === "one read" ? "fired" : "failed")
      assert.equal((await tick()).reason, "already-consumed")
      const saved = h.storageData.get(key) as MissionDocV3
      assert.deepEqual(saved.runs.map(r => r.status), [fault === "one read" ? "running" : "failed"])
      assert.equal(saved.launches, 1)
      assert.deepEqual(h.prompts.map(p => p.text), fault === "both reads" || fault === "persistent" ? [] : [once.prompt])
    } finally { await h.dispose() }
  })
}

for (const fault of ["second inventory", "old removal"]) {
  it(`review: a refused calendar move preserves both trees and the deferred receipt (${fault})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now })
    try {
      const p = await h.callRpc("create", { ...brief, schedules: [daily] })
      const other = await h.callRpc("create", brief)
      const c = await h.callRpc("create", { ...brief, parentID: p.id, schedules: [once, daily] })
      const [due, old] = c.schedules
      const args = tickArgs(h, due.automationID)
      await suspend(h, p.id)
      now += 60_000
      h.automations.delete(due.automationID)
      assert.equal((await h.callTool("codenomad_mission_tick", args, c.sessionID, due.automationID)).reason, "calendar-suspended")
      const before = structuredClone(h.storageData), rules = structuredClone(h.automations)
      const api = h.ctx.experimental.automation, { list, delete: remove } = api
      let reads = 0
      if (fault === "second inventory") Object.assign(api, { list: () => ++reads === 2 ? Effect.fail(new Error("offline")) : list() })
      else Object.assign(api, { delete: (i: Parameters<typeof remove>[0]) => i.automationID === old.automationID ? Effect.fail(new Error("refused")) : remove(i) })
      await assert.rejects(h.callRpc("update", { missionID: c.id, title: "Changed", parentID: other.id,
        profiles: { coordinator: { agent: "build" } }, schedules: [{ ...daily, name: "Replacement" }] }))
      assert.deepEqual(h.storageData, before)
      assert.deepEqual(h.automations, rules)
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
