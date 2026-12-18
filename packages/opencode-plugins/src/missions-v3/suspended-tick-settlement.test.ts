import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { Effect } from "effect"
import { withScheduleTickLock } from "./runtime-locks"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, suspendCalendar as suspend, tickArgs, waitUntil, type MockHarness } from "./test-harness"
import { brief, daily, once } from "./test-suspended-tick"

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
