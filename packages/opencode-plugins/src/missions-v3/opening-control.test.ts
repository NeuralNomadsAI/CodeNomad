import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate as nextTurn, setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { childInterrupts } from "./runtime-locks"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import { MISSION_OBJECTIVE_MAX, missionDocKey } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, suspendCalendar, tickArgs, waitUntil, type MockHarness } from "./test-harness"

const brief = { title: "Review", objective: "Verify" }
const conflict = { data: { code: "conflict" } }
const schedules = [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }]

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

async function suspendedOpening(h: MockHarness, now: () => number, workBeforePause = false, beforePause?: () => void) {
  const root = await h.callRpc("create", { ...brief, schedules })
  const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
  const sid = m.sessionID, id = m.schedules[0].automationID
  const peer = runtimeFor(h, m, now)
  const current = () => h.storageData.get(missionDocKey(peer.store.projectToken, m.id)) as any
  const { prompt } = h.ctx.session
  Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.andThen(Effect.never)) })
  const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
  await waitUntil(() => h.prompts.length === 1)
  // Receive work before revocation, while no receipt needs recognition.
  const created = now()
  if (workBeforePause) {
    const busy = now()
    h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(busy) }
    await peer.handleSessionIdle(sid, 1)
    assert.ok(created < busy && busy < current().autonomy.backgroundAt)
  }
  beforePause?.()
  await suspendCalendar(h, root.id)
  const { runID } = await tick
  const saved = current().pendingInstruction
  const visible = Effect.succeed([{ type: "user", id: saved.messageID,
    time: workBeforePause ? { created: DateTime.makeUnsafe(created) } : undefined }])
  Object.assign(h.ctx.session, { prompt, context: () => visible })
  const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
  return { peer, sid, runID, saved, current, visible, resume, created }
}

for (const mode of ["context", "completion", "session", "unavailable", "step", "step completion", "offline step completion", "suspended completion"]) {
  it(`delivery: a single peer idle during opening verification (${mode})`, async () => {
    let failures = 0, now = Date.now()
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: () => ++now,
      failSessionGet: () => {
        if (!failures) return false
        failures--
        return true
      } })
    try {
      const done = mode.endsWith("completion")
      const held = done && mode !== "suspended completion"
      const { peer, sid, runID, saved, current, visible, resume } = await suspendedOpening(h, () => ++now, held)
      const before = current().autonomy.backgroundAt
      assert.equal(!!before, held)
      const session = h.sessions.get(sid)!
      session.time = { ...session.time, idle: DateTime.makeUnsafe(++now) }
      const observations: Array<number | undefined> = []
      let reads = 0, nested = false
      Object.assign(h.ctx.session, { context: () => {
        if (++reads !== 1) {
          nested ||= !observations.length
          return visible
        }
        return Effect.promise(async () => {
          await peer.handleSessionIdle(sid, done ? 0 : 1)
          observations.push(current().autonomy.backgroundAt)
          if (mode === "session") failures = 3
          if (mode === "unavailable") failures = 9
        }).pipe(Effect.andThen(["context", "completion", "offline step completion"].includes(mode) ? Effect.fail(new Error("offline")) : visible))
      } })
      if (mode.includes("step")) {
        await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.1,
          tokens: { input: 3, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
        await waitUntil(() => current().autonomy.tokens === 5)
        assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.cost], [!done, 0.1])
      }
      if (mode === "suspended completion") {
        await peer.handleSessionIdle(sid, 1)
        assert.equal(current().autonomy.backgroundAt, undefined)
      }
      assert.equal(h.prompts.length, 1)
      await resume()
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      await nextTurn()
      assert.equal(nested, false)
      assert.deepEqual(observations, [before])
      if (mode === "completion") assert.equal(reads, 2)
      assert.equal(failures, 0)
      if (mode === "unavailable") {
        assert.deepEqual([reads, current().status, current().pendingInstruction, current().autonomy.backgroundAt, h.prompts.length],
          [3, "paused", saved, undefined, 1])
        assert.equal(current().acknowledgedOpeningID, saved.messageID)
        Object.assign(h.ctx.session, { context: () => Effect.succeed([]) })
        await resume()
        await waitUntil(() => h.prompts.length > 1, 600)
        assert.deepEqual([current().pendingInstruction, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
        return
      }
      assert.deepEqual([current().runs[0].id, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [runID, !done, Number(done), 1 + Number(done)])
      if (!done) await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
    } finally { await h.dispose() }
  })
}

for (const publication of ["once", "empty", "offline", "after resume", "prior busy", "wait read", "wait write", "end read", "end write",
  "end read exhausted", "end write exhausted", "exhausted"]) {
  it(`delivery: work after suspension keeps the opening proof through completion (${publication})`, async () => {
    let time = Date.now(), failures = 0, writes = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failSessionGet: () => { if (!failures) return false; failures--; return true },
      failStorageSet: () => { if (!writes) return false; writes--; return true } })
    try {
      const { peer, sid, runID, saved, current, resume, created } = await suspendedOpening(h, now)
      const { prompt } = h.ctx.session
      let reads = 0, ended = false
      const attempts: Array<string | undefined> = []
      Object.assign(h.ctx.session, {
        context: () => {
          if (++reads === 1 || (!ended && ["empty", "offline", "after resume"].includes(publication))) {
            return Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }])
          }
          return publication === "offline" ? Effect.fail(new Error("offline")) : Effect.succeed([])
        },
        prompt: (i: Parameters<typeof prompt>[0]) => { attempts.push(i.id); return prompt(i) },
      })
      const session = h.sessions.get(sid)!
      const prior = publication === "prior busy"
      session.time = { busy: DateTime.makeUnsafe(prior ? created - 1 : now()) }
      if (publication === "wait read") failures = 3
      if (publication === "wait write") writes = 2
      if (publication === "exhausted") failures = 12
      await peer.handleSessionIdle(sid, 1)
      if (publication === "exhausted") {
        await waitUntil(() => current().status === "paused", 600)
        assert.deepEqual([failures, current().pendingInstruction, current().acknowledgedOpeningID, current().autonomy.openingSince],
          [0, saved, saved.messageID, created])
        assert.deepEqual([attempts, current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [[], undefined, 0, 1])
        return
      }
      assert.deepEqual([failures, writes], [0, 0])
      await waitUntil(() => !!current().acknowledgedOpeningID || current().status === "paused", 600)
      assert.deepEqual([current().status, current().pendingInstruction, current().acknowledgedOpeningID, current().autonomy.openingSince],
        ["running", saved, saved.messageID, created])
      if (prior) {
        await resume()
        await waitUntil(() => !current().pendingInstruction, 800)
        await nextTurn()
        assert.deepEqual([attempts, current().autonomy.openingSince, current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
          [[], created, undefined, 0, 1])
        return
      }
      assert.ok(current().autonomy.backgroundAt)
      ended = true
      session.time.idle = DateTime.makeUnsafe(now())
      const late = publication === "after resume"
      if (publication === "end read") failures = 3
      if (publication === "end write") writes = 2
      if (publication === "end read exhausted") failures = 12
      if (publication === "end write exhausted") writes = 8
      if (!late) await peer.handleSessionIdle(sid, 0)
      if (publication.endsWith(" exhausted")) {
        await waitUntil(() => current().status === "paused", 800)
        assert.deepEqual([current().pendingInstruction, current().acknowledgedOpeningID, !!current().autonomy.backgroundAt],
          [saved, saved.messageID, true])
      }
      assert.deepEqual([failures, writes, current().autonomy.turns, h.prompts.length], [0, 0, 0, 1])
      if (!publication.startsWith("end ")) assert.equal(!!current().autonomy.backgroundAt, late)
      await resume()
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      if (late) await peer.handleSessionIdle(sid, 0)
      await waitUntil(() => h.prompts.length === 2, 600)
      await nextTurn()
      assert.deepEqual(attempts, [])
      assert.deepEqual([current().runs[0].id, current().pendingInstruction, current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [runID, undefined, undefined, 1, 2])
    } finally { await h.dispose() }
  })
}

for (const delayed of [true, false]) {
  it(`delivery: work replacing an old idle gets its own execution check (delayed: ${delayed})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current, resume, created } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const { get } = h.ctx.session
      session.time = { busy: DateTime.makeUnsafe(created - 1), idle: DateTime.makeUnsafe(created) }
      let nested = false, delivered = false
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]),
        get: (i: Parameters<typeof get>[0]) => {
          if (delivered) return get(i)
          if (nested) throw new Error("recursive session check")
          nested = true
          const next = Effect.promise(async () => {
            session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
            await peer.handleSessionIdle(sid, 1)
            delivered = true
          })
          return delayed ? get(i).pipe(Effect.tap(() => next)) : next.pipe(Effect.andThen(get(i)))
        },
      })
      await peer.handleSessionIdle(sid, 1)
      await waitUntil(() => current().acknowledgedOpeningID === saved.messageID, 600)
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([delivered, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [true, true, 0, 1])
      await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
    } finally { await h.dispose() }
  })
}

for (const work of ["old", "new", "none", "same millisecond", "new same millisecond"]) {
  it(`delivery: an undated requeue keeps only work from its own dispatch (${work})`, async () => {
    let time = Date.now(), frozen = false
    const now = () => frozen ? time : ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current, resume } = await suspendedOpening(h, now, work !== "none", () => {
        frozen = work.endsWith("same millisecond")
      })
      const session = h.sessions.get(sid)!
      session.time = { ...session.time, idle: DateTime.makeUnsafe(now()) }
      Object.assign(h.ctx.session, { context: () => Effect.succeed([]) })
      if (work !== "none") {
        assert.ok(current().autonomy.backgroundAt)
        await peer.handleSessionIdle(sid, 0)
      }
      const { prompt } = h.ctx.session
      const held = work.startsWith("new")
      const attempts: Array<string | undefined> = []
      Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => {
        attempts.push(i.id)
        if (frozen) assert.equal(current().autonomy.backgroundAt, time)
        frozen = false
        session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
        return prompt(i).pipe(Effect.tap(() => held ? Effect.promise(() => peer.handleSessionIdle(sid, 1)) : Effect.void))
      } })
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([attempts, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [[saved.messageID], held, Number(!held), held ? 2 : 3])
      if (held) await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 3])
    } finally { await h.dispose() }
  })
}

for (const recognized of [false, true]) for (const ownerFails of [false, true]) {
  it(`delivery: a second idle overtaking the opening reservation still settles (recognized: ${recognized}, ownerFails: ${ownerFails})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    let entered!: () => void, release!: () => void
    const waiting = new Promise<void>(resolve => { entered = resolve })
    const gate = new Promise<void>(resolve => { release = resolve })
    try {
      const { peer: peer1, sid, saved, current, resume, created } = await suspendedOpening(h, now)
      const peer2 = runtimeFor(h, current(), now)
      const session = h.sessions.get(sid)!
      session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]),
      })
      if (recognized) {
        await peer2.handleSessionIdle(sid, 1)
        await waitUntil(() => current().acknowledgedOpeningID === saved.messageID && !!current().autonomy.backgroundAt, 600)
      }
      const { assertCoordinator } = peer1.store
      let held = false
      peer1.store.assertCoordinator = (...args) => {
        if (held) return assertCoordinator.apply(peer1.store, args)
        held = true
        entered()
        return gate.then(() => {
          if (ownerFails) throw new Error("transient owner failure")
          return assertCoordinator.apply(peer1.store, args)
        })
      }
      const first = peer1.handleSessionIdle(sid, 1)
      await waiting
      await peer2.handleSessionIdle(sid, 0)
      release()
      await first
      await waitUntil(() => current().acknowledgedOpeningID === saved.messageID && !current().autonomy.backgroundAt, 800)
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
    } finally { release(); await h.dispose() }
  })
}

for (const mode of ["aborted caller", "failed replacement"]) {
  it(`delivery: an unresolved opening idle never leaves an orphan read entry (${mode})`, async () => {
    let time = Date.now(), failures = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failSessionGet: () => { if (!failures) return false; failures--; return true } })
    try {
      const { sid, saved, current, resume, created } = await suspendedOpening(h, now)
      const ac1 = new AbortController()
      const peer1 = runtimeFor(h, current(), now, ac1.signal)
      const peer2 = runtimeFor(h, current(), now)
      const session = h.sessions.get(sid)!
      session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]),
      })
      if (mode === "aborted caller") {
        failures = 3
        await peer1.handleSessionIdle(sid, 1)
        ac1.abort()
        await nextTurn()
        assert.equal(current().autonomy.backgroundAt, undefined)
        await peer2.handleSessionIdle(sid, 1)
        await waitUntil(() => current().acknowledgedOpeningID === saved.messageID && !!current().autonomy.backgroundAt, 800)
        await peer2.handleSessionIdle(sid, 0)
      } else {
        const recordBackground = peer1.autonomy.recordOpeningBackground.bind(peer1.autonomy)
        let replaced = false
        peer1.autonomy.recordOpeningBackground = async (doc, owned) => {
          const applied = await recordBackground(doc, owned)
          if (!applied && !replaced) {
            replaced = true
            failures = 3
            await peer2.handleSessionIdle(sid, 0)
          }
          return applied
        }
        await peer1.handleSessionIdle(sid, 1)
        ac1.abort()
        await nextTurn()
        assert.equal(replaced, true)
        assert.ok(current().autonomy.backgroundAt)
        await peer2.handleSessionIdle(sid, 0)
        await waitUntil(() => !current().autonomy.backgroundAt, 800)
      }
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
    } finally { await h.dispose() }
  })
}

for (const stage of ["after drain", "before session check"]) {
  it(`delivery: restoreInstruction refreshes stale document before clearing pre-dispatch work (${stage})`, async () => {
    let time = Date.now(), published = false, armed = false, injected = false
    let peer!: MissionRuntimeV3, sid = "", busy = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      beforeGoalRead: async () => {
        if (stage !== "before session check" || !armed || injected) return
        injected = true
        await peer.handleSessionIdle(sid, 1)
        h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(busy) }
      } })
    let entered!: () => void, release!: () => void
    const waiting = new Promise<void>(resolve => { entered = resolve })
    const gate = new Promise<void>(resolve => { release = resolve })
    try {
      const opening = await suspendedOpening(h, now)
      peer = opening.peer
      sid = opening.sid
      const { saved, current, resume } = opening
      busy = now()
      const createdLater = now()
      const session = h.sessions.get(sid)!
      session.time = {}
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: saved.messageID,
          time: published ? { created: DateTime.makeUnsafe(createdLater) } : undefined }]),
      })
      if (stage === "after drain") {
        const { get } = h.ctx.session
        let paused = false, loaded = false
        const { get: storageGet } = h.ctx.storage
        Object.assign(h.ctx.storage, {
          get: (key: string) => storageGet(key).pipe(Effect.tap(() => Effect.sync(() => {
            if (paused && key.endsWith(`/${current().id}`)) loaded = true
          }))),
        })
        Object.assign(h.ctx.session, {
          get: (i: Parameters<typeof get>[0]) => {
            if (!paused && i.sessionID === sid) {
              paused = true
              entered()
              return Effect.promise(() => gate).pipe(
                Effect.andThen(get(i)),
                Effect.map(info => ({ ...info, time: { ...info.time } })),
                Effect.tap(() => Effect.sync(() => {
                  published = true
                  session.time = { busy: DateTime.makeUnsafe(busy) }
                })),
              )
            }
            return get(i)
          },
        })
        const first = peer.handleSessionIdle(sid, 1)
        await waiting
        const resuming = resume()
        await waitUntil(() => loaded, 600)
        await nextTurn()
        release()
        await first
        await resuming
      } else {
        published = true
        armed = true
        await resume()
        assert.equal(injected, true)
      }
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([current().autonomy.openingSince, current().autonomy.backgroundAt, current().autonomy.turns], [createdLater, undefined, 0])
    } finally { release(); await h.dispose() }
  })
}

