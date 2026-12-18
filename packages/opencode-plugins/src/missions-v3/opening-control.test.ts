import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { createMockPluginHarness, suspendCalendar, tickArgs, waitUntil, type MockHarness } from "./test-harness"
import { brief, conflict, schedules, holdOpening, runtimeFor } from "./test-opening-control"

it("keeps the only opening when Stop on a completed parent fails before taking charge of its child", async () => {
  let target = "", refuse = false
  const h = await createMockPluginHarness({ skipStartupReconcile: true,
    failGoalRead: id => id === target, failGoalCommand: () => refuse })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false })
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, root.sessionID)
    refuse = true
    const opening = holdOpening(h)
    const launch = h.callRpc("control", { missionID: child.id, action: "start" })
    try {
      await opening.waiting
      target = child.sessionID
      await assert.rejects(h.callRpc("control", { missionID: root.id, action: "stop" }), conflict)
    } finally { opening.release() }
    assert.equal((await launch).mission.status, "running")
    assert.equal(h.goals.has(child.sessionID), false)
    assert.equal(h.prompts.filter(p => p.sessionID === child.sessionID).length, 1)
  } finally { await h.dispose() }
})

for (const graceful of [true, false]) {
  it(`cancels the child's opening before syncing the paused parent's calendar (graceful: ${graceful})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", { ...brief, schedules, start: true })
      const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false })
      const opening = holdOpening(h)
      const launch = h.callRpc("control", { missionID: child.id, action: "start" })
      try {
        await opening.waiting
        const api = h.ctx.experimental.automation
        const list = api.list
        let checked = false
        Object.assign(api, {
          list: (i: Parameters<typeof list>[0]) => list(i).pipe(Effect.tap(() => Effect.promise(async () => {
            if (checked || i?.sessionID !== root.sessionID) return
            checked = true
            opening.release()
            await launch
          }))),
        })
        await h.callRpc("control", { missionID: root.id, action: "pause", graceful })
        assert.ok(checked)
      } finally { opening.release() }
      assert.equal(h.goals.get(child.sessionID)?.status, "paused")
      assert.equal(h.prompts.some(p => p.sessionID === child.sessionID), false)
    } finally { await h.dispose() }
  })
}

for (const stage of ["parent refusal", "child refusal", "graceful", "interrupt"]) {
  it(`preserves the original scheduled instruction until pause succeeds (${stage})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const prompt = "Check the release notes"
      const child = await h.callRpc("create", { ...brief, parentID: root.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt }] })
      const id = child.schedules[0].automationID
      const { command, interrupt } = h.ctx.session
      const refused = stage === "parent refusal" ? root.sessionID : stage === "child refusal" ? child.sessionID : undefined
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)
      try {
        await opening.waiting
        assert.equal(h.goals.get(child.sessionID)?.status, "active")
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "pause" && i.sessionID === refused
            ? Effect.fail(new Error("pause refused")) : command(i),
          interrupt: (i: Parameters<typeof interrupt>[0]) => interrupt(i).pipe(Effect.tap(() => Effect.promise(async () => {
            opening.release()
            await tick
          }))),
        })
        const pause = h.callRpc("control", { missionID: root.id, action: "pause", graceful: stage !== "interrupt" })
        if (refused) await assert.rejects(pause, conflict)
        else await pause
      } finally { opening.release() }
      assert.equal((await tick).outcome, "fired")
      assert.equal(opening.attempts, 1)
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.status, refused ? "running" : "paused")
      assert.equal(h.goals.get(child.sessionID)?.status, refused ? "active" : "paused")
      assert.deepEqual(h.prompts.filter(p => p.sessionID === child.sessionID).map(p => p.text), refused ? [prompt] : [])
    } finally { await h.dispose() }
  })
}

