import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { withScheduleTickLock } from "./runtime-locks"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, suspendCalendar as suspend, tickArgs, waitUntil } from "./test-harness"
import { brief, daily, once } from "./test-suspended-tick"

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