it("delivery: rememberOpening merges a lower-revision snapshot without losing proof or newer idle", async () => {
  let time = Date.now(), stage = 0
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  let entered!: () => void, release!: () => void
  const waiting = new Promise<void>(resolve => { entered = resolve })
  const gate = new Promise<void>(resolve => { release = resolve })
  try {
    const { peer, sid, saved, current, resume } = await suspendedOpening(h, now)
    const peer2 = runtimeFor(h, current(), now)
    const busy = now(), createdLater = now()
    const session = h.sessions.get(sid)!
    session.time = { busy: DateTime.makeUnsafe(busy), idle: DateTime.makeUnsafe(now()) }
    Object.assign(h.ctx.session, {
      context: () => {
        if (stage === 0) return Effect.succeed([{ type: "user", id: saved.messageID }])
        if (stage === 1) {
          stage = 2
          entered()
          return Effect.promise(() => gate).pipe(Effect.andThen(Effect.succeed([{ type: "user", id: saved.messageID,
            time: { created: DateTime.makeUnsafe(createdLater) } }])))
        }
        return Effect.succeed([])
      },
    })
    await peer.handleSessionIdle(sid, 1)
    await waitUntil(() => current().acknowledgedOpeningID === saved.messageID && !!current().autonomy.backgroundAt, 600)
    stage = 1
    // Start a reader holding the current revision before a newer revision updates the acknowledgement.
    const reading = peer.handleSessionIdle(sid, 1)
    await waiting
    await peer2.handleSessionIdle(sid, 0)
    await h.callRpc("control", { missionID: current().id, action: "pause" })
    release()
    await reading
    await resume()
    await waitUntil(() => !current().pendingInstruction, 800)
    assert.deepEqual([current().autonomy.openingSince, current().autonomy.backgroundAt], [createdLater, undefined])
  } finally { release(); await h.dispose() }
})

it("delivery: acceptsOpeningSignal re-reads opening acknowledgement after assertCoordinator", async () => {
  let time = Date.now(), contextReads = 0
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  let entered!: () => void, release!: () => void
  const waiting = new Promise<void>(resolve => { entered = resolve })
  const gate = new Promise<void>(resolve => { release = resolve })
  try {
    const { peer: peer1, sid, saved, current, resume, created } = await suspendedOpening(h, now, true)
    const peer2 = runtimeFor(h, current(), now)
    const session = h.sessions.get(sid)!
    session.time = { ...session.time, idle: DateTime.makeUnsafe(now()) }
    Object.assign(h.ctx.session, {
      context: () => ++contextReads === 1
        ? Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }])
        : Effect.succeed([]),
    })
    const { assertCoordinator } = peer2.store
    let held = false
    peer2.store.assertCoordinator = (...args) => {
      if (held) return assertCoordinator.apply(peer2.store, args)
      held = true
      entered()
      return gate.then(() => assertCoordinator.apply(peer2.store, args))
    }
    const completion = peer2.handleSessionIdle(sid, 0)
    await waiting
    await peer1.handleSessionIdle(sid, 1)
    await waitUntil(() => current().acknowledgedOpeningID === saved.messageID && !!current().autonomy.backgroundAt, 600)
    release()
    await completion
    await waitUntil(() => !current().autonomy.backgroundAt, 800)
    await resume()
    await waitUntil(() => !current().pendingInstruction, 800)
    await nextTurn()
    assert.deepEqual([contextReads, current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [1, undefined, 1, 2])
  } finally { release(); await h.dispose() }
})

it("delivery: a completion queued ahead of the opening wait write wins", async () => {
  let time = Date.now()
  const now = () => ++time
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  let release!: () => void
  const gate = new Promise<void>(resolve => { release = resolve })
  try {
    const { peer, sid, current, visible, resume } = await suspendedOpening(h, now)
    h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
    let completion: Promise<void> | undefined, scans = 0
    const { scan } = h.ctx.storage
    Object.assign(h.ctx.session, { context: () => Effect.promise(async () => {
      await peer.handleSessionIdle(sid, 1)
      Object.assign(h.ctx.session, { context: () => visible })
      // Hold the peer's ownership check under the project lock while the
      // first observation returns to the reader and queues its write.
      Object.assign(h.ctx.storage, { scan: (...args: Parameters<typeof scan>) =>
        ++scans === 2 ? Effect.promise(() => gate).pipe(Effect.andThen(scan(...args))) : scan(...args) })
      completion = peer.handleSessionIdle(sid, 0)
      await waitUntil(() => scans === 2)
      void nextTurn().then(release)
    }).pipe(Effect.andThen(visible)) })
    await resume()
    await waitUntil(() => !current().pendingInstruction, 600)
    await completion
    await nextTurn()
    assert.ok(completion)
    assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
  } finally { release(); await h.dispose() }
})