for (const refused of ["parent", "child", "child after release", "neither"]) {
  it(`settles a one-shot instruction against the whole interrupt outcome (refused: ${refused})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => now })
    try {
      const root = await h.callRpc("create", brief)
      const prompt = "Check the release notes"
      const trigger = { type: "at", at: new Date(now + 60_000).toISOString() }
      const child = await h.callRpc("create", { ...brief, parentID: root.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt, trigger }] })
      const id = child.schedules[0].automationID
      now += 60_000
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)
      const denied = refused === "neither" ? undefined : refused === "parent" ? root.sessionID : child.sessionID
      let deliveredDuringInterrupt: boolean | undefined
      try {
        await opening.waiting
        const { interrupt } = h.ctx.session
        Object.assign(h.ctx.session, {
          interrupt: (i: Parameters<typeof interrupt>[0]) => {
            if (i.sessionID === denied) return Effect.fail(new Error("interrupt refused"))
            if (refused !== "child after release") return interrupt(i)
            return interrupt(i).pipe(Effect.tap(() => Effect.promise(async () => {
              opening.release()
              await tick
              deliveredDuringInterrupt = h.prompts.some(p => p.sessionID === child.sessionID)
            })))
          },
        })
        const pause = h.callRpc("control", { missionID: root.id, action: "pause" })
        if (denied) await assert.rejects(pause, conflict)
        else await pause
      } finally { opening.release() }
      const { outcome, runID } = await tick
      assert.equal(outcome, "fired")
      if (refused === "child after release") assert.equal(deliveredDuringInterrupt, false)
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.status, denied ? "running" : "paused")
      assert.equal(h.goals.get(child.sessionID)?.status, denied ? "active" : "paused")
      assert.deepEqual(h.interruptedSessions, [root.sessionID, child.sessionID].filter(sid => sid !== denied))
      assert.equal(mission.schedules[0].lastTickAt, now)
      assert.equal(mission.schedules[0].lastRunID, runID)
      assert.equal(mission.runs.length, 1)
      assert.equal(opening.attempts, 1)
      assert.deepEqual(h.prompts.filter(p => p.sessionID === child.sessionID).map(p => p.text), denied ? [prompt] : [])
      if (!denied) {
        await h.callRpc("control", { missionID: root.id, action: "resume" })
        await h.callRpc("control", { missionID: root.id, action: "resume" })
        assert.deepEqual(h.prompts.filter(p => p.sessionID === child.sessionID).map(p => p.text), [prompt])
        const resumed = (await h.callRpc("document", { missionID: child.id })).mission
        assert.deepEqual(resumed.runs, mission.runs)
        assert.equal(resumed.schedules[0].lastTickAt, now)
      }
    } finally { await h.dispose() }
  })
}

for (const stage of ["pause", "interrupt", "refused pause"]) {
  it(`revokes a pending unarmed opening before the sibling's ${stage}`, async () => {
    let target = "", reads = 0, rejectGoal = false, release!: () => void
    let launch: Promise<unknown>
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalCommand: () => rejectGoal,
      beforeGoalRead: async id => {
        if (id === target && ++reads === 2 && stage !== "interrupt") { release(); await launch }
      },
      failGoalRead: id => id === target && reads === 2 && stage === "refused pause",
    })
    try {
      const root = await h.callRpc("create", brief)
      const first = await h.callRpc("create", { ...brief, parentID: root.id, start: false })
      const sibling = await h.callRpc("create", { ...brief, parentID: root.id })
      const opening = holdOpening(h)
      release = opening.release
      rejectGoal = true
      launch = h.callRpc("control", { missionID: first.id, action: "start" })
      await opening.waiting
      rejectGoal = false
      target = sibling.sessionID
      const interrupt = h.ctx.session.interrupt
      Object.assign(h.ctx.session, {
        interrupt: (i: Parameters<typeof interrupt>[0]) => interrupt(i).pipe(Effect.tap(() => Effect.promise(async () => {
          if (i.sessionID === target) { release(); await launch }
        }))),
      })
      const pause = h.callRpc("control", { missionID: root.id, action: "pause", graceful: stage !== "interrupt" })
      if (stage === "refused pause") await assert.rejects(pause, conflict)
      else await pause
      const { mission } = await h.callRpc("document", { missionID: first.id })
      assert.equal(h.prompts.some(p => p.sessionID === first.sessionID), false)
      assert.equal(mission.status, stage === "refused pause" ? "failed" : "paused")
      assert.equal(mission.runs.at(-1).status, stage === "refused pause" ? "failed" : "running")
    } finally { release?.(); await h.dispose() }
  })
}