for (const mode of ["later message", "later execution", "current execution", "peer proof"]) {
  it(`delivery: opening retry fences an earlier observation (${mode})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, runID, saved, current, resume } = await suspendedOpening(h, now)
      let created = DateTime.makeUnsafe(now()), reads = 0
      const session = h.sessions.get(sid)!
      if (mode === "current execution") session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      Object.assign(h.ctx.session, { context: () => {
        if (++reads === 1) return Effect.promise(async () => {
          await peer.handleSessionIdle(sid, 1)
          if (mode === "later message") {
            created = DateTime.makeUnsafe(now())
            session.time = { idle: DateTime.makeUnsafe(now()) }
          }
          if (mode === "later execution") session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
        }).pipe(Effect.andThen(Effect.fail(new Error("offline"))))
        return Effect.succeed(mode === "peer proof" && reads > 2 ? [] : [{ type: "user", id: saved.messageID, time: { created } }])
      } })
      await resume()
      if (mode === "peer proof") {
        await waitUntil(() => reads === 1)
        await peer.resolveSessionContext(sid, true)
        await nextTurn()
        assert.equal(reads, 2)
        assert.ok(current().autonomy.backgroundAt)
        // An unbound step would need another context read to prove delivery.
        await peer.autonomy.queueUsage(work => work(), sid, now(), 5, 0.1)
        assert.deepEqual([reads, current().autonomy.tokens, current().autonomy.cost], [2, 5, 0.1])
      }
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      await nextTurn()
      const held = mode === "peer proof" || mode === "current execution"
      assert.equal(reads, mode === "peer proof" ? 3 : 2)
      assert.equal(current().runs.at(-1).id, runID)
      assert.deepEqual([current().status, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        ["running", held, Number(!held), held ? 1 : 2])
    } finally { await h.dispose() }
  })
}

function delayOwnerScan(h: MockHarness) {
  const { scan } = h.ctx.storage
  Object.assign(h.ctx.storage, { scan: (...args: Parameters<typeof scan>) => {
    Object.assign(h.ctx.storage, { scan })
    return Effect.promise(() => nextTurn()).pipe(Effect.andThen(scan(...args)))
  } })
}

for (const owned of [true, false]) for (const overlap of owned ? [true, false] : [true, false, "graceful", "renewal", "stale renewal"]) {
  it(`delivery: idle crossing opening confirmation (owned: ${owned}, overlap: ${overlap})`, async () => {
    let time = Date.now(), onGoal: (() => Promise<void>) | undefined, finish: (() => void) | undefined
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { peer, sid, saved, current, resume, created } = await suspendedOpening(h, now, !owned)
      if (!owned) assert.ok(current().autonomy.backgroundAt)
      if (overlap === "graceful") await h.callRpc("control", { missionID: current().id, action: "pause", graceful: true })
      const session = h.sessions.get(sid)!
      session.time = { busy: session.time?.busy ?? DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      let hook: Promise<void> | undefined, hookActive = false, confirmed = false, held = false
      const crossing = overlap === "renewal" || overlap === "stale renewal"
      let release!: () => void, checking = false
      const gate = new Promise<void>(resolve => { release = resolve })
      const hold = new Promise<void>(resolve => { finish = resolve })
      const baseGet = h.ctx.session.get
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof baseGet>[0]) => {
          if (hookActive) confirmed ||= !current().pendingInstruction
          if (crossing && hookActive && confirmed && !held) { held = true; return Effect.promise(() => hold).pipe(Effect.andThen(baseGet(input))) }
          return baseGet(input)
        },
        context: () => {
          if (hookActive) confirmed ||= !current().pendingInstruction
          return Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }])
        },
      })
      onGoal = async () => {
        onGoal = undefined
        if (overlap) delayOwnerScan(h)
        hookActive = true
        hook = peer.handleSessionIdle(sid, Number(owned)).finally(() => { hookActive = false })
        if (!overlap) await hook
      }
      await resume()
      await waitUntil(() => !current().pendingInstruction && (!crossing || held), 600)
      if (crossing) {
        const { get } = h.ctx.session
        Object.assign(h.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
          Object.assign(h.ctx.session, { get })
          checking = true
          return Effect.promise(() => gate).pipe(Effect.andThen(get(input)), Effect.map(info => overlap === "stale renewal"
            ? { ...info, time: { busy: DateTime.makeUnsafe(created - 1) } } : info))
        } })
        const renewal = Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: sid }] }))
        try {
          await waitUntil(() => checking)
          finish?.()
          await hook
          await nextTurn()
          assert.deepEqual([current().autonomy.turns, h.prompts.length], [0, 1])
        } finally { finish?.(); release() }
        await renewal
      }
      await hook
      await nextTurn()
      assert.ok(hook)
      assert.equal(confirmed, !!overlap)
      if (overlap === "graceful") assert.ok(created <= DateTime.toEpochMillis(session.time.busy!) &&
        DateTime.toEpochMillis(session.time.busy!) < current().autonomy.since)
      const waiting = owned || overlap === "renewal"
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [waiting, Number(!waiting), waiting ? 1 : 2])
      if (waiting) await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
    } finally { finish?.(); await h.dispose() }
  })
}

async function setupCrossingFinish(options: {
  now: () => number
  beforeGoalRead?: () => Promise<void>
  failStorageGet?: (key: string) => boolean
  child?: boolean
  queuedPrompt?: boolean
  work?: boolean
}) {
  const h = await createMockPluginHarness({
    autonomous: true, skipStartupReconcile: true, now: options.now,
    beforeGoalRead: options.beforeGoalRead, failStorageGet: options.failStorageGet,
  })
  const root = await h.callRpc("create", { ...brief, schedules })
  const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
  const child = options.child ? await h.callRpc("create", { ...brief, parentID: m.id, schedules }) : undefined
  const peer = runtimeFor(h, m, options.now)
  const doc = () => h.storageData.get(missionDocKey(peer.store.projectToken, m.id)) as any
  const sid = m.sessionID, id = m.schedules[0].automationID
  const { prompt } = h.ctx.session
  let calls = 0, created = 0, visible = false
  Object.assign(h.ctx.session, {
    prompt: (i: Parameters<typeof prompt>[0]) => {
      const first = ++calls === 1
      if (first) return Effect.never
      const accept = prompt(i).pipe(Effect.map(() => { created = options.now() }))
      return options.queuedPrompt ? accept : accept.pipe(Effect.andThen(Effect.fail(new Error("lost"))))
    },
    context: () => Effect.succeed(visible
      ? [{ type: "user", id: doc().pendingInstruction?.messageID ?? m.pendingInstruction?.messageID, time: { created: DateTime.makeUnsafe(created) } }] : []),
  })
  const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
  await waitUntil(() => calls === 1)
  await suspendCalendar(h, root.id)
  await tick
  const receipt = doc().pendingInstruction
  Object.assign(h.ctx.session, {
    context: () => Effect.succeed(visible
      ? [{ type: "user", id: receipt.messageID, time: { created: DateTime.makeUnsafe(created) } }] : []),
  })
  const idle = (working: boolean) => Effect.runPromise(h.idleHooks[0]!({
    sessionID: sid, background: working ? [{ sessionID: sid, kind: "shell" }] : [],
  }))
  const session = h.sessions.get(sid)!
  const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
  if (!options.queuedPrompt) {
    await resume()
    await delay(20)
    session.time = { busy: DateTime.makeUnsafe(options.now()), idle: DateTime.makeUnsafe(options.now()) }
    if (options.work !== false) {
      await idle(true)
      await nextTurn()
    }
  }
  return { h, root, m, child, peer, doc, sid, receipt, session, idle, resume, setVisible: (v: boolean) => { visible = v }, created: () => created }
}

function pauseAfterScan(peer: MissionRuntimeV3, gate: Promise<void>, onScan?: () => void) {
  const orig = peer.store.withReadRetry.bind(peer.store)
  peer.store.withReadRetry = () => {
    peer.store.withReadRetry = orig
    const retryStore = orig()
    const find = retryStore.findOwnerBySessionID.bind(retryStore)
    retryStore.findOwnerBySessionID = async (...args) => {
      const found = await find(...args)
      onScan?.()
      await gate
      return found
    }
    return retryStore
  }
}

for (const mode of ["unavailable", "same-ms", "changed", "during-synthetic", "during-child-wait"]) {
  it(`r4: wake reentrant idle (${mode})`, async () => {
    let time = Date.now(), freeze = false, onGoal: (() => Promise<void>) | undefined
    const now = () => freeze ? time : ++time
    const s = await setupCrossingFinish({ now, beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { h, peer, doc, sid, session, idle, setVisible } = s
      const { get, synthetic } = h.ctx.session
      const oldWait = doc().autonomy.backgroundAt
      let reads = 0, release!: () => void, side: Promise<void> | undefined
      const gate = new Promise<void>(resolve => { release = resolve })
      Object.assign(h.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
        if (input.sessionID !== sid) return get(input)
        const first = ++reads === 1
        return get(input).pipe(Effect.tap(() => first ? Effect.promise(() => gate) : Effect.void))
      } })
      const firstHook = idle(false)
      try {
        await waitUntil(() => reads > 0, 600)
        setVisible(true)
        await waitUntil(() => !doc().pendingInstruction, 600)
        if (mode === "same-ms") {
          time = oldWait
          freeze = true
        }
        if (mode === "unavailable" || mode === "same-ms" || mode === "changed") {
          onGoal = async () => {
            onGoal = undefined
            await peer.handleSessionIdle(sid, 1)
            if (mode === "unavailable") {
              let fail = 3
              Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) =>
                fail-- > 0 ? Effect.fail(new Error("offline")) : get(i) })
            }
            if (mode === "changed") {
              let swapped = false
              Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
                if (swapped) return get(i)
                swapped = true
                return Effect.promise(async () => {
                  session.time = { busy: DateTime.makeUnsafe(time + 50), idle: DateTime.makeUnsafe(time + 51) }
                  await peer.handleSessionIdle(sid, 1)
                }).pipe(Effect.andThen(get(i)), Effect.map(info => ({ ...info, time: { ...info.time, busy: DateTime.makeUnsafe(time - 1) } })))
              } })
            }
          }
        }
        if (mode === "during-synthetic") {
          Object.assign(h.ctx.session, { synthetic: (i: Parameters<typeof synthetic>[0]) => {
            Object.assign(h.ctx.session, { synthetic })
            return Effect.promise(async () => {
              side = peer.handleSessionIdle(sid, 1)
              await nextTurn()
            }).pipe(Effect.andThen(synthetic(i)))
          } })
        }
        if (mode === "during-child-wait") {
          await h.callRpc("create", { ...brief, parentID: s.m.id, schedules })
          const { set } = h.ctx.storage
          Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
            const next = args[1] as any
            if (next.id === s.m.id && next.autonomy?.phase === "children") {
              Object.assign(h.ctx.storage, { set })
              return set(...args).pipe(Effect.tap(() => Effect.sync(() => { side = peer.handleSessionIdle(sid, 1) })))
            }
            return set(...args)
          } })
        }
      } finally { release() }
      await firstHook
      await nextTurn()
      await side
      await nextTurn()
      if (mode === "unavailable") {
        await waitUntil(() => doc().status === "paused", 600)
        assert.deepEqual([doc().status, doc().autonomy.turns, h.prompts.length], ["paused", 0, 1])
      } else if (mode === "same-ms") {
        assert.ok(doc().autonomy.backgroundAt > oldWait)
        assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
      } else if (mode === "changed") {
        await waitUntil(() => h.prompts.length === 2, 600)
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
      } else if (mode === "during-child-wait") {
        await waitUntil(() => doc().autonomy.backgroundAt !== undefined, 600)
        assert.deepEqual([doc().autonomy.phase, doc().autonomy.turns, h.prompts.length], ["children", 0, 1])
      } else {
        await waitUntil(() => h.prompts.length === 2 && doc().autonomy.backgroundAt !== undefined, 600)
        assert.deepEqual([doc().autonomy.turns, h.prompts.length], [1, 2])
      }
    } finally { await s.h.dispose() }
  })
}

for (const mode of ["after-prompt", "outage-after-confirm", "during-confirm"]) {
  it(`r4: replaced opening idle (${mode})`, async () => {
    let time = Date.now(), onGoal: (() => Promise<void>) | undefined
    const now = () => ++time
    const queuedPrompt = mode === "after-prompt"
    const s = await setupCrossingFinish({ now, queuedPrompt, beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { h, m, peer, doc, sid, session, idle, resume, setVisible } = s
      const { get } = h.ctx.session
      const { set } = h.ctx.storage
      let reads = 0, outageFails = 0, release!: () => void, hold2!: () => void, idle1!: Promise<void>, idle2!: Promise<void>, scanned = false
      const gate = new Promise<void>(resolve => { release = resolve })
      const gate2 = new Promise<void>(resolve => { hold2 = resolve })
      if (queuedPrompt) {
        // Seed backgroundAt before resume so attempt 0 confirms immediately with read.proof === undefined.
        const h2 = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
        try {
          const { peer: p2, sid: s2, current, resume: res2 } = await suspendedOpening(h2, now, true)
          assert.ok(current().autonomy.backgroundAt)
          const { prompt: pPrompt, get: pGet } = h2.ctx.session
          Object.assign(h2.ctx.session, {
            context: () => Effect.succeed([]),
            prompt: (i: Parameters<typeof pPrompt>[0]) => pPrompt(i).pipe(Effect.andThen(Effect.promise(async () => {
              h2.sessions.get(s2)!.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
              Object.assign(h2.ctx.session, { get: (input: Parameters<typeof pGet>[0]) => {
                if (input.sessionID !== s2) return pGet(input)
                const first = ++reads === 1
                return pGet(input).pipe(Effect.tap(() => first ? Effect.promise(() => gate) : Effect.void))
              } })
              idle1 = Effect.runPromise(h2.idleHooks[0]!({ sessionID: s2, background: [] }))
              await waitUntil(() => reads > 0, 600)
              pauseAfterScan(p2, gate2, () => { scanned = true })
              idle2 = p2.handleSessionIdle(s2, 0)
              await waitUntil(() => scanned, 600)
            }))),
          })
          try {
            await res2()
            await waitUntil(() => !current().pendingInstruction, 600)
            await nextTurn()
            hold2()
            await idle2
            release()
            await idle1
            await waitUntil(() => h2.prompts.length === 3, 600)
            assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h2.prompts.length], [undefined, 1, 3])
          } finally { hold2(); release() }
        } finally { await h2.dispose() }
        return
      }
      Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
        if (i.sessionID !== sid) return get(i)
        const n = ++reads
        if (outageFails > 0) { outageFails--; return Effect.fail(new Error("offline")) }
        return get(i).pipe(Effect.tap(() => n === 1 ? Effect.promise(() => gate) : Effect.void))
      } })
      idle1 = idle(false)
      try {
        await waitUntil(() => reads > 0, 600)
        onGoal = async () => {
          onGoal = undefined
          pauseAfterScan(peer, gate2, () => { scanned = true })
          idle2 = peer.handleSessionIdle(sid, 0)
          await waitUntil(() => scanned, 600)
        }
        if (mode === "during-confirm") {
          Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
            const next = args[1] as any
            if (next.id === m.id && !next.pendingInstruction) {
              Object.assign(h.ctx.storage, { set })
              hold2()
              return Effect.promise(() => idle2).pipe(Effect.andThen(set(...args)))
            }
            return set(...args)
          } })
        }
        setVisible(true)
        await waitUntil(() => !doc().pendingInstruction, 600)
        await nextTurn()
        if (mode === "outage-after-confirm") outageFails = 3
        hold2()
        await idle2
      } finally { hold2(); release() }
      await idle1
      await nextTurn()
      if (mode === "during-confirm") {
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
      } else {
        await waitUntil(() => h.prompts.length === 2, 850)
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
      }
    } finally { await s.h.dispose() }
  })
}

for (const mode of ["joined-released", "pending-assert", "later-unavailable", "post-confirm-renewal", "deferred-budget"]) {
  it(`r4: idle order (${mode})`, async () => {
    let time = Date.now(), target = "", failures = 0, onGoal: (() => Promise<void>) | undefined
    const now = () => ++time
    if (mode === "joined-released") {
      const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
        beforeGoalRead: async () => { await onGoal?.() } })
      let release0!: () => void, release1!: () => void
      const gate0 = new Promise<void>(resolve => { release0 = resolve })
      const gate1 = new Promise<void>(resolve => { release1 = resolve })
      try {
        const root = await h.callRpc("create", { ...brief, schedules })
        const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
        await h.callRpc("create", { ...brief, parentID: m.id, schedules })
        const peer = runtimeFor(h, m, now)
        const current = () => h.storageData.get(missionDocKey(peer.store.projectToken, m.id)) as any
        const sid = m.sessionID, id = m.schedules[0].automationID
        const { prompt } = h.ctx.session
        Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.andThen(Effect.never)) })
        const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
        await waitUntil(() => h.prompts.length === 1)
        const created = now()
        const busy = now()
        h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(busy), idle: DateTime.makeUnsafe(now()) }
        await peer.handleSessionIdle(sid, 1)
        await suspendCalendar(h, root.id)
        await tick
        const saved = current().pendingInstruction
        let visible = false, getReads = 0, scanned = false, idle1!: Promise<void>
        const { get } = h.ctx.session
        Object.assign(h.ctx.session, {
          prompt: () => Effect.fail(new Error("lost")),
          context: () => Effect.succeed(visible ? [{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }] : []),
        })
        await h.callRpc("control", { missionID: root.id, action: "resume" })
        await delay(20)
        await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sid)
        let usageGoal = false
        onGoal = async () => {
          onGoal = undefined
          usageGoal = true
          await gate0
        }
        visible = true
        const usage = peer.resolveSessionContext(sid, true)
        await waitUntil(() => usageGoal, 600)
        pauseAfterScan(peer, gate1, () => { scanned = true })
        idle1 = peer.handleSessionIdle(sid, 1)
        await waitUntil(() => scanned, 600)
        await waitUntil(() => !current().pendingInstruction, 600)
        // idle1 (owned=true) joins openingReads behind ownsExecution (read.checks=1, no observeIdle) and returns false immediately.
        release1()
        await idle1
        // F2 clears backgroundAt and completes (releasing its own order handle while idle1 already released its own).
        await peer.handleSessionIdle(sid, 0)
        assert.equal(current().autonomy.backgroundAt, undefined)
        release0()
        await usage
        await nextTurn()
        assert.equal(current().autonomy.backgroundAt, undefined)
      } finally { release0(); release1(); await h.dispose() }
      return
    }
    const s = await setupCrossingFinish({
      now, child: mode === "later-unavailable",
      beforeGoalRead: async () => { await onGoal?.() },
      failStorageGet: key => key === target && failures++ < 4,
    })
    try {
      const { h, m, peer, doc, sid, idle, setVisible } = s
      const { get } = h.ctx.session
      const oldWait = doc().autonomy.backgroundAt
      const oldSince = doc().autonomy.since
      let reads = 0, release!: () => void, t2: Promise<void> | undefined, releaseT2!: () => void, scanned = false
      const gate = new Promise<void>(resolve => { release = resolve })
      const gateT2 = new Promise<void>(resolve => { releaseT2 = resolve })
      if (mode === "post-confirm-renewal") {
        pauseAfterScan(peer, gate, () => { scanned = true })
        const idle1 = peer.handleSessionIdle(sid, 0)
        try {
          await waitUntil(() => scanned, 600)
          setVisible(true)
          await waitUntil(() => !doc().pendingInstruction, 600)
          await idle(true)
          const newWait = doc().autonomy.backgroundAt
          assert.ok(newWait > oldWait)
          release()
          await idle1
          await nextTurn()
          assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [newWait, 0, 1])
        } finally { release() }
        return
      }
      if (mode === "later-unavailable") {
        await h.callTool("mission_report", { outcome: "progress", summary: "Waiting", waitForChildren: true }, sid)
      }
      Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
        if (i.sessionID !== sid) return get(i)
        const n = ++reads
        if (n === 1) return get(i).pipe(Effect.tap(() => Effect.promise(() => gate)))
        return get(i)
      } })
      const idle1 = idle(false)
      try {
        await waitUntil(() => reads > 0, 600)
        if (mode === "pending-assert") {
          let holdScan!: () => void, assertEntered = false
          const scanGate = new Promise<void>(resolve => { holdScan = resolve })
          onGoal = async () => {
            onGoal = undefined
            const orig = peer.store.assertCoordinator.bind(peer.store)
            peer.store.assertCoordinator = async (...args) => {
              peer.store.assertCoordinator = orig
              assertEntered = true
              await gateT2
              return orig(...args)
            }
            pauseAfterScan(peer, scanGate, () => { scanned = true })
            t2 = peer.handleSessionIdle(sid, 1)
            await waitUntil(() => scanned, 600)
          }
          setVisible(true)
          await waitUntil(() => !doc().pendingInstruction, 600)
          await nextTurn()
          holdScan()
          await waitUntil(() => assertEntered, 600)
          release()
          await idle1
          await nextTurn()
          assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
          releaseT2()
          await t2
          await nextTurn()
          assert.ok(doc().autonomy.backgroundAt > oldWait)
          assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
          return
        }
        setVisible(true)
        await waitUntil(() => !doc().pendingInstruction, 600)
        if (mode === "later-unavailable") {
          let fails = 3
          const curGet = h.ctx.session.get
          Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
            if (fails > 0) {
              const first = fails-- === 3
              return (first ? Effect.promise(() => gateT2) : Effect.void).pipe(Effect.andThen(Effect.fail(new Error("offline"))))
            }
            return curGet(i)
          } })
          t2 = peer.handleSessionIdle(sid, 1)
          await waitUntil(() => fails === 2, 600)
        }
        if (mode === "deferred-budget") {
          let held = false, injected = false, sGetDone = false, left = 0, releaseScan!: () => void, t2Scanned = false
          const scanGate = new Promise<void>(resolve => { releaseScan = resolve })
          const curGet = h.ctx.session.get
          const { get: sGet } = h.ctx.storage
          pauseAfterScan(peer, scanGate, () => { t2Scanned = true })
          t2 = peer.handleSessionIdle(sid, 1)
          await waitUntil(() => t2Scanned, 600)
          Object.assign(h.ctx.storage, { get: (key: string) => {
            if (key === missionDocKey(peer.store.projectToken, m.id)) {
              if (!injected) {
                injected = true
                Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
                  if (!held) {
                    held = true
                    return Effect.promise(() => gateT2).pipe(Effect.andThen(curGet(i)),
                      Effect.map(info => ({ ...info, time: { ...info.time, busy: DateTime.makeUnsafe(oldSince) } })))
                  }
                  return curGet(i)
                } })
                releaseScan()
                return Effect.promise(() => waitUntil(() => held, 600)).pipe(Effect.andThen(sGet(key)), Effect.tap(() => Effect.sync(() => { sGetDone = true })))
              }
              if (left > 0) {
                left--
                return Effect.fail(new Error("storage down"))
              }
            }
            return sGet(key)
          } })
          try {
            release()
            await idle1
            await waitUntil(() => sGetDone, 600)
            await delay(20)
            left = 4
            releaseT2()
            await t2
            await waitUntil(() => h.prompts.length === 2, 950)
            assert.equal(left, 0)
            assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
          } finally { releaseScan() }
          return
        }
        release()
        await idle1
        await nextTurn()
        releaseT2()
        await t2
        await nextTurn()
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [oldWait, 0, 1])
      } finally { release(); releaseT2() }
    } finally { await s.h.dispose() }
  })
}

it("r4: owned renewal crosses confirmation with advanced since", async () => {
  let time = Date.now(), onGoal: (() => Promise<void>) | undefined
  const now = () => ++time
  const s = await setupCrossingFinish({ now, work: false, beforeGoalRead: async () => { await onGoal?.() } })
  try {
    const { h, peer, doc, sid, session, setVisible } = s
    session.time = { busy: DateTime.makeUnsafe(now()) }
    const oldSince = doc().autonomy.since
    let release!: () => void, scanned = false, renewal!: Promise<void>
    const gate = new Promise<void>(resolve => { release = resolve })
    onGoal = async () => {
      onGoal = undefined
      pauseAfterScan(peer, gate, () => { scanned = true })
      renewal = peer.handleSessionIdle(sid, 1)
      await waitUntil(() => scanned, 600)
    }
    try {
      setVisible(true)
      await waitUntil(() => !doc().pendingInstruction, 600)
      assert.ok(doc().autonomy.since > oldSince)
    } finally { release() }
    await renewal
    await waitUntil(() => !!doc().autonomy.backgroundAt, 600)
    assert.deepEqual([doc().autonomy.turns, h.prompts.length], [0, 1])
  } finally { await s.h.dispose() }
})

it("r4: unloaded Location preserves peer opening idle", async () => {
  let time = Date.now(), onGoal: (() => Promise<void>) | undefined
  const now = () => ++time
  const s = await setupCrossingFinish({ now, beforeGoalRead: async () => { await onGoal?.() } })
  try {
    const { h, m, peer, doc, sid, setVisible } = s
    const acA = new AbortController()
    const peerA = runtimeFor(h, m, now, acA.signal)
    const { get } = h.ctx.session
    let reads = 0, release1!: () => void, release2!: () => void, releaseScan!: () => void, scanned = false, peerB!: Promise<void>
    const gate1 = new Promise<void>(resolve => { release1 = resolve })
    const gate2 = new Promise<void>(resolve => { release2 = resolve })
    const scanGate = new Promise<void>(resolve => { releaseScan = resolve })
    Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
      if (i.sessionID !== sid) return get(i)
      const n = ++reads
      if (n === 1) return get(i).pipe(Effect.tap(() => Effect.promise(() => gate1)))
      return get(i)
    } })
    const idleA = peerA.handleSessionIdle(sid, 0)
    try {
      await waitUntil(() => reads === 1, 600)
      onGoal = async () => {
        onGoal = undefined
        pauseAfterScan(peer, scanGate, () => { scanned = true })
        peerB = peer.handleSessionIdle(sid, 0)
        await waitUntil(() => scanned, 600)
      }
      setVisible(true)
      await waitUntil(() => !doc().pendingInstruction, 600)
      // peerB joins openingReads behind idleA after confirmation, then idleA loops to verify peerB.
      let peerBRead = false
      Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
        if (i.sessionID !== sid || peerBRead) return get(i)
        peerBRead = true
        return get(i).pipe(Effect.tap(() => Effect.promise(() => gate2)))
      } })
      releaseScan()
      await peerB
      release1()
      await waitUntil(() => peerBRead, 600)
      // Abort Location A while it is verifying peerB's idle.
      acA.abort()
    } finally { releaseScan(); release1(); release2() }
    await idleA
    await waitUntil(() => h.prompts.length === 2, 850)
    assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
  } finally { await s.h.dispose() }
})

for (const mode of ["recovers", "renewed"]) {
  it(`r4: lost clear reply with failed readback wakes on retry (${mode})`, async () => {
    let time = Date.now(), target = "", readFails = 0, setFails = 0
    const now = () => ++time
    const s = await setupCrossingFinish({
      now, failStorageGet: key => key === target && readFails > 0 && (readFails--, true),
    })
    try {
      const { h, m, peer, doc, sid, idle, setVisible } = s
      const { get } = h.ctx.session
      const { set } = h.ctx.storage
      let reads = 0, release!: () => void
      const gate = new Promise<void>(resolve => { release = resolve })
      Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
        if (i.sessionID !== sid) return get(i)
        const first = ++reads === 1
        return get(i).pipe(Effect.tap(() => first ? Effect.promise(() => gate) : Effect.void))
      } })
      const finish = idle(false)
      try {
        await waitUntil(() => reads > 0, 600)
        setVisible(true)
        await waitUntil(() => !doc().pendingInstruction, 600)
        Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
          const next = args[1] as any
          if (next.id === m.id && next.autonomy.backgroundAt === undefined && doc().autonomy.backgroundAt && !setFails++) {
            target = missionDocKey(peer.store.projectToken, m.id)
            readFails = 4
            return set(...args).pipe(Effect.andThen(Effect.fail(new Error("lost write"))))
          }
          return set(...args)
        } })
      } finally { release() }
      await finish
      await nextTurn()
      assert.equal(setFails, 1)
      assert.equal(doc().autonomy.backgroundAt, undefined)
      if (mode === "renewed") {
        await idle(true)
        const newWait = doc().autonomy.backgroundAt
        await delay(500)
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [newWait, 0, 1])
      } else {
        await waitUntil(() => h.prompts.length === 2, 850)
        assert.deepEqual([doc().autonomy.backgroundAt, doc().autonomy.turns, h.prompts.length], [undefined, 1, 2])
      }
    } finally { await s.h.dispose() }
  })
}

for (const proof of ["original", "delayed", "finished", "prior busy", "new", "undated", "absent", "queued"]) {
  it(`delivery: an idle before requeue requires proof of the original execution (${proof})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const done = proof === "finished"
      const { peer, sid, saved, current, resume, created } = await suspendedOpening(h, now, done)
      if (done) assert.ok(current().autonomy.backgroundAt)
      const session = h.sessions.get(sid)!
      const busy = done ? session.time!.busy : DateTime.makeUnsafe(proof === "prior busy" ? created - 1 : now())
      session.time = { busy, idle: DateTime.makeUnsafe(now()) }
      const { prompt } = h.ctx.session
      const attempts: Array<string | undefined> = []
      let reads = 0, date = created
      Object.assign(h.ctx.session, {
        context: () => {
          if (!reads++) return Effect.promise(() => peer.handleSessionIdle(sid, Number(!done))).pipe(Effect.andThen(Effect.succeed([])))
          return Effect.succeed(proof === "absent" || (proof === "delayed" && reads <= 3) ? [] : [{ type: "user", id: saved.messageID,
            time: proof === "undated" ? undefined : { created: DateTime.makeUnsafe(date) } }])
        },
        prompt: (i: Parameters<typeof prompt>[0]) => {
          attempts.push(i.id)
          if (proof === "queued") return prompt(i)
          if (proof === "new") {
            date = now()
            session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
          }
          return Effect.fail(new Error("lost reply"))
        },
      })
      await resume()
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      await nextTurn()
      assert.deepEqual(attempts, [saved.messageID])
      const held = proof === "original" || proof === "delayed", advance = done || proof === "new"
      assert.deepEqual([current().status, !!current().pendingInstruction, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [proof === "absent" ? "paused" : "running", proof === "absent", held, Number(advance), proof === "queued" || advance ? 2 : 1])
      if (proof === "absent") assert.deepEqual(current().pendingInstruction, saved)
      if (held) {
        assert.equal(current().autonomy.openingSince, created)
        await peer.handleSessionIdle(sid, 0)
        assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
      }
    } finally { await h.dispose() }
  })
}