for (const timing of ["goal confirmation", "prompt", "autonomous prompt"]) for (const action of ["resume", "start", "detach", "move branch"]) {
  const autonomous = timing === "autonomous prompt"
  it(`${autonomous ? "projection: " : ""}restores the same one-shot instruction after ${action} when the calendar suspended during ${timing}`, async () => {
    let now = 1_760_000_000_000, target = "", calendar = ""
    const h: MockHarness = await createMockPluginHarness({ autonomous, skipStartupReconcile: true, now: () => now,
      beforeGoalRead: async sid => {
        if (sid !== target || h.goals.get(sid)?.status !== "active") return
        target = ""
        await suspendCalendar(h, calendar)
      } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      calendar = root.id
      const host = action === "move branch" && await h.callRpc("create", brief)
      const branch = host && await h.callRpc("create", { ...brief, start: false, parentID: root.id })
      const prompt = "Review the one-shot release"
      const trigger = { type: "at", at: new Date(now + 60_000).toISOString() }
      const child = await h.callRpc("create", { ...brief, parentID: branch ? branch.id : root.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt, trigger }] })
      const sid = child.sessionID, id = child.schedules[0].automationID
      const delivered = () => h.prompts.filter(p => p.sessionID === sid).map(p => p.text)
      now += 60_000
      const opening = timing !== "goal confirmation" ? holdOpening(h) : undefined
      if (!opening) target = sid
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      if (opening) {
        try {
          await opening.waiting
          await suspendCalendar(h, root.id)
        } finally { opening.release() }
      }
      const { runID, outcome } = await tick
      assert.equal(outcome, "fired")
      assert.equal((await h.callRpc("document", { missionID: root.id })).mission.status, "paused")
      assert.deepEqual(delivered(), [])
      const active = h.goals.get(sid)
      assert.equal(active?.status, autonomous ? undefined : "active")
      // The native send can itself await a second release of this pass.
      if (branch) {
        const { prompt } = h.ctx.session
        Object.assign(h.ctx.session, {
          prompt: (i: Parameters<typeof prompt>[0]) => Effect.promise(() =>
            h.callRpc("control", { missionID: child.id, action: "resume" })).pipe(Effect.andThen(prompt(i))),
        })
      }
      if (branch) await h.callRpc("update", { missionID: branch.id, parentID: host.id })
      else if (action === "detach") await h.callRpc("update", { missionID: child.id, parentID: null })
      else await h.callRpc("control", { missionID: root.id, action })
      await waitUntil(() => delivered().length > 0, 500)
      await h.callRpc("control", { missionID: child.id, action: "resume" })
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.status, "running")
      assert.deepEqual(mission.runs.map((r: { id: string }) => r.id), [runID])
      assert.equal(mission.schedules[0].lastTickAt, now)
      assert.deepEqual(h.goals.get(sid), active)
      assert.deepEqual(delivered(), [prompt])
      if (autonomous) assert.equal(h.commands.length, 0)
    } finally { await h.dispose() }
  })
}

for (const draft of [true, false]) for (const autonomous of [true, false]) {
  it(`${draft ? "integration" : "projection"}: suspending a calendar revokes a descendant's pending opening (draft: ${draft}, autonomous: ${autonomous})`, async () => {
    const h = await createMockPluginHarness({ autonomous, skipStartupReconcile: true })
    try {
      const host = await h.callRpc("create", { ...brief, start: false })
      const branch = await h.callRpc("create", { ...brief, ...(draft ? { start: false } : { schedules }) })
      const opening = holdOpening(h)
      const launch = h.callRpc("create", { ...brief, parentID: branch.id, notes: "Original text" })
      try {
        await opening.waiting
        await h.callRpc("update", { missionID: branch.id, ...(draft ? { schedules } : { parentID: host.id }), scheduleEnabled: false })
      } finally { opening.release() }
      const child = await launch
      assert.equal(h.prompts.length, 0)
      assert.equal(child.status, "running")
      await h.callRpc("control", { missionID: branch.id, action: "resume" })
      await waitUntil(() => h.prompts.length > 0, 600)
      await h.callRpc("control", { missionID: branch.id, action: "resume" })
      assert.deepEqual(h.prompts.map(p => p.sessionID), [child.sessionID])
      assert.ok(h.prompts[0]!.text.includes("Original text"))
    } finally { await h.dispose() }
  })
}