it("delivery: a slow native idle check does not exhaust the opening retries", async () => {
  let time = Date.now(), checking = false, release!: () => void
  const now = () => ++time
  const gate = new Promise<void>(resolve => { release = resolve })
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  try {
    const { peer, sid, saved, current, resume, created } = await suspendedOpening(h, now)
    const { get } = h.ctx.session
    h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()) }
    Object.assign(h.ctx.session, {
      context: () => Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]),
      get: (i: Parameters<typeof get>[0]) => {
        if (checking || i.sessionID !== sid) return get(i)
        checking = true
        return Effect.promise(() => gate).pipe(Effect.andThen(get(i)))
      },
    })
    const hook = peer.handleSessionIdle(sid, 1)
    await waitUntil(() => checking)
    const resuming = resume()
    await delay(550)
    const before = current().status
    release()
    await Promise.all([hook, resuming])
    assert.equal(before, "running")
    await waitUntil(() => !current().pendingInstruction, 600)
    assert.deepEqual([current().status, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], ["running", true, 0, 1])
  } finally { release(); await h.dispose() }
})

for (const prior of [true, false]) {
  it(`delivery: verifies work recorded before suspension against the message date (prior: ${prior})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { sid, saved, current, resume, created } = await suspendedOpening(h, now, true)
      const session = h.sessions.get(sid)!
      const busy = DateTime.toEpochMillis(session.time!.busy!)
      const date = prior ? busy + 1 : created
      assert.ok(date < current().autonomy.backgroundAt)
      Object.assign(h.ctx.session, { context: () => Effect.succeed([
        { type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(date) } },
      ]) })
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([current().autonomy.openingSince, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [date, !prior, 0, 1])
    } finally { await h.dispose() }
  })
}

for (const publication of ["confirmation", "resume", "completion", "second confirmation", "current", "late busy", "late busy current"]) {
  it(`delivery: revalidates provisional work when the opening date appears (${publication})`, async () => {
    let time = Date.now(), reads = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current, resume, visible } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const valid = publication.endsWith("current")
      const late = publication.startsWith("late busy")
      const first = now(), second = now(), third = now()
      const [busy, idle, created] = valid ? [second, third, first] : [first, second, third]
      const activity = { busy: DateTime.makeUnsafe(busy), idle: DateTime.makeUnsafe(idle) }
      session.time = late ? {} : activity
      const sample = publication === "confirmation" ? 3 : publication === "second confirmation" ? 5 : 4
      Object.assign(h.ctx.session, { context: () => ++reads < sample ? visible : Effect.succeed(reads === sample
        ? [{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }] : []) })
      await peer.handleSessionIdle(sid, 1)
      await waitUntil(() => current().acknowledgedOpeningID === saved.messageID, 600)
      if (sample > 3) assert.ok(current().autonomy.backgroundAt)
      if (late) session.time = activity
      if (publication === "completion" || sample === 5) {
        await peer.handleSessionIdle(sid, Number(sample === 5))
        await waitUntil(() => reads >= sample, 600)
        await nextTurn()
        await nextTurn()
      }
      if (!late && publication !== "resume" && !valid) {
        assert.deepEqual([current().autonomy.openingSince, current().autonomy.backgroundAt], [created, undefined])
      }
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([current().autonomy.openingSince, !!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [created, valid, 0, 1])
      if (valid) {
        await peer.handleSessionIdle(sid, 0)
        assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
      }
    } finally { await h.dispose() }
  })
}

for (const overlap of ["completion only", "work then completion", "completion then work"]) {
  it(`delivery: joins opening hooks during the ownership check (${overlap})`, async () => {
    let time = Date.now(), reads = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { sid, saved, current, resume, created } = await suspendedOpening(h, now)
      h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      Object.assign(h.ctx.session, { context: () => {
        reads++
        return Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }])
      } })
      const idle = (owned: boolean) => Effect.runPromise(h.idleHooks[0]!({ sessionID: sid,
        background: owned ? [{ sessionID: sid, kind: "shell" }] : [] }))
      if (overlap === "completion only") {
        await idle(false)
        await nextTurn()
        assert.deepEqual([reads, current().acknowledgedOpeningID, current().autonomy.backgroundAt, h.prompts.length],
          [0, undefined, undefined, 1])
        return
      }
      const finished = overlap === "work then completion"
      await Promise.all([idle(finished), idle(!finished)])
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [!finished, Number(finished), 1 + Number(finished)])
    } finally { await h.dispose() }
  })
}

for (const prior of [true, false]) {
  it(`delivery: a later opening date fences step usage (prior: ${prior})`, async () => {
    let time = Date.now(), reads = 0
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current } = await suspendedOpening(h, now)
      const created = now() + 2
      time = created + 2
      h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(created + (prior ? -1 : 1)) }
      Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: saved.messageID,
        time: ++reads === 1 ? undefined : { created: DateTime.makeUnsafe(created) } }]) })
      await peer.handleSessionIdle(sid, 1)
      await waitUntil(() => current().acknowledgedOpeningID === saved.messageID, 600)
      await peer.resolveSessionContext(sid, true)
      await peer.autonomy.queueUsage(work => work(), sid, now(), 5, 0.1)
      assert.deepEqual([current().autonomy.tokens, current().autonomy.openingSince, !!current().autonomy.backgroundAt],
        [prior ? 0 : 5, created, !prior])
    } finally { await h.dispose() }
  })
}

for (const reader of ["step", "work", "resume", "empty", "offline"]) {
  it(`delivery: refines an undated step receipt without sending again (${reader})`, async () => {
    let time = Date.now(), published = false
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current, resume, visible } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const dispatch = current().autonomy.openingSince
      const busy = now(), idle = now(), created = now()
      assert.ok(dispatch < busy && busy < idle && idle < created)
      const { prompt } = h.ctx.session
      const attempts: Array<string | undefined> = []
      Object.assign(h.ctx.session, {
        context: () => {
          if (!published) return visible
          if (reader === "offline") return Effect.fail(new Error("offline"))
          if (reader === "empty") return Effect.succeed([])
          return Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }])
        },
        prompt: (i: Parameters<typeof prompt>[0]) => { attempts.push(i.id); return prompt(i) },
      })
      const charge = async () => {
        await peer.resolveSessionContext(sid, true)
        await peer.autonomy.queueUsage(work => work(), sid, now(), 7, 0.1)
      }
      session.time = { busy: DateTime.makeUnsafe(dispatch - 1) }
      await charge()
      assert.equal(current().autonomy.tokens, 0)
      published = true
      const dated = reader !== "empty" && reader !== "offline"
      if (dated) session.time = { busy: DateTime.makeUnsafe(busy), idle: DateTime.makeUnsafe(idle) }
      if (reader === "work") await peer.handleSessionIdle(sid, 1)
      if (reader === "step") await charge()
      await resume()
      await waitUntil(() => !current().pendingInstruction, 800)
      await nextTurn()
      await charge()
      const state = current().autonomy
      assert.deepEqual([attempts, state.openingSince, state.backgroundAt, state.tokens, state.turns, h.prompts.length],
        [[], dated ? created : dispatch, undefined, 0, 0, 1])
    } finally { await h.dispose() }
  })
}

for (const overlap of [false, true]) {
  it(`delivery: resume keeps the message date when joining native idle verification (overlap: ${overlap})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    let release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    try {
      const { sid, saved, current, resume } = await suspendedOpening(h, now)
      const dispatch: number = current().autonomy.openingSince
      const created = dispatch + 5
      time = Math.max(time, created)
      h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(dispatch + 2), idle: DateTime.makeUnsafe(dispatch + 3) }
      const { get } = h.ctx.session
      let verifying = false
      Object.assign(h.ctx.session, {
        context: () => Effect.succeed([{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]),
        get: (i: Parameters<typeof get>[0]) => {
          if (verifying || i.sessionID !== sid) return get(i)
          verifying = true
          return Effect.promise(() => gate).pipe(Effect.andThen(get(i)))
        },
      })
      const hook = Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: sid, kind: "shell" }] }))
      await waitUntil(() => verifying)
      const resuming = overlap && resume()
      if (overlap) await nextTurn()
      release()
      await hook
      await (resuming || resume())
      await waitUntil(() => !current().pendingInstruction, 600)
      await nextTurn()
      const state = current().autonomy
      assert.deepEqual([state.openingSince, state.backgroundAt, state.turns, h.prompts.length], [created, undefined, 0, 1])
    } finally { release(); await h.dispose() }
  })
}

for (const mode of [
  "ready", "idle unavailable", "write refused", "persistent refusal", "manual Goal", "unavailable Goal",
  "later execution", "foreign message", "session unavailable",
]) {
  it(`delivery: accounts for the step independently of a joined opening idle (${mode})`, async () => {
    let time = Date.now(), failures = 0, refused = 0, first = false, returned = false
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failGoalRead: () => first && mode === "unavailable Goal",
      failSessionGet: () => {
        if (first && mode === "session unavailable") return true
        if (!failures) return false
        failures--
        return true
      } })
    try {
      const { sid, saved, current } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const created = DateTime.makeUnsafe(now())
      session.time = { busy: DateTime.makeUnsafe(now()) }
      const refuseWait = mode === "write refused" || mode === "persistent refusal"
      if (refuseWait) {
        const { set } = h.ctx.storage
        Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
          if (!(args[1] as any)?.autonomy?.backgroundAt || (mode === "write refused" && refused >= 2)) return set(...args)
          refused++
          return Effect.fail(new Error("wait write refused"))
        } })
      }
      if (mode === "manual Goal") h.goals.set(sid, {
        id: "independent", objective: "Manual", status: "active", updatedAt: now(), boot: "manual", rounds: 0, maxRounds: 10,
      })
      const bind = () => Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      const charge = (input: number, cost: number) => h.emitSessionEvent("session.step.ended", { sessionID: sid, cost,
        tokens: { input, output: 0, reasoning: 0, cache: { read: 0, write: 0 } } })
      let joined = false
      Object.assign(h.ctx.session, { context: () => {
        const message = Effect.succeed([{ type: "user", id: first && mode === "foreign message" ? "msg_other" : saved.messageID, time: { created } }])
        if (joined) return message
        joined = true
        return Effect.promise(async () => {
          if (!refuseWait && !["ready", "foreign message", "session unavailable"].includes(mode)) failures = 3
          if (mode === "later execution") session.time = { busy: DateTime.makeUnsafe(now()) }
          await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: sid, kind: "shell" }] }))
          returned = true
        }).pipe(Effect.andThen(message))
      } })
      first = true
      await bind()
      await charge(5, 0.1)
      await waitUntil(() => returned && failures === 0, 600)
      await nextTurn()
      await nextTurn()
      first = false
      h.goals.delete(sid)
      await bind()
      await charge(10, 0.2)
      await waitUntil(() => current().autonomy.tokens >= 10, 600)
      const accepted = mode === "ready" || mode === "idle unavailable" || refuseWait
      const state = current().autonomy
      if (refuseWait) assert.equal(refused, mode === "write refused" ? 2 : 4)
      assert.deepEqual([state.tokens, Math.round(state.cost * 100), state.turns, h.prompts.length], [accepted ? 15 : 10, accepted ? 30 : 20, 0, 1])
      assert.equal(!!state.backgroundAt, !["foreign message", "session unavailable", "persistent refusal"].includes(mode))
    } finally { await h.dispose() }
  })
}