for (const activation of ["readback", "event", "foreign", "stale", "previous", "replaced after event"]) {
  it(`binds the queued one-shot that activates during parent pause (${activation})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => ++now })
    try {
      const root = await h.callRpc("create", brief)
      const prompt = "Check this release's migration notes"
      const trigger = { type: "at", at: new Date(now + 60_000).toISOString() }
      const child = await h.callRpc("create", { ...brief, parentID: root.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt, trigger }] })
      const sid = child.sessionID, id = child.schedules[0].automationID
      const { store } = runtimeFor(h, root)
      const { command } = h.ctx.session
      const prior = { id: "previous", status: "complete" as const, objective: "Earlier pass",
        updatedAt: now, boot: "boot_1", rounds: 0, maxRounds: 20 }
      h.goals.set(sid, prior)
      let queued = "", activated = false
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => {
          if (i.sessionID === sid && !queued) return command(i).pipe(Effect.tap(() => Effect.sync(() => {
            queued = i.text
            h.goals.set(sid, null)
          })))
          if (i.sessionID !== root.sessionID || i.text !== "pause") return command(i)
          return command(i).pipe(Effect.tap(() => Effect.promise(async () => {
            const active = { ...prior, status: "active" as const, id: activation === "previous" ? prior.id : "new",
              objective: activation === "foreign" ? "Independent" : queued, updatedAt: activation === "stale" ? prior.updatedAt : ++now }
            if (activation === "event" || activation === "replaced after event") await h.emitGoalChanged(sid, active)
            else h.goals.set(sid, active)
            activated = true
          })))
        },
      })
      now += 60_000
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      try {
        await opening.waiting
        assert.ok((await store.get(child.id))?.goal?.armingObjective)
        assert.equal(h.goals.get(sid), null)
        await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
      } finally { opening.release() }
      const { outcome, runID } = await tick
      assert.equal(outcome, "fired")
      assert.ok(activated)
      assert.equal(h.prompts.some(p => p.sessionID === sid), false)
      if (activation === "replaced after event") h.goals.set(sid, { ...h.goals.get(sid)!, id: "replacement", updatedAt: ++now })
      const live = h.goals.get(sid)
      const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
      await resume()
      await resume()
      const saved = await store.get(child.id)
      const recognized = activation === "readback" || activation === "event"
      assert.deepEqual(h.prompts.filter(p => p.sessionID === sid).map(p => p.text), recognized ? [prompt] : [])
      assert.equal(!!saved?.goal?.issued, recognized)
      assert.equal(saved?.launches, 1)
      assert.equal(saved?.schedules[0]?.lastOutcome, "fired")
      assert.deepEqual(saved?.runs.map(r => [r.id, r.status]), [[runID, "running"]])
      assert.deepEqual(h.commands.filter(c => c.sessionID === sid).map(c => c.text), [queued])
      assert.deepEqual(h.goals.get(sid), live)
      if (recognized) assert.equal(saved?.pendingInstruction, undefined)
      // Delivery of the suspended opening alone cannot authorize an out-of-window clear.
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sid)
      assert.deepEqual(h.goals.get(sid), live)
      assert.ok(!h.commands.some(c => c.sessionID === sid && c.text === "clear"))
    } finally { await h.dispose() }
  })
}

for (const [pause, signal] of [
  ["calendar", "active"], ["calendar", "idle"],
  ["explicit", "active"], ["explicit", "idle"], ["explicit", "preflight"],
  ["refused", "preflight"], ["refused", "during refusal"],
]) for (const replaced of pause === "refused" ? [false] : [false, true]) {
  it(`restores a queued opening activated before suspension (${pause}, ${signal}, replacement: ${replaced})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const prompt = "Check the deferred release"
      const child = await h.callRpc("create", { ...brief, parentID: root.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt }] })
      const id = child.schedules[0].automationID, sid = child.sessionID
      const runtime = runtimeFor(h, root)
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.sessionID === sid && !h.commands.some(c => c.sessionID === sid)
          ? command(i).pipe(Effect.tap(() => Effect.sync(() => h.goals.set(sid, null)))) : command(i),
      })
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      try {
        await opening.waiting
        const queued = await runtime.store.get(child.id)
        assert.ok(queued?.goal?.armingAt && !queued.pendingInstruction)
        const active = { id: "goal_deferred", status: "active" as const, boot: "boot_1",
          objective: h.commands.find(c => c.sessionID === sid)!.text, updatedAt: (queued.goal.armingUntil ?? queued.goal.armingAt) + 1,
          rounds: 0, maxRounds: 20 }
        h.goals.set(sid, active)
        if (signal === "active") await runtime.handleGoalChanged(sid, active)
        else if (signal === "idle") await runtime.handleSessionIdle(sid, 0)
        if (pause === "refused") {
          Object.assign(h.ctx.session, {
            command: (i: Parameters<typeof command>[0]) => i.sessionID === sid && i.text === "pause"
              ? Effect.promise(async () => {
                if (signal === "during refusal") await runtime.handleGoalChanged(sid, active)
              }).pipe(Effect.andThen(Effect.fail(new Error("pause refused")))) : command(i),
          })
          await assert.rejects(h.callRpc("control", { missionID: root.id, action: "pause", graceful: true }), conflict)
        } else if (pause === "calendar") await suspendCalendar(h, root.id)
        else await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
        if (replaced) h.goals.set(sid, { ...active, id: "other" })
      } finally { opening.release() }
      assert.equal((await tick).outcome, "fired")
      if (pause === "refused") {
        await new Promise(resolve => setImmediate(resolve))
        assert.equal((await runtime.store.get(child.id))?.status, "running")
        assert.equal(opening.attempts, 1)
      } else {
        assert.ok((await runtime.store.get(child.id))?.pendingInstruction)
        await h.callRpc("control", { missionID: root.id, action: "resume" })
        await h.callRpc("control", { missionID: root.id, action: "resume" })
      }
      assert.deepEqual(h.prompts.filter(p => p.sessionID === sid).map(p => p.text), replaced ? [] : [prompt])
      if (!replaced) assert.equal((await runtime.store.get(child.id))?.pendingInstruction, undefined)
      const live = h.goals.get(sid)
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sid)
      assert.deepEqual(h.goals.get(sid), live)
      assert.ok(!h.commands.some(c => c.sessionID === sid && c.text === "clear"))
    } finally { await h.dispose() }
  })
}

for (const source of ["first read", "retry", "stored"]) for (const change of ["same", "event", "different", "stale"]) {
  it(`restores only a compatible suspended opening (${source}, ${change})`, async () => {
    let clock = 1_760_000_000_000, observed = false, missed = false
    const h: MockHarness = await createMockPluginHarness({
      skipStartupReconcile: true, now: () => ++clock, deferGoalCommand: true,
      beforeGoalRead: async sid => {
        const command = h.commands.find(c => c.sessionID === sid)
        if (source === "stored" || !command || observed) return
        observed = true
        h.goals.set(sid, { id: "queued", status: "active", objective: command.text, updatedAt: ++clock,
          rounds: 0, maxRounds: 20, boot: "boot_1" })
      },
      failGoalRead: () => source === "retry" && observed && !missed && (missed = true),
    })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const prompt = "Check the deferred release"
      const child = await h.callRpc("create", { ...brief, parentID: root.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt }] })
      const id = child.schedules[0].automationID, sid = child.sessionID
      const runtime = runtimeFor(h, root)
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      try {
        await opening.waiting
        await suspendCalendar(h, root.id)
      } finally { opening.release() }
      assert.equal((await tick).outcome, "fired")
      const queued = await runtime.store.get(child.id)
      assert.ok(queued?.pendingInstruction)
      if (source === "stored") {
        // A persisted V3 opening may predate the bounded creation receipt.
        assert.ok(!queued.pendingInstruction.goalID && queued.goal?.armingObjective && queued.goal.armingAt === queued.goal.dispatchedAt)
        await runtime.store.update(child.id, undefined, cur => ({
          ...cur, goal: { ...cur.goal!, armingUntil: undefined, openingOnly: undefined },
        }))
        h.goals.set(sid, { id: "queued", status: "active", objective: h.commands.find(c => c.sessionID === sid)!.text,
          updatedAt: ++clock, rounds: 0, maxRounds: 20, boot: "boot_1" })
      }
      const active = h.goals.get(sid)!
      const live = change === "different" ? (source === "stored" ? { ...active, objective: "Independent" } : { ...active, id: "other" })
        : change === "stale" ? { ...active, updatedAt: queued.runs.at(-1)!.startedAt - 1 } : active
      h.goals.set(sid, live)
      if (change === "event") await runtime.handleGoalChanged(sid, live)
      const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
      await resume()
      await resume()
      const deliver = change === "same" || change === "event"
      assert.deepEqual(h.prompts.filter(p => p.sessionID === sid).map(p => p.text), deliver ? [prompt] : [])
      assert.equal(!!(await runtime.store.get(child.id))?.pendingInstruction, !deliver)
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sid)
      assert.deepEqual(h.goals.get(sid), live)
      assert.ok(!h.commands.some(c => c.sessionID === sid && c.text === "clear"))
    } finally { await h.dispose() }
  })
}