for (const proof of ["published", "missing", "foreign", "later execution"]) {
  it(`delivery: a step read rechecks an empty context for a joined idle (${proof})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const { peer, sid, saved, current, resume } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const created = DateTime.makeUnsafe(now())
      session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
      let reads = 0, returned = false
      Object.assign(h.ctx.session, { context: () => {
        if (++reads === 1) return Effect.promise(async () => {
          await peer.handleSessionIdle(sid, 1)
          returned = true
          if (proof === "later execution") session.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
          return []
        })
        return Effect.succeed(proof === "missing" ? [] : [{
          type: "user", id: proof === "foreign" ? "msg_other" : saved.messageID, time: { created },
        }])
      } })
      await peer.resolveSessionContext(sid, true)
      await peer.autonomy.queueUsage(work => work(), sid, now(), 5, 0.1)
      assert.ok(returned)
      assert.equal(reads, 2)
      const { tokens, cost, backgroundAt } = current().autonomy
      const published = proof === "published"
      assert.deepEqual([tokens, cost, !!backgroundAt], published ? [5, 0.1, true] : [0, 0, false])
      if (!published) {
        assert.deepEqual(current().pendingInstruction, saved)
        return
      }
      await resume()
      await waitUntil(() => !current().pendingInstruction, 600)
      await nextTurn()
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [true, 0, 1])
      await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
    } finally { await h.dispose() }
  })
}

for (const proof of ["dated", "undated", "finished", "visible", "offline", "delayed", "missing", "foreign", "later execution"]) {
  it(`delivery: an idle after requeue survives delayed publication (${proof})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
      const sid = m.sessionID, id = m.schedules[0].automationID
      const peer = runtimeFor(h, m, now)
      const current = () => h.storageData.get(missionDocKey(peer.store.projectToken, m.id)) as any
      const { prompt } = h.ctx.session
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      try {
        await opening.waiting
        await suspendCalendar(h, root.id)
      } finally { opening.release() }
      await tick
      assert.equal(h.prompts.length, 0)
      const saved = current().pendingInstruction
      const done = proof === "finished"
      const idle = (owned: boolean) => Effect.runPromise(h.idleHooks[0]!({ sessionID: sid,
        background: owned ? [{ sessionID: sid, kind: "shell" }] : [] }))
      const attempts: Array<string | undefined> = []
      let created = 0, reads = 0, returned = false, held = false
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => {
          attempts.push(i.id)
          return prompt(i).pipe(Effect.andThen(Effect.promise(async () => {
            created = now()
            h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
            if (done) {
              await idle(true)
              held = !!current().autonomy.backgroundAt
            }
          })), Effect.andThen(Effect.fail(new Error("lost reply"))))
        },
        context: () => {
          if (!created) return Effect.succeed([])
          const visible = Effect.succeed([{ type: "user", id: proof === "foreign" ? "msg_other" : saved.messageID,
            time: proof === "undated" ? undefined : { created: DateTime.makeUnsafe(created) } }])
          if (++reads > 1) return proof === "missing" || (proof === "delayed" && reads === 2) ? Effect.succeed([]) : visible
          return Effect.promise(async () => {
            await idle(!done)
            returned = true
            if (proof === "later execution") h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(now()), idle: DateTime.makeUnsafe(now()) }
          }).pipe(Effect.andThen(
            proof === "visible" ? visible : proof === "offline" ? Effect.fail(new Error("offline")) : Effect.succeed([])))
        },
      })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      await nextTurn()
      assert.ok(returned && (!done || held))
      assert.deepEqual(attempts, [saved.messageID])
      if (proof === "missing" || proof === "foreign") {
        assert.deepEqual([current().status, current().pendingInstruction, current().autonomy.backgroundAt, h.prompts.length],
          ["paused", saved, undefined, 1])
        return
      }
      const advance = done || proof === "later execution"
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [!advance, Number(advance), 1 + Number(advance)])
      if (!advance) await idle(false)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
    } finally { await h.dispose() }
  })
}

for (const proof of ["dated", "undated", "foreign", "completion", "unavailable", "exhausted"]) {
  it(`delivery: the final Goal read can reveal an opening before requeue (${proof})`, async () => {
    let time = Date.now(), onGoal: (() => Promise<void>) | undefined
    const now = () => ++time
    let failures = 0
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failSessionGet: () => {
        if (!failures) return false
        failures--
        return true
      }, beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { peer, sid, saved, current, resume } = await suspendedOpening(h, now)
      const original = current().autonomy.openingSince
      const created = now()
      const { prompt } = h.ctx.session
      const attempts: Array<string | undefined> = []
      let reads = 0, returned = false
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => { attempts.push(i.id); return prompt(i) },
        context: () => Effect.succeed(++reads === 1 || (reads > 2 && proof === "unavailable") ? [] : [{
          type: "user", id: proof === "foreign" ? "msg_other" : saved.messageID,
          time: proof === "undated" ? undefined : { created: DateTime.makeUnsafe(created) },
        }]),
      })
      onGoal = async () => {
        if (!reads) return
        onGoal = undefined
        h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
        if (proof === "completion") {
          const { get } = h.ctx.session
          Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
            Object.assign(h.ctx.session, { get })
            return Effect.promise(() => peer.handleSessionIdle(sid, 0)).pipe(Effect.andThen(get(i)))
          } })
        }
        if (proof === "unavailable") failures = 3
        if (proof === "exhausted") failures = 9
        await peer.handleSessionIdle(sid, 1)
        returned = true
      }
      await resume()
      await waitUntil(() => !current().pendingInstruction || current().status === "paused", 800)
      await nextTurn()
      assert.ok(returned && reads >= 2)
      assert.equal(failures, 0)
      const missing = proof === "foreign"
      assert.deepEqual(attempts, missing ? [saved.messageID] : [])
      if (proof === "exhausted") {
        assert.deepEqual([reads, current().status, current().pendingInstruction, current().autonomy.backgroundAt, h.prompts.length],
          [4, "paused", saved, undefined, 1])
        assert.deepEqual([current().acknowledgedOpeningID, current().autonomy.openingSince], [saved.messageID, created])
        Object.assign(h.ctx.session, { context: () => Effect.succeed([]) })
        await resume()
        await waitUntil(() => h.prompts.length > 1, 600)
        assert.deepEqual([current().pendingInstruction, current().autonomy.turns, attempts, h.prompts.length], [undefined, 1, [], 2])
        return
      }
      if (proof === "completion") {
        assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
        return
      }
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length], [!missing, 0, missing ? 2 : 1])
      if (!missing) {
        assert.equal(current().autonomy.openingSince, proof === "undated" ? original : created)
        await peer.handleSessionIdle(sid, 0)
        assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
      }
    } finally { await h.dispose() }
  })
}

for (const failure of ["wait write", "wait write then end", "end read", "end write", "end read paused", "end write paused"]) {
  it(`delivery: retries a joined observation before releasing the opening (${failure})`, async () => {
    let time = Date.now(), failures = 0, writes = 0, joined = false
    let onGoal: (() => Promise<void>) | undefined
    const now = () => ++time
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failSessionGet: () => { if (!failures) return false; failures--; return true },
      beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { peer, sid, saved, current, resume, created } = await suspendedOpening(h, now)
      const session = h.sessions.get(sid)!
      const wait = failure.startsWith("wait")
      const { set } = h.ctx.storage
      session.time = { busy: DateTime.makeUnsafe(now()) }
      const observe = async () => {
        joined = true
        await peer.handleSessionIdle(sid, Number(wait))
        if (failure.startsWith("end read")) failures = 3
        else writes = wait ? 4 : 2
      }
      Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
        const doc = args[1] as any
        if (!writes || doc?.id !== current().id || !!doc.autonomy.backgroundAt !== wait) return set(...args)
        writes--
        return Effect.fail(new Error("offline"))
      } })
      Object.assign(h.ctx.session, { context: () => Effect.promise(async () => {
        if (wait && !joined) await observe()
        return [{ type: "user", id: saved.messageID, time: { created: DateTime.makeUnsafe(created) } }]
      }) })
      if (!wait) {
        await peer.handleSessionIdle(sid, 1)
        await waitUntil(() => current().acknowledgedOpeningID === saved.messageID, 600)
        assert.ok(current().autonomy.backgroundAt)
        onGoal = async () => { onGoal = undefined; await observe() }
      }
      session.time.idle = DateTime.makeUnsafe(now())
      await peer.resolveSessionContext(sid, true)
      await peer.autonomy.queueUsage(work => work(), sid, now(), 5, 0.1)
      assert.deepEqual([joined, failures, writes, current().autonomy.tokens], [true, 0, 0, 5])
      if (failure === "wait write then end") {
        assert.equal(current().autonomy.backgroundAt, undefined)
        await peer.handleSessionIdle(sid, 0)
      }
      const control = (action: string) => h.callRpc("control", { missionID: current().id, action, graceful: true })
      if (failure.endsWith(" paused")) {
        assert.ok(current().autonomy.backgroundAt)
        await control("pause")
        assert.equal(current().status, "paused")
        assert.equal(current().acknowledgedOpeningID, saved.messageID)
      }
      await resume()
      if (failure.endsWith(" paused") && current().status === "paused") await control("resume")
      await waitUntil(() => !current().pendingInstruction, 600)
      await nextTurn()
      const held = failure === "wait write"
      assert.deepEqual([!!current().autonomy.backgroundAt, current().autonomy.turns, h.prompts.length],
        [held, Number(!held), held ? 1 : 2])
      if (held) await peer.handleSessionIdle(sid, 0)
      assert.deepEqual([current().autonomy.turns, h.prompts.length], [1, 2])
    } finally { await h.dispose() }
  })
}

for (const stage of ["Goal", "session", "unavailable Goal"]) {
  it(`delivery: a step's ${stage} read can await the end of its opening work`, async () => {
    let time = Date.now(), onGoal: (() => Promise<void>) | undefined
    const now = () => ++time
    let fail = false
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now,
      failGoalRead: () => {
        if (!fail) return false
        fail = false
        return true
      }, beforeGoalRead: async () => { await onGoal?.() } })
    try {
      const { peer, sid, current, visible, resume } = await suspendedOpening(h, now)
      let returned = false, started = false
      const finish = async () => {
        started = !!current().autonomy.backgroundAt
        await peer.handleSessionIdle(sid, 0)
        returned = true
      }
      const { get } = h.ctx.session
      Object.assign(h.ctx.session, {
        context: () => Effect.promise(async () => {
          Object.assign(h.ctx.session, { context: () => visible })
          await peer.handleSessionIdle(sid, 1)
        }).pipe(Effect.andThen(visible)),
        get: (i: Parameters<typeof get>[0]) => {
          if (stage !== "session" || !current().autonomy.backgroundAt) return get(i)
          Object.assign(h.ctx.session, { get })
          return Effect.promise(finish).pipe(Effect.andThen(get(i)))
        },
      })
      const unavailable = stage === "unavailable Goal"
      if (stage !== "session") onGoal = async () => { onGoal = undefined; await finish(); fail = unavailable }
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.1,
        tokens: { input: 3, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
      await waitUntil(() => started, 600)
      await waitUntil(() => returned && !fail && (unavailable || current().autonomy.tokens === 5), 600)
      await nextTurn()
      assert.deepEqual([current().autonomy.backgroundAt, current().autonomy.tokens, current().autonomy.cost, h.prompts.length],
        [undefined, unavailable ? 0 : 5, unavailable ? 0 : 0.1, 1])
      h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
      await resume()
      await waitUntil(() => h.prompts.length > 1, 600)
      assert.deepEqual([current().pendingInstruction, current().autonomy.turns, h.prompts.length], [undefined, 1, 2])
    } finally { await h.dispose() }
  })
}

it("delivery: owned work ending inside a restored prompt releases only its own turn", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
  try {
    const m = await h.callRpc("create", { ...brief, schedules })
    const sid = m.sessionID, id = m.schedules[0].automationID
    const { store } = runtimeFor(h, m)
    const { prompt } = h.ctx.session
    const opening = holdOpening(h)
    const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
    try {
      await opening.waiting
      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
    } finally { opening.release() }
    const { runID } = await tick
    let held = false
    Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.tap(() =>
      Effect.promise(async () => {
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: sid, kind: "shell" }] }))
        const before = (await store.get(m.id))!
        held = !!before.autonomy?.backgroundAt && before.autonomy.turns === 0 && !!before.pendingInstruction
        h.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(Date.now() + 1) }
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      }))) })
    await h.callRpc("control", { missionID: m.id, action: "resume" })
    assert.ok(held)
    await waitUntil(() => h.prompts.length > 1, 600)
    await nextTurn()
    const current = (await store.get(m.id))!
    assert.deepEqual([current.runs[0]?.id, current.pendingInstruction, current.autonomy?.turns, current.autonomy?.backgroundAt],
      [runID, undefined, 1, undefined])
    assert.equal(h.prompts.length, 2)
  } finally { await h.dispose() }
})

for (const mode of ["release", "startup", "busy", "old idle", "background", "quota", "owned", "foreign", "finished", "paused", "during resume"]) {
  const work = ["owned", "foreign", "finished", "paused", "during resume"].includes(mode)
  it(`${work ? "delivery" : "identity"}: reconciles a delivered autonomous opening after an idle under suspension (${mode})`, async () => {
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const prompt = "Review the release"
      const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [{ ...schedules[0], kind: "prompt", prompt }] })
      const id = child.schedules[0].automationID, sid = child.sessionID
      const { prompt: send } = h.ctx.session
      const idle = (owner?: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID: sid,
        background: owner ? [{ sessionID: owner, kind: "shell" }] : [] }))
      let messageID: string | undefined, attempts = 0, contexts = 0
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof send>[0]) => {
          if (++attempts !== 1) return send(i)
          messageID = i.id
          return send(i).pipe(Effect.andThen(Effect.never))
        },
        context: () => {
          if (mode === "startup" && !contexts++) return Effect.fail(new Error("offline"))
          const visible = Effect.succeed([{ type: "user", id: messageID }])
          return mode === "during resume" ? Effect.promise(() => idle(sid)).pipe(Effect.andThen(visible)) : visible
        },
      })
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      await waitUntil(() => h.prompts.length === 1)
      await suspendCalendar(h, root.id)
      const { runID } = await tick
      const runtime = runtimeFor(h, child)
      const before = (await runtime.store.get(child.id))!
      assert.ok(messageID && before.pendingInstruction?.messageID === messageID)
      const since = before.autonomy!.since
      await waitUntil(() => Date.now() > since)
      h.sessions.get(sid)!.time = mode === "busy" ? { busy: DateTime.makeUnsafe(Date.now()) }
        : { idle: DateTime.makeUnsafe(mode === "old idle" ? since - 1 : Date.now()) }
      if (mode === "release" || mode === "startup") await idle()
      if (mode === "background") await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [{ sessionID: sid }] }))
      if (mode === "quota") {
        h.sessions.get(sid)!.outcome = "failed"
        await h.emitSessionEvent("session.execution.failed", { sessionID: sid, error: { status: 429, message: "Quota" } })
        await nextTurn()
        await nextTurn()
      }
      if (work && mode !== "during resume") {
        await idle(mode === "foreign" ? "ses_other" : sid)
        if (mode === "finished") await idle()
        await nextTurn()
      }
      if (mode === "paused") await h.callRpc("control", { missionID: child.id, action: "pause", graceful: true })
      assert.equal(h.prompts.length, 1)
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      if (mode === "startup") {
        assert.equal(contexts, 1)
        assert.ok((await runtime.store.get(child.id))?.pendingInstruction)
        await h.dispose() // Only the new runtime can take over the pending receipt.
        await runtime.reconcileStartup({ missionIDs: [child.id] })
      }
      const waiting = mode === "owned" || mode === "paused" || mode === "during resume"
      if (waiting) {
        await nextTurn()
        const held = (await runtime.store.get(child.id))!
        assert.deepEqual([held.pendingInstruction, held.autonomy?.turns, held.autonomy?.stalls, h.prompts.length], [undefined, 0, 0, 1])
        assert.ok(held.autonomy?.backgroundAt)
        await idle()
      }
      const advance = work || mode === "release" || mode === "startup"
      if (advance) await waitUntil(() => h.prompts.length > 1, 600)
      await nextTurn()
      const current = (await runtime.store.get(child.id))!
      if (mode === "quota") {
        assert.equal(current.autonomy!.phase, "quota")
        assert.equal(current.autonomy!.attempts, 1)
        assert.ok(current.autonomy!.retryAt! > since + 59_000)
      }
      assert.deepEqual([current.runs.length, current.runs[0]?.id, current.pendingInstruction], [1, runID, undefined])
      assert.equal(current.autonomy!.turns, Number(advance))
      if (mode !== "background") assert.equal(current.autonomy!.backgroundAt, undefined)
      assert.equal(attempts, 1)
      assert.equal(h.prompts.length, 1 + Number(advance))
      assert.deepEqual(h.prompts.filter(p => p.text === prompt).map(p => p.sessionID), [sid])
      if (mode === "background") {
        assert.ok(current.autonomy!.backgroundAt)
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
        assert.equal((await runtime.store.get(child.id))?.autonomy?.turns, 1)
      }
    } finally { await h.dispose() }
  })
}