for (const pause of ["calendar", "calendar retry", "both reads lost", "previous complete", "previous complete retry", "interrupt"]) for (const signal of ["active", "idle"]) {
  it(`restores a queued instruction without blocking the activation signal (${pause}, ${signal})`, async () => {
    let missed = 0
    const failures = pause === "both reads lost" ? 2 : Number(pause.endsWith("retry"))
    const calendar = pause !== "interrupt"
    const h: MockHarness = await createMockPluginHarness({
      skipStartupReconcile: true, deferGoalCommand: calendar,
      failGoalRead: id => {
        if (missed >= failures || !h.commands.some(c => c.sessionID === id)) return false
        missed++
        return true
      },
    })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const prompt = "Check the deferred release"
      const child = await h.callRpc("create", { ...brief, parentID: root.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt }] })
      const id = child.schedules[0].automationID, sid = child.sessionID
      if (pause.startsWith("previous")) h.goals.set(sid, {
        id: "previous", status: "complete", objective: "Previous pass", updatedAt: 1, rounds: 1, maxRounds: 20, boot: "boot_1",
      })
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      try {
        await opening.waiting
        if (calendar) await suspendCalendar(h, root.id)
        else await h.callRpc("control", { missionID: root.id, action: "pause" })
      } finally { opening.release() }
      const { outcome, runID } = await tick
      assert.equal(outcome, "fired")
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i),
      })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      const runtime = runtimeFor(h, root)
      const queued = await runtime.store.get(child.id)
      assert.ok(queued?.pendingInstruction && queued.goal?.armingAt)
      assert.equal(missed, failures)
      assert.equal(h.prompts.length, 0)
      const active = { id: calendar ? "goal_deferred" : h.goals.get(sid)!.id, status: "active" as const, boot: "boot_1",
        objective: h.commands.find(c => c.sessionID === sid)!.text, updatedAt: (queued.goal.armingUntil ?? queued.goal.armingAt) + 2,
        rounds: 0, maxRounds: 20 }
      const notify = () => signal === "active" ? runtime.handleGoalChanged(sid, h.goals.get(sid)!)
        : Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      const restored = holdOpening(h)
      try {
        h.goals.set(sid, { ...active, id: "foreign", objective: "Independent" })
        await notify()
        await new Promise(resolve => setImmediate(resolve))
        assert.equal(restored.attempts, 0)
        h.goals.set(sid, active)
        let returned = false
        const event = notify().then(() => { returned = true })
        await waitUntil(() => returned && restored.attempts === 1, 600)
        await event
        await runtime.handleSessionIdle(sid, 0)
      } finally { restored.release() }
      await waitUntil(() => h.prompts.length === 1)
      await h.emitGoalChanged(sid, active)
      await runtime.handleSessionIdle(sid, 0)
      const saved = await runtime.store.get(child.id)
      assert.equal(saved?.pendingInstruction, undefined)
      assert.equal(saved?.goal?.goalID, active.id)
      assert.deepEqual(saved?.runs.map(r => r.id), [runID])
      assert.deepEqual(h.prompts.map(p => p.text), [prompt])
      assert.equal(restored.attempts, 1)
      if (calendar) {
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sid)
        assert.deepEqual(h.goals.get(sid), active)
        assert.ok(!h.commands.some(c => c.sessionID === sid && c.text === "clear"))
      }
    } finally { await h.dispose() }
  })
}

for (const start of ["create", "control"]) for (const failures of [1, 2]) {
  it(`restoration: failed reads after arming a manual Goal preserve the opening text (${start}, ${failures})`, async () => {
    let failed = 0
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      failStorageGet: key => failed < failures && (h.storageData.get(key) as any)?.goal?.status === "active" && ++failed <= failures })
    try {
      const notes = "Vérifier  le reçu complet.\nConserver le texte original."
      const m = await h.callRpc("create", { ...brief, notes, start: start === "create" })
      if (start === "control") await h.callRpc("control", { missionID: m.id, action: "start" })
      assert.equal(failed, failures)
      await waitUntil(() => h.prompts.length === 1, 650)
      assert.equal(h.commands.length, 1)
      assert.equal(h.prompts.length, 1)
      assert.ok(h.prompts[0]!.text.includes(notes))
      const current = (await runtimeFor(h, m).store.get(m.id))!
      assert.deepEqual([current.runs.length, current.pendingInstruction], [1, undefined])
    } finally { await h.dispose() }
  })
}

for (const mode of ["lost reply", "late proof", "visible at idle", "already idle", "earlier idle", "busy"]) {
  it(`restoration: only a confirmed autonomous opening can continue its suspended pass (${mode})`, async () => {
    let now = Date.now()
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const text = "Review the release"
      const m = await h.callRpc("create", { ...brief, schedules: [{ ...schedules[0], kind: "prompt", prompt: text }], parentID: root.id })
      const sid = m.sessionID, id = m.schedules[0].automationID
      const { store } = runtimeFor(h, m)
      const { prompt } = h.ctx.session
      const lost = mode === "lost reply" || mode === "late proof" || mode === "visible at idle"
      let visible = mode !== "visible at idle"
      let accepted = false, attempts = 0, checks = 0, messageID: string | undefined, created = 0
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => {
          attempts++
          messageID ??= i.id
          if (attempts === 1 && lost) return Effect.never
          return prompt(i).pipe(Effect.tap(() => Effect.sync(() => {
            accepted = true
            created = ++now
          })), Effect.andThen(lost ? Effect.fail(new Error("lost reply")) : Effect.never))
        },
        context: () => {
          checks++
          if (mode === "late proof" && checks === 2) return Effect.fail(new Error("offline"))
          return Effect.succeed(accepted && visible ? [{ type: "user", id: messageID, time: { created: DateTime.makeUnsafe(created) } }] : [])
        },
      })
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      await waitUntil(() => lost ? attempts === 1 : accepted)
      await suspendCalendar(h, root.id)
      const { runID } = await tick
      const receipt = (await store.get(m.id))!.pendingInstruction!
      assert.equal(receipt.messageID, messageID)
      const idle = async () => {
        h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++now) }
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      }
      if (!lost) {
        if (mode === "already idle") await idle()
        else h.sessions.get(sid)!.time = mode === "busy" ? { busy: DateTime.makeUnsafe(++now) }
          : { idle: DateTime.makeUnsafe(created - 1) }
        await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      }
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      if (lost) {
        await waitUntil(() => accepted)
        if (!visible) {
          await nextTurn()
          await nextTurn()
          visible = true
        }
        await idle()
      }
      const advance = lost || mode === "already idle"
      if (advance) await waitUntil(() => h.prompts.length > 1, 800)
      await nextTurn()
      const saved = (await store.get(m.id))!
      assert.deepEqual([saved.runs.length, saved.runs[0]?.id, saved.pendingInstruction, saved.autonomy?.turns],
        [1, runID, undefined, Number(advance)])
      assert.equal(attempts, lost ? 2 : 1)
      assert.deepEqual(h.prompts.filter(p => p.text === text).map(p => p.sessionID), [sid])
      assert.equal(h.prompts.length, 1 + Number(advance))
    } finally { await h.dispose() }
  })
}

for (const refused of [true, false]) {
  it(`restoration: a paused subtree resumes only after its original opening is accepted (refused: ${refused})`, async () => {
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
    try {
      const text = "Check this release"
      const p = await h.callRpc("create", { ...brief, schedules: [{ ...schedules[0], kind: "prompt", prompt: text }] })
      const c = await h.callRpc("create", { ...brief, parentID: p.id })
      const id = p.schedules[0].automationID
      const { store } = runtimeFor(h, p)
      const { prompt } = h.ctx.session
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), p.sessionID, id)
      try {
        await opening.waiting
        await h.callRpc("control", { missionID: p.id, action: "pause" })
      } finally { opening.release() }
      const { runID } = await tick
      const saved = (await store.get(p.id))!.pendingInstruction!
      const attempts: Array<string | undefined> = []
      const before = h.prompts.length
      let reject = refused, childDuring: string | undefined
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
        if (i.sessionID !== p.sessionID) return prompt(i)
        attempts.push(i.id)
        return Effect.promise(async () => {
          childDuring = (await store.get(c.id))?.status
          await Effect.runPromise(h.idleHooks[0]!({ sessionID: p.sessionID, background: [] }))
        }).pipe(Effect.andThen(reject ? Effect.fail(new Error("refused")) : prompt(i)))
      } })
      const resume = () => h.callRpc("control", { missionID: p.id, action: "resume" })
      if (refused) {
        await assert.rejects(resume(), conflict)
        const paused = (await store.get(p.id))!
        assert.deepEqual([paused.status, paused.pendingInstruction, (await store.get(c.id))!.status], ["paused", saved, "paused"])
        assert.equal(h.prompts.length, before)
        reject = false
      }
      await resume()
      assert.equal(childDuring, "paused")
      assert.deepEqual(attempts, Array(refused ? 2 : 1).fill(saved.messageID))
      assert.deepEqual(h.prompts.slice(before).map(p => p.sessionID), [p.sessionID, c.sessionID])
      assert.equal(h.prompts[before]!.text, text)
      const active = (await store.get(p.id))!
      assert.deepEqual([active.status, active.runs[0]?.id, active.pendingInstruction, (await store.get(c.id))!.status],
        ["running", runID, undefined, "running"])
    } finally { await h.dispose() }
  })
}