for (const restoring of [true, false]) for (const nested of [true, false]) {
  it(`identity: an interrupt committed during the last Goal read revokes the opening (restoring: ${restoring}, nested: ${nested})`, async () => {
    let interrupt: (() => Promise<void>) | undefined
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, beforeGoalRead: async () => {
      const once = interrupt
      interrupt = undefined
      await once?.()
    } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const branch = restoring && nested ? await h.callRpc("create", { ...brief, parentID: root.id, start: false }) : undefined
      const prompt = "Verify the original release"
      const m = await h.callRpc("create", { ...brief, parentID: branch?.id ?? (nested || restoring ? root.id : null),
        schedules: [{ ...schedules[0], kind: "prompt", prompt }] })
      const id = m.schedules[0].automationID, sid = m.sessionID
      const { store } = runtimeFor(h, m)
      const key = missionDocKey(store.projectToken, m.id)
      let returned = false
      const revoke = async () => {
        await h.emitUserInterrupt(sid)
        await waitUntil(() => (h.storageData.get(key) as any).status === "paused"
          && ![...childInterrupts].some(event => event.sessionID === sid), 600)
        returned = true
      }
      const opening = restoring && holdOpening(h)
      if (!restoring) interrupt = revoke
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
      if (opening) {
        try {
          await opening.waiting
          await suspendCalendar(h, root.id)
        } finally { opening.release() }
      }
      const { runID } = await tick
      if (restoring) {
        interrupt = revoke
        await h.callRpc("update", { missionID: branch?.id ?? m.id, parentID: null })
      }
      await waitUntil(() => returned, 800)
      await nextTurn()
      const paused = (await store.get(m.id))!
      assert.deepEqual([paused.status, paused.autonomy?.phase, h.prompts.length], ["paused", "interrupted", 0])
      assert.equal(paused.pendingInstruction?.runID, runID)
      await h.callRpc("control", { missionID: m.id, action: "resume" })
      await waitUntil(() => h.prompts.length > 0)
      const active = (await store.get(m.id))!
      assert.deepEqual([active.status, active.runs.length, active.runs[0]?.id, active.pendingInstruction], ["running", 1, runID, undefined])
      assert.deepEqual(h.prompts.map(p => p.text), [prompt])
    } finally { await h.dispose() }
  })
}

it("identity: restores a Goal instruction after a failed document read following context", async () => {
  let armed = false, failed = false
  const h = await createMockPluginHarness({ skipStartupReconcile: true, failStorageGet: () => armed && !failed && (failed = true) })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
    const id = m.schedules[0].automationID
    const opening = holdOpening(h)
    const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), m.sessionID, id)
    try {
      await opening.waiting
      await suspendCalendar(h, root.id)
    } finally { opening.release() }
    const { runID } = await tick
    const { store } = runtimeFor(h, m)
    const receipt = (await store.get(m.id))!.pendingInstruction!
    const ids: Array<string | undefined> = []
    const { prompt } = h.ctx.session
    Object.assign(h.ctx.session, {
      context: () => Effect.sync(() => { armed = true; return [] }),
      prompt: (i: Parameters<typeof prompt>[0]) => { ids.push(i.id); return prompt(i) },
    })
    await h.callRpc("update", { missionID: m.id, parentID: null })
    await waitUntil(() => failed)
    await waitUntil(() => h.prompts.length === 1, 700)
    const current = (await store.get(m.id))!
    assert.deepEqual(ids, [receipt.messageID])
    assert.deepEqual(h.prompts.map(p => p.text), [receipt.text])
    assert.deepEqual([current.runs[0]?.id, current.pendingInstruction, h.commands.length], [runID, undefined, 1])
  } finally { await h.dispose() }
})

for (const fault of [
  "context", "goal", "both", "delivered", "persistent", "replacement", "suspension", "stop", "lost reply", "overlap",
]) {
  it(`rechecks only the pending instruction's unavailable reads after graceful resume (${fault})`, async () => {
    let target = "", contexts = 0, failures = 0
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: id => {
        if (id !== target || !contexts || fault === "context") return false
        if (fault !== "persistent" && failures) return false
        failures++
        return true
      } })
    try {
      const ancestor = await h.callRpc("create", { ...brief, schedules })
      const root = await h.callRpc("create", { ...brief, parentID: ancestor.id })
      const prompt = "Review the release notes"
      const child = await h.callRpc("create", { ...brief, parentID: root.id,
        schedules: [{ ...schedules[0], kind: "prompt", prompt }] })
      const id = child.schedules[0].automationID
      target = child.sessionID
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), target, id)
      try {
        await opening.waiting
        await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
      } finally { opening.release() }
      const { runID } = await tick
      const { store } = runtimeFor(h, root)
      const receipt = (await store.get(child.id))?.pendingInstruction
      assert.equal(receipt?.runID, runID)
      const { prompt: send } = h.ctx.session
      const uncertain = fault === "lost reply" || fault === "overlap"
      Object.assign(h.ctx.session, {
        context: () => {
          if (++contexts === 1 && (fault === "context" || fault === "both")) return Effect.fail(new Error("offline"))
          return Effect.succeed(fault === "delivered" && contexts > 1 ? [{ id: receipt!.messageID, type: "user" }] : [])
        },
        prompt: (i: Parameters<typeof send>[0]) => uncertain
          ? send(i).pipe(Effect.andThen(Effect.fail(new Error("lost reply")))) : send(i),
      })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      const live = h.goals.get(target)!
      assert.equal(live.status, "active")
      const delivered = () => h.prompts.filter(p => p.sessionID === target).map(p => p.text)
      if (fault === "replacement") h.goals.set(target, { ...live, id: "foreign" })
      else if (fault === "suspension") await suspendCalendar(h, ancestor.id)
      else if (fault === "stop") await h.callRpc("control", { missionID: child.id, action: "stop" })
      else if (fault === "overlap") await h.callRpc("control", { missionID: root.id, action: "resume" })
      else if (fault === "goal") {
        await h.emitGoalChanged(target, live)
        await Effect.runPromise(h.idleHooks[0]!({ sessionID: target, background: [] }))
      }
      const expected = uncertain || ["context", "goal", "both"].includes(fault)
      if (!expected || uncertain) await new Promise(resolve => setTimeout(resolve, 700))
      else await waitUntil(() => delivered().length > 0, 700)
      const saved = await store.get(child.id)
      assert.deepEqual(delivered(), expected ? [prompt] : [])
      assert.equal(opening.attempts, expected ? 2 : 1)
      assert.equal(saved?.runs.at(-1)?.id, runID)
      if (fault === "persistent") assert.equal(contexts, 3)
      if (uncertain || ["persistent", "replacement", "suspension"].includes(fault)) assert.deepEqual(saved?.pendingInstruction, receipt)
      else assert.equal(saved?.pendingInstruction, undefined)
    } finally { await h.dispose() }
  })
}

for (const autonomous of [true, false]) for (const mode of [
  "calendar", "graceful", "already delivered", "unavailable", "stopped", "replaced goal",
  "replacement during inventory", "suspension during verification",
]) {
  if (autonomous && (mode === "replaced goal" || mode === "replacement during inventory")) continue
  it(`${autonomous ? "projection: " : ""}restores only the missing instruction of the resumed pass (${mode})`, async () => {
    let suspend: (() => Promise<void>) | undefined
    const h = await createMockPluginHarness({ autonomous, skipStartupReconcile: true, beforeGoalRead: async () => {
      const once = suspend
      suspend = undefined
      await once?.()
    } })
    try {
      const ancestor = mode === "suspension during verification" && await h.callRpc("create", { ...brief, schedules })
      const root = await h.callRpc("create", { ...brief, schedules, parentID: ancestor ? ancestor.id : null })
      const prompt = "Check the release notes"
      const rule = { ...schedules[0], kind: "prompt", prompt }
      const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [rule] })
      const id = child.schedules[0].automationID
      const send = h.ctx.session.prompt
      const ids: Array<string | undefined> = []
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof send>[0]) => {
          ids.push(i.id)
          return mode === "already delivered" && ids.length === 1 ? send(i).pipe(Effect.andThen(Effect.never)) : send(i)
        },
      })
      const opening = holdOpening(h)
      const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)
      try {
        await opening.waiting
        if (mode === "already delivered") {
          opening.release()
          await waitUntil(() => h.prompts.length === 1)
          Object.assign(h.ctx.session, { context: () => Effect.succeed([{ type: "user", id: ids[0] }]) })
        }
        if (mode === "graceful") await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
        else await suspendCalendar(h, root.id)
      } finally { opening.release() }
      const { runID, outcome } = await tick
      assert.equal(outcome, "fired")
      assert.equal(h.prompts.length, mode === "already delivered" ? 1 : 0)
      if (mode === "unavailable") Object.assign(h.ctx.session, { context: () => Effect.fail(new Error("offline")) })
      if (mode === "stopped") await h.callRpc("control", { missionID: child.id, action: "stop" })
      if (mode === "replaced goal") h.goals.set(child.sessionID, { ...h.goals.get(child.sessionID)!, id: "replacement" })
      if (mode === "calendar") await h.callRpc("update", { missionID: child.id, schedules: [{ ...rule, prompt: "Next pass" }] })
      const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
      if (ancestor) {
        suspend = () => suspendCalendar(h, ancestor.id)
        await resume()
        assert.equal((await h.callRpc("document", { missionID: ancestor.id })).mission.status, "paused")
        assert.deepEqual(h.prompts, [])
        assert.equal((await runtimeFor(h, root).store.get(child.id))?.pendingInstruction?.messageID, ids[0])
        await h.callRpc("control", { missionID: ancestor.id, action: "resume" })
      }
      if (mode === "replacement during inventory") {
        const original = h.goals.get(child.sessionID)!
        const { scan } = h.ctx.storage
        let checking = false
        Object.assign(h.ctx.session, { context: () => Effect.sync(() => { checking = true; return [] }) })
        Object.assign(h.ctx.storage, {
          scan: (...args: Parameters<typeof scan>) => scan(...args).pipe(Effect.tap(() => Effect.sync(() => {
            if (!checking) return
            Object.assign(h.ctx.storage, { scan })
            h.goals.set(child.sessionID, { ...original, id: "replacement" })
          }))),
        })
        await resume()
        assert.equal(h.goals.get(child.sessionID)?.id, "replacement")
        assert.deepEqual(h.prompts, [])
        assert.equal((await runtimeFor(h, root).store.get(child.id))?.pendingInstruction?.messageID, ids[0])
        h.goals.set(child.sessionID, original)
      }
      await resume()
      if (mode === "unavailable") {
        assert.equal(opening.attempts, 1)
        Object.assign(h.ctx.session, { context: () => Effect.succeed([]) })
      }
      await resume()
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.runs.length, 1)
      assert.equal(mission.runs[0].id, runID)
      const stale = mode === "stopped" || mode === "replaced goal"
      assert.deepEqual(h.prompts.map(p => p.text), stale ? [] : [prompt])
      assert.equal(opening.attempts, stale || mode === "already delivered" ? 1 : 2)
      if (!stale) {
        assert.ok(ids[0])
        assert.equal(new Set(ids).size, 1)
      }
    } finally { await h.dispose() }
  })
}

it("revokes the opening after a calendar suspension write loses its acknowledgement", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalCommand: () => true })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const opening = holdOpening(h)
    const launch = h.callRpc("create", { ...brief, parentID: root.id })
    const { set } = h.ctx.storage
    let lost = false
    try {
      await opening.waiting
      Object.assign(h.ctx.storage, {
        set: (...args: Parameters<typeof set>) => {
          if (lost || !args[0].endsWith(`/${root.id}`) || (args[1] as { status?: string }).status !== "paused") return set(...args)
          lost = true
          return set(...args).pipe(Effect.andThen(Effect.fail(new Error("lost acknowledgement"))))
        },
      })
      await suspendCalendar(h, root.id)
      assert.equal((await h.callRpc("document", { missionID: root.id })).mission.status, "paused")
    } finally { opening.release() }
    const child = await launch
    assert.ok(lost)
    assert.deepEqual([h.prompts.length, child.status, child.runs[0].status], [0, "failed", "failed"])
  } finally { await h.dispose() }
})

for (const state of ["active", "paused goal", "replacement", "partial stop"]) {
  it(`only queues a report to the active coordinator under a suspended calendar (${state})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const parent = await h.callRpc("create", { ...brief, parentID: root.id })
      const leaf = await h.callRpc("create", { ...brief, parentID: parent.id })
      await suspendCalendar(h, root.id)
      const sid = parent.sessionID
      const active = h.goals.get(sid)!
      const { command, prompt } = h.ctx.session
      if (state === "partial stop") {
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "clear"
            ? Effect.fail(new Error("clear refused")) : command(i),
        })
        await assert.rejects(h.callRpc("control", { missionID: root.id, action: "stop" }), conflict)
        assert.ok((await runtimeFor(h, root).store.get(root.id))?.pendingStopSessionIDs)
        Object.assign(h.ctx.session, { command })
      }
      if (state === "paused goal") h.goals.set(sid, { ...active, status: "paused", reason: "Paused by the user" })
      if (state === "replacement") h.goals.set(sid, { ...active, id: "other" })
      const notices: Array<Parameters<typeof prompt>[0]> = []
      Object.assign(h.ctx.session, {
        prompt: (i: Parameters<typeof prompt>[0]) => { notices.push(i); return prompt(i) },
      })
      const before = h.goals.get(sid)
      const report = await h.callTool("mission_report", { outcome: "completed", summary: "Review passed" }, leaf.sessionID)
      const { mission } = await h.callRpc("document", { missionID: parent.id })
      assert.deepEqual([mission.status, mission.nodes[0].status], ["running", "completed"])
      assert.deepEqual(h.goals.get(sid), before)
      assert.equal(report.notifiedParent, state === "active")
      if (state === "active") {
        assert.equal(notices.length, 1)
        assert.equal(notices[0]!.sessionID, sid)
        assert.equal(notices[0]!.delivery, "queue")
        assert.equal(notices[0]!.resume, false)
        assert.match(notices[0]!.text, /Review passed/)
        await h.callRpc("control", { missionID: root.id, action: "resume" })
      }
      assert.equal(notices.length, state === "active" ? 1 : 0)
      assert.equal(h.commands.some(c => c.text === "resume"), false)
    } finally { await h.dispose() }
  })
}

for (const refused of [false, true]) {
  it(`settles a pending parent notice against the pause outcome (refused: ${refused})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: parent.id })
      const before = h.prompts.length
      const notice = holdOpening(h)
      const report = h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID)
      try {
        await notice.waiting
        if (refused) Object.assign(h.ctx.session, { command: () => Effect.fail(new Error("pause refused")) })
        const pause = h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
        if (refused) await assert.rejects(pause, conflict)
        else await pause
      } finally { notice.release() }
      assert.equal((await report).notifiedParent, refused)
      const { mission } = await h.callRpc("document", { missionID: parent.id })
      assert.deepEqual([mission.status, mission.nodes[0].status], [refused ? "running" : "paused", "completed"])
      assert.equal(h.goals.get(parent.sessionID)?.status, refused ? "active" : "paused")
      assert.deepEqual(h.prompts.slice(before).map(p => p.sessionID), refused ? [parent.sessionID] : [])
    } finally { await h.dispose() }
  })
}

for (const retry of [false, true]) for (const variant of ["applied", "replaced", "different objective"]) {
  it(`cleans up only the initial goal of an undelivered child after a lost reply (${variant}, retry: ${retry})`, async () => {
    let missing = false
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: () => { const once = missing; missing = false; return once } })
    try {
      const root = await h.callRpc("create", brief)
      const before = h.commands.length
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
          : command(i).pipe(Effect.tap(() => Effect.sync(() => {
            missing = retry
            if (variant === "different objective") h.goals.set(i.sessionID, { ...h.goals.get(i.sessionID)!, objective: "Independent" })
          })), Effect.andThen(Effect.fail(new Error("lost acknowledgement")))),
        prompt: (i: { sessionID: string }) => Effect.sync(() => {
          if (variant === "replaced") h.goals.set(i.sessionID, { ...h.goals.get(i.sessionID)!, id: "replacement" })
        }).pipe(Effect.andThen(Effect.fail(new Error("opening refused")))),
      })
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      const { mission } = await h.callRpc("document", { missionID: root.id })
      assert.deepEqual([child.status, child.runs[0].status, mission.nodes[0].status], ["failed", "failed", "failed"])
      const live = h.goals.get(child.sessionID)
      assert.equal(h.commands.slice(before).filter(c => c.text === "clear").length, variant === "applied" ? 1 : 0)
      if (variant === "applied") assert.equal(live, null)
      if (variant === "replaced") assert.equal(live?.id, "replacement")
      if (variant === "different objective") assert.equal(live?.objective, "Independent")
    } finally { await h.dispose() }
  })
}

it("restores the full scheduled Mission brief once, including the admitted notes and trigger", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const notes = `${"例".repeat(24_000)}\nCheck the release notes`
    const child = await h.callRpc("create", { ...brief, objective: "A".repeat(MISSION_OBJECTIVE_MAX),
      notes, schedules, parentID: root.id })
    const id = child.schedules[0].automationID
    const { prompt } = h.ctx.session
    const attempts: Array<Parameters<typeof prompt>[0]> = []
    Object.assign(h.ctx.session, {
      prompt: (i: Parameters<typeof prompt>[0]) => { attempts.push(i); return prompt(i) },
    })
    const opening = holdOpening(h)
    const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)
    try {
      await opening.waiting
      await suspendCalendar(h, root.id)
    } finally { opening.release() }
    const { outcome, runID } = await tick
    assert.equal(outcome, "fired")
    assert.equal(h.prompts.length, 0)
    assert.ok(attempts[0]!.text.includes(notes))
    assert.match(attempts[0]!.text, /Trigger: Schedule "Daily"/)
    assert.ok(!h.goals.get(child.sessionID)?.objective.includes("Check the release notes"))
    await h.callRpc("update", { missionID: child.id, notes: "Next pass" })
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    assert.equal(h.prompts.length, 1)
    assert.equal(h.prompts[0]!.text, attempts[0]!.text)
    assert.ok(attempts[0]!.id)
    assert.deepEqual(attempts.map(i => i.id), [attempts[0]!.id, attempts[0]!.id])
    const saved = await runtimeFor(h, root).store.get(child.id)
    assert.equal(saved?.pendingInstruction, undefined)
    assert.deepEqual(saved?.runs.map(r => r.id), [runID])
  } finally { await h.dispose() }
})

for (const armed of [false, true]) {
  it(`publishes the actual scheduled outcome when an opening is revoked (armed: ${armed})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalCommand: () => !armed })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const child = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
      const id = child.schedules[0].automationID
      const opening = holdOpening(h)
      const pending = h.callTool("codenomad_mission_tick", tickArgs(h, id), child.sessionID, id)
      try {
        await opening.waiting
        await suspendCalendar(h, root.id)
      } finally { opening.release() }
      const tick = await pending
      const { mission } = await h.callRpc("document", { missionID: child.id })
      const run = mission.runs.at(-1)
      assert.equal(h.prompts.length, 0)
      assert.equal(run.status, armed ? "running" : "failed")
      assert.equal(tick.runID, run.id)
      assert.equal(tick.outcome, mission.schedules[0].lastOutcome)
      assert.equal(tick.reason, armed ? undefined : "not-delivered")
    } finally { await h.dispose() }
  })
}

for (const timing of ["before", "during", "manual pause"]) {
  it(`recovers an unseen initial goal blocked by calendar suspension (${timing})`, async () => {
    let target = "", calendar = "", reads = 0
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => {
        if (id === target && ++reads === 2 && timing === "during") await suspendCalendar(h, calendar)
      } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      calendar = root.id
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, { command: () => Effect.void })
      const opening = holdOpening(h)
      const launch = h.callRpc("create", { ...brief, parentID: root.id, start: true })
      try {
        await opening.waiting
        if (timing !== "during") await suspendCalendar(h, calendar)
      } finally { opening.release() }
      const child = await launch
      Object.assign(h.ctx.session, { command })
      target = child.sessionID
      const runtime = runtimeFor(h, root)
      assert.ok((await runtime.store.get(child.id))?.goal?.armingObjective)
      assert.equal(await runtime.reconcileStartup({ missionIDs: [child.id], retryDelayMs: 0 }), 0)
      assert.equal((await runtime.store.get(calendar))?.status, "paused")
      assert.equal(h.goals.has(target), false)
      if (timing === "manual pause") h.goals.set(target, {
        id: "another", status: "paused", reason: "Paused by the user", objective: "Independent",
        updatedAt: child.updatedAt + 1, rounds: 0, maxRounds: 20, boot: "boot_1",
      })
      await h.callRpc("control", { missionID: calendar, action: "resume" })
      if (timing === "manual pause") await new Promise(resolve => setTimeout(resolve, 300))
      else await waitUntil(() => h.goals.get(target)?.status === "active", 850)
      const after = await runtime.store.get(child.id)
      if (timing !== "manual pause") {
        assert.equal(after?.goal?.goalID, h.goals.get(target)?.id)
        assert.equal(after?.goal?.blockedRestart, undefined)
        await h.callRpc("control", { missionID: calendar, action: "resume" })
        await new Promise(resolve => setImmediate(resolve))
      }
      assert.equal(h.commands.length, timing === "manual pause" ? 0 : 1)
      assert.equal(h.goals.get(target)?.status, timing === "manual pause" ? "paused" : "active")
      assert.deepEqual(after?.runs, child.runs)
      if (timing !== "during") assert.equal(h.prompts.length, 0)
    } finally { await h.dispose() }
  })
}

it("remembers a restart blocked during the final goal read of a change event", async () => {
  let target = "", calendar = ""
  const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
    beforeGoalRead: async id => {
      if (id !== target) return
      target = ""
      await suspendCalendar(h, calendar)
    } })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const sid = child.sessionID
    target = sid
    calendar = root.id
    const active = h.goals.get(sid)!
    await h.emitGoalChanged(sid, { ...active, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: active.updatedAt + 1 })
    assert.equal((await h.callRpc("document", { missionID: calendar })).mission.status, "paused")
    assert.equal(h.goals.get(sid)?.status, "paused")
    await h.callRpc("control", { missionID: calendar, action: "resume" })
    await waitUntil(() => h.goals.get(sid)?.status === "active", 850)
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    assert.equal(h.goals.get(sid)?.id, active.id)
  } finally { await h.dispose() }
})

for (const mode of ["unarmed", "armed", "start", "moved in", "moved out"]) {
  it(`revokes only pending openings under the suspended calendar (${mode})`, async () => {
    const armed = mode === "armed" || mode === "start"
    const movedOut = mode === "moved out"
    let refused = false
    const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalCommand: () => refused })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const sibling = await h.callRpc("create", { ...brief, parentID: root.id })
      const active = h.goals.get(sibling.sessionID)
      const branch = mode.startsWith("moved") && await h.callRpc("create", {
        ...brief, start: false, parentID: movedOut ? root.id : null,
      })
      const notes = "Manual run: inspect the release notes"
      const input = { ...brief, notes, parentID: branch ? branch.id : root.id }
      const draft = mode === "start" && await h.callRpc("create", { ...input, start: false })
      const prompts = h.prompts.length
      const opening = holdOpening(h)
      refused = !armed
      const launch = draft ? h.callRpc("control", { missionID: draft.id, action: "start" }).then(r => r.mission)
        : h.callRpc("create", { ...input, start: true })
      try {
        await opening.waiting
        if (branch) await h.callRpc("update", { missionID: branch.id, parentID: movedOut ? null : root.id })
        await suspendCalendar(h, root.id)
      } finally { opening.release() }
      const child = await launch
      assert.equal(h.prompts.length - prompts, movedOut ? 1 : 0)
      const current = (await h.callRpc("document", { missionID: child.id })).mission
      assert.equal(current.status, armed || movedOut ? "running" : "failed")
      assert.equal(current.runs.at(-1).status, current.status)
      assert.equal(h.goals.get(child.sessionID)?.status, armed ? "active" : undefined)
      assert.deepEqual(h.goals.get(sibling.sessionID), active)
      assert.deepEqual(h.interruptedSessions, [])
      refused = false
      if (armed) await h.callRpc("update", { missionID: child.id, notes: "Next pass" })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      const delivered = h.prompts.slice(prompts).filter(p => p.sessionID === child.sessionID)
      assert.equal(delivered.length, armed || movedOut ? 1 : 0)
      if (armed) assert.ok(delivered[0]!.text.includes(notes))
      const saved = await runtimeFor(h, root).store.get(child.id)
      assert.equal(saved?.pendingInstruction, undefined)
      assert.deepEqual(saved?.runs, current.runs)
    } finally { await h.dispose() }
  })
}

for (const mismatch of [false, true]) {
  it(`binds a restart to the initial arming proof after losing goal confirmation (mismatch: ${mismatch})`, async () => {
    let missing = false
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: () => { const once = missing; missing = false; return once } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const { command } = h.ctx.session
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.tap(() => Effect.sync(() => { missing = true }))),
      })
      const child = await h.callRpc("create", { ...brief, parentID: root.id })
      Object.assign(h.ctx.session, { command })
      const sid = child.sessionID
      const read = async () => (await h.callRpc("document", { missionID: child.id })).mission
      const initial = await read()
      assert.ok(initial.goal.armingObjective)
      assert.equal(initial.goal.goalID, undefined)
      await suspendCalendar(h, root.id)
      const active = h.goals.get(sid)!
      const paused = { ...active, status: "paused" as const, reason: MISSION_GOAL_RESTART_REASON,
        objective: mismatch ? "Replacement" : active.objective, updatedAt: active.updatedAt + 1 }
      await h.emitGoalChanged(sid, paused)
      assert.equal(h.goals.get(sid)?.status, "paused")
      await h.callRpc("control", { missionID: root.id, action: "resume" })
      if (mismatch) await new Promise(resolve => setTimeout(resolve, 300))
      else await waitUntil(() => h.goals.get(sid)?.status === "active", 800)
      const after = await read()
      assert.equal(h.commands.filter(c => c.text === "resume").length, mismatch ? 0 : 1)
      assert.equal(after.goal.goalID, mismatch ? undefined : paused.id)
      assert.equal(!!after.goal.issued, !mismatch)
      assert.equal(after.goal.restartResumes, mismatch ? 0 : 1)
      assert.deepEqual(after.runs, initial.runs)
    } finally { await h.dispose() }
  })
}

for (const event of ["report", "delete"]) for (const action of [
  "resume", "start", "detach", "move branch", "retry resume", "suspend during retry",
]) {
  it(`rechecks a running descendant's wait after calendar reactivation (${event}, ${action})`, async () => {
    let target = "", reads = 0, calendar = "", suspended = false, reject = false
    const h: MockHarness = await createMockPluginHarness({
      skipStartupReconcile: true,
      failGoalCommand: () => reject,
      failGoalRead: id => id === target && reads === 1,
      beforeGoalRead: async id => {
        if (id !== target) return
        if (++reads !== (event === "report" ? 3 : 4) || action !== "suspend during retry") return
        await suspendCalendar(h, calendar)
        suspended = true
      },
    })
    try {
      const host = action === "move branch" && await h.callRpc("create", brief)
      const root = await h.callRpc("create", { ...brief, schedules, parentID: host ? host.id : null })
      calendar = root.id
      const sibling = action === "retry resume" && await h.callRpc("create", { ...brief, parentID: root.id })
      if (sibling) await h.callRpc("control", { missionID: sibling.id, action: "pause", graceful: true })
      const branch = host && await h.callRpc("create", { ...brief, parentID: root.id, start: false })
      const child = await h.callRpc("create", { ...brief, parentID: branch ? branch.id : root.id })
      const leaf = await h.callRpc("create", { ...brief, parentID: child.id })
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, child.sessionID)
      assert.ok(wait.waitingForChildren)
      if (action !== "suspend during retry") await suspendCalendar(h, root.id)
      target = child.sessionID
      if (event === "report") await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, leaf.sessionID)
      else await h.callRpc("delete", { missionID: leaf.id, deleteSessions: false })
      if (action === "suspend during retry") await waitUntil(() => suspended, 700)
      await new Promise(resolve => setImmediate(resolve))
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: child.sessionID, background: [] }))
      assert.equal(h.commands.some(c => c.text === "resume" && c.sessionID === target), false)
      assert.equal(h.goals.get(child.sessionID)?.status, "paused")
      assert.ok((await h.callRpc("document", { missionID: child.id })).mission.goal.childWait)
      if (action === "detach") await h.callRpc("update", { missionID: child.id, parentID: null })
      else if (branch) await h.callRpc("update", { missionID: branch.id, parentID: host.id })
      else {
        const resume = () => h.callRpc("control", { missionID: root.id, action: action === "start" ? "start" : "resume" })
        if (sibling) {
          reject = true
          await assert.rejects(resume(), conflict)
          reject = false
        }
        assert.equal((await resume()).mission.status, action === "start" ? "running" : "idle")
      }
      await waitUntil(() => h.goals.get(child.sessionID)?.status === "active", 700)
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.goal.childWait, undefined)
      assert.deepEqual(mission.runs, child.runs)
      assert.equal(h.commands.filter(c => c.text === "resume" && c.sessionID === target).length, 1)
    } finally { await h.dispose() }
  })
}

for (const action of ["start", "resume"]) for (const timing of [1, 2]) {
  it(`withholds the goal when an ancestor calendar suspends during ${action} read ${timing}`, async () => {
    let target = "", calendar = "", reads = 0
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => {
        if (id !== target || ++reads !== timing) return
        target = ""
        await suspendCalendar(h, calendar)
      } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      const child = await h.callRpc("create", { ...brief, parentID: root.id, start: action === "resume" })
      if (action === "resume") await h.callRpc("control", { missionID: child.id, action: "pause", graceful: true })
      const commands = h.commands.length, prompts = h.prompts.length
      calendar = root.id
      target = child.sessionID
      const launch = h.callRpc("control", { missionID: child.id, action })
      if (action === "resume") await assert.rejects(launch, conflict)
      else await launch
      assert.equal((await h.callRpc("document", { missionID: calendar })).mission.status, "paused")
      assert.deepEqual([h.commands.length - commands, h.prompts.length - prompts], [0, 0])
      const { mission } = await h.callRpc("document", { missionID: child.id })
      assert.equal(mission.status, action === "resume" ? "paused" : "failed")
      assert.equal(h.goals.get(child.sessionID)?.status, action === "resume" ? "paused" : undefined)
    } finally { await h.dispose() }
  })
}

for (const stage of ["refusal", "refusal during send", "pause", "create", "one-shot", "replacement"]) {
  it(`preserves an adopted opening through the parent pause decision (${stage})`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => ++now })
    try {
      const parent = await h.callRpc("create", brief)
      const sid = "ses_adopted"
      h.sessions.set(sid, { id: sid, title: "Existing", projectID: parent.projectID })
      const original = { id: "original", objective: "Existing work", status: "active" as const,
        rounds: 2, maxRounds: 20, boot: "boot_1", updatedAt: 1234 }
      h.goals.set(sid, original)
      const note = "Check the adopted conversation's release notes"
      const input = { ...brief, parentID: parent.id, sessionID: sid, notes: note }
      const once = stage === "one-shot"
      const rule = { ...schedules[0], kind: "prompt", prompt: note, trigger: { type: "at", at: new Date(now + 60_000).toISOString() } }
      const draft = stage === "create" ? undefined : await h.callRpc("create", {
        ...input, start: false, ...(once ? { schedules: [rule] } : {}),
      })
      const id = draft?.schedules[0]?.automationID
      now += 60_000
      const opening = holdOpening(h)
      const launch = !draft ? h.callRpc("create", input) : once
        ? h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
        : h.callRpc("control", { missionID: draft.id, action: "start" })
      const delivered = () => h.prompts.filter(p => p.sessionID === sid).length
      const refused = stage.startsWith("refusal")
      let during = 0
      try {
        await opening.waiting
        const { command } = h.ctx.session
        Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => {
            if (i.sessionID !== parent.sessionID || i.text !== "pause") return command(i)
            return Effect.promise(async () => {
              if (stage !== "refusal") {
                opening.release()
                await launch
                during = delivered()
              }
            }).pipe(Effect.andThen(refused ? Effect.fail(new Error("pause refused")) : command(i)))
          },
        })
        const pause = h.callRpc("control", { missionID: parent.id, action: "pause", graceful: true })
        if (refused) await assert.rejects(pause, conflict)
        else await pause
      } finally { opening.release() }
      const result = await launch
      const child = draft ?? result
      const { mission } = await h.callRpc("document", { missionID: child.id })
      if (once) {
        assert.equal(result.outcome, "fired")
        assert.equal(result.runID, mission.runs[0].id)
      }
      const root = (await h.callRpc("document", { missionID: parent.id })).mission
      assert.deepEqual([root.status, mission.status, mission.runs[0].status, root.nodes[0].status],
        refused ? ["running", "running", "running", "running"] : ["paused", "paused", "running", "blocked"])
      assert.equal(during, 0)
      assert.equal(opening.attempts, 1)
      assert.equal(delivered(), refused ? 1 : 0)
      if (refused) {
        assert.deepEqual(h.goals.get(sid), original)
        assert.deepEqual(h.commands.filter(c => c.sessionID === sid), [])
      } else {
        const { store } = runtimeFor(h, parent)
        const paused = await store.get(child.id)
        if (stage === "replacement") h.goals.set(sid, { ...original, id: "replacement" })
        await h.callRpc("control", { missionID: parent.id, action: "resume" })
        await h.callRpc("control", { missionID: parent.id, action: "resume" })
        const resumed = await store.get(child.id)
        assert.equal(resumed?.status, "running")
        assert.deepEqual(resumed?.runs, mission.runs)
        assert.equal(resumed?.goal?.issued, undefined)
        assert.equal(delivered(), stage === "replacement" ? 0 : 1)
        assert.equal(paused?.pendingInstruction?.goalID, original.id)
        assert.equal(paused?.pendingInstruction?.runID, mission.runs[0].id)
        if (stage !== "replacement") {
          assert.equal(h.goals.get(sid)?.id, original.id)
          assert.equal(h.goals.get(sid)?.objective, original.objective)
          assert.ok(h.prompts.find(p => p.sessionID === sid)?.text.includes(note))
          assert.equal(resumed?.pendingInstruction, undefined)
          assert.deepEqual(h.commands.filter(c => c.sessionID === sid).map(c => c.text), ["pause", "resume"])
        }
      }
    } finally { await h.dispose() }
  })
}

for (const suspend of [false, true]) {
  it(`preserves an adopted session's pre-existing goal when launching a child (suspended: ${suspend})`, async () => {
    let calendar = ""
    const sid = "ses_adopted"
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => {
        if (id !== sid || !calendar) return
        const parent = calendar
        calendar = ""
        await suspendCalendar(h, parent)
      } })
    try {
      const root = await h.callRpc("create", { ...brief, schedules })
      h.sessions.set(sid, { id: sid, title: "Existing", projectID: root.projectID })
      const original = { id: "original", objective: "Existing goal", status: "active" as const,
        rounds: 2, maxRounds: 20, boot: "boot_1", updatedAt: 1234 }
      h.goals.set(sid, original)
      if (suspend) calendar = root.id
      const child = await h.callRpc("create", { ...brief, parentID: root.id, sessionID: sid })
      assert.deepEqual(h.goals.get(sid), original)
      assert.deepEqual(h.commands, [])
      assert.equal(h.prompts.length, suspend ? 0 : 1)
      assert.equal(child.status, suspend ? "failed" : "running")
    } finally { await h.dispose() }
  })
}

function runtimeFor(h: MockHarness, root: { projectID: string; projectCanonical: string }, now?: () => number, signal?: AbortSignal) {
  const kv = h.ctx.storage
  const store = new MissionStoreV3({
    get: key => Effect.runPromise(kv.get(key)), set: (key, value) => Effect.runPromise(kv.set(key, value)),
    remove: key => Effect.runPromise(kv.remove(key)), scan: input => Effect.runPromise(kv.scan(input)),
  }, root.projectID, root.projectCanonical)
  return new MissionRuntimeV3(h.ctx, store, { now, signal })
}

async function recoverSuspendedRestart(
  mode: string, transient: boolean,
  changed?: "session" | "timestamp" | "profile" | "lost readback" | "lost context" | "offline" | "interrupted",
) {
  const queued = mode === "queued"
  let unavailable = ""
  const h = await createMockPluginHarness({ skipStartupReconcile: true,
    failGoalRead: id => {
      if (id !== unavailable) return false
      unavailable = ""
      return true
    } })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const child = await h.callRpc("create", { ...brief, parentID: root.id,
      ...(changed === "profile" ? { profiles: { coordinator: { agent: "build" } } } : {}) })
    const sid = child.sessionID
    let result: string | undefined
    if (mode !== "ordinary") {
      const leaf = await h.callRpc("create", { ...brief, parentID: child.id })
      await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
      if (mode === "delete") {
        await h.callRpc("delete", { missionID: leaf.id, deleteSessions: false })
        await waitUntil(() => h.goals.get(sid)?.status === "active")
      } else {
        result = leaf.id
        const command = h.ctx.session.command
        if (queued) Object.assign(h.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i),
        })
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, leaf.sessionID)
        Object.assign(h.ctx.session, { command })
      }
    }
    const other = await h.callRpc("create", { ...brief, parentID: root.id })
    const manual = h.goals.get(other.sessionID)!
    h.goals.set(other.sessionID, { ...manual, status: "paused", reason: "Paused by the user", updatedAt: manual.updatedAt + 1 })
    const commands = h.commands.length
    if (changed !== "profile") await suspendCalendar(h, root.id)
    const active = h.goals.get(sid)!
    h.goals.set(sid, { ...active, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: active.updatedAt + 10 })
    const runtime = runtimeFor(h, root)
    const { store } = runtime
    if (queued) {
      const saved = (await h.callRpc("document", { missionID: child.id })).mission
      saved.goal.childWait.queuedIn = "previous-daemon"
      h.storageData.set(missionDocKey(store.projectToken, child.id), saved)
    }
    const { get, command } = h.ctx.session
    if (changed === "profile") Object.assign(h.ctx.session, {
      get: (i: Parameters<typeof get>[0]) => i.sessionID !== sid ? get(i)
        : get(i).pipe(Effect.tap(() => Effect.promise(() => suspendCalendar(h, root.id)))),
    })
    assert.equal(await runtime.reconcileStartup({ missionIDs: [child.id], retryDelayMs: 0 }), 0)
    Object.assign(h.ctx.session, { get })
    assert.equal((await store.get(root.id))?.status, "paused")
    assert.equal(h.goals.get(sid)?.status, "paused")
    assert.equal(!!(await store.get(child.id))?.goal?.childWait, queued)
    if (changed === "timestamp") h.goals.set(sid, { ...h.goals.get(sid)!, updatedAt: active.updatedAt + 11 })
    if (changed === "session") h.sessions.delete(sid)
    if (transient) unavailable = sid
    const repair = changed === "lost readback" || changed === "lost context" || changed === "offline" || changed === "interrupted"
    const prompts = h.prompts.length
    let attempts = 0, checks = 0
    if (repair) Object.assign(h.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => {
        if (i.sessionID !== sid || i.text !== "resume" || ++attempts > 1) return command(i)
        const refused = Effect.fail(new Error("lost reply"))
        if (changed !== "lost readback") return command(i).pipe(Effect.andThen(refused))
        unavailable = sid
        return refused
      },
      context: () => ++checks === 1 || changed === "offline" ? Effect.fail(new Error("offline")) : Effect.succeed([]),
    })
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    if (changed === "session" || changed === "timestamp") {
      await new Promise(resolve => setTimeout(resolve, 600))
      assert.equal(h.goals.get(sid)?.status, "paused")
      assert.equal(h.commands.length, commands)
      assert.equal((await store.get(child.id))?.goal?.restartResumes, 0)
      return
    }
    if (changed === "interrupted") {
      await waitUntil(() => checks === 1)
      await h.emitUserInterrupt(sid)
      await new Promise(resolve => setTimeout(resolve, 500))
      assert.equal((await store.get(child.id))?.goal?.childWait?.interrupted, true)
      assert.deepEqual([attempts, checks, h.prompts.length - prompts], [1, 1, 0])
      return
    }
    if (changed === "offline") {
      await new Promise(resolve => setTimeout(resolve, 750))
      assert.deepEqual([attempts, checks, h.prompts.length - prompts], [1, 3, 0])
      assert.equal((await store.get(child.id))?.goal?.childWait?.resumeAt, h.goals.get(sid)?.updatedAt)
      return
    }
    if (changed === "lost context") await waitUntil(() => h.prompts.length > prompts, 900)
    await waitUntil(() => h.goals.get(sid)?.status === "active", 900)
    if (repair) assert.deepEqual([attempts, checks, h.prompts.length - prompts],
      changed === "lost readback" ? [2, 0, 0] : [1, 2, 1])
    assert.deepEqual(h.commands.slice(commands).map(c => [c.sessionID, c.text]), [[sid, "resume"]])
    assert.equal(h.goals.get(other.sessionID)?.status, "paused")
    const after = await store.get(child.id)
    assert.equal(after?.goal?.childWait, undefined)
    assert.equal(after?.goal?.restartResumes, 1)
    assert.equal(after?.goal?.childResult, result)
    assert.deepEqual(after?.runs, child.runs)
  } finally { await h.dispose() }
}

for (const mode of ["ordinary", "delete", "queued", "confirmed"]) for (const transient of [false, true]) {
  it(`recovers a child restart blocked by a suspended calendar (${mode}, transient: ${transient})`,
    () => recoverSuspendedRestart(mode, transient))
}

for (const changed of ["session", "timestamp"] as const) {
  it(`rejects a blocked restart after a change of ${changed}`, () => recoverSuspendedRestart("ordinary", false, changed))
}

it("recovers a restart blocked during the coordinator profile read", () => recoverSuspendedRestart("ordinary", false, "profile"))

for (const fault of ["lost readback", "lost context", "offline", "interrupted"] as const) {
  it(`continues only the released restart's own repair within its budget (${fault})`,
    () => recoverSuspendedRestart("confirmed", false, fault))
}

it("keeps the remaining repair attempts when calendar resume confirms an activation window", async () => {
  let missing = false, checks = 0
  const h = await createMockPluginHarness({ skipStartupReconcile: true,
    failGoalRead: () => { const once = missing; missing = false; return once } })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const child = await h.callRpc("create", { ...brief, parentID: root.id })
    const leaf = await h.callRpc("create", { ...brief, parentID: child.id })
    const sid = child.sessionID
    await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
    const { command } = h.ctx.session
    const prompts = h.prompts.length
    Object.assign(h.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i)
        : command(i).pipe(Effect.tap(() => Effect.sync(() => { missing = true })), Effect.andThen(Effect.fail(new Error("lost")))),
      context: () => ++checks === 1 ? Effect.fail(new Error("offline")) : Effect.succeed([]),
    })
    await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, leaf.sessionID)
    const read = async () => (await h.callRpc("document", { missionID: child.id })).mission
    assert.ok((await read()).goal.childWait.resumeWindow)
    await suspendCalendar(h, root.id)
    await new Promise(resolve => setTimeout(resolve, 300))
    assert.equal(checks, 0)
    await h.callRpc("control", { missionID: root.id, action: "resume" })
    await waitUntil(() => h.prompts.length > prompts, 850)
    assert.equal((await read()).goal.childWait, undefined)
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    assert.equal(h.prompts.length - prompts, 1)
  } finally { await h.dispose() }
})

it("settles an unarmed launch blocked by calendar suspension during its goal read", async () => {
  let target = "", calendar = ""
  const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
    beforeGoalRead: async id => {
      if (id !== target) return
      target = ""
      await suspendCalendar(h, calendar)
    },
    failGoalCommand: () => true })
  try {
    const root = await h.callRpc("create", { ...brief, schedules })
    const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false })
    calendar = root.id
    target = child.sessionID
    await h.callRpc("control", { missionID: child.id, action: "start" })
    assert.equal((await h.callRpc("document", { missionID: calendar })).mission.status, "paused")
    await h.callRpc("control", { missionID: calendar, action: "resume" })
    const { mission } = await h.callRpc("document", { missionID: child.id })
    assert.deepEqual([mission.status, mission.runs.at(-1).status, h.prompts.length], ["failed", "failed", 0])
  } finally { await h.dispose() }
})

for (const action of ["pause", "stop"]) for (const refuse of [false, true]) {
  it(`settles an opening overtaken by a refused ${action} without waiting on the launch (prompt refused: ${refuse})`, async () => {
    let rootID = "", childID = "", started = false, release!: () => void, entered!: () => void
    let launch: Promise<unknown>
    const waiting = new Promise<void>(resolve => { entered = resolve })
    const hold = new Promise<void>(resolve => { release = resolve })
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => {
        if (id === rootID) { release(); await launch }
      },
      failGoalRead: id => {
        if (id === childID) started = true
        return id === rootID || id === childID
      },
      failPrompt: () => started && refuse })
    try {
      const root = await h.callRpc("create", brief)
      const child = await h.callRpc("create", { ...brief, parentID: root.id, start: false,
        profiles: { coordinator: { agent: "build" } } })
      const get = h.ctx.session.get
      Object.assign(h.ctx.session, {
        get: (i: Parameters<typeof get>[0]) => started && i.sessionID === childID
          ? Effect.promise(() => { entered(); return hold }).pipe(Effect.andThen(get(i))) : get(i),
      })
      childID = child.sessionID
      launch = h.callRpc("control", { missionID: child.id, action: "start" })
      await waiting
      rootID = root.sessionID
      await assert.rejects(h.callRpc("control", { missionID: root.id, action }), conflict)
      const { mission } = await h.callRpc("document", { missionID: child.id })
      const expected = refuse ? "failed" : "running"
      assert.deepEqual([mission.status, mission.runs.at(-1).status], [expected, expected])
      assert.equal(h.prompts.filter(p => p.sessionID === childID).length, refuse ? 0 : 1)
    } finally { release(); await h.dispose() }
  })
}
