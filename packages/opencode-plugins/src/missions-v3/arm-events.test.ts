import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect } from "effect"
import { missionDocKey, projectTokenFor } from "./schema"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const brief = { title: "Verify", objective: "Finish the pass" }
const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 hour" } }
const idle = (h: MockHarness, sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
const read = async (h: MockHarness, missionID: string) => (await h.callRpc("document", { missionID })).mission

async function fixture(initial: "absent" | "paused" | "complete", graceful = true) {
  let now = 1_760_000_000_000
  let unavailable = false
  let onRead: (() => Promise<void>) | undefined
  const h = await createMockPluginHarness({
    skipStartupReconcile: true, now: () => ++now, failGoalRead: () => unavailable,
    beforeGoalRead: async () => { await onRead?.() },
  })
  const root = await h.callRpc("create", brief)
  const m = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [daily] })
  const { id: missionID, sessionID } = m
  h.storageData.set(missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), missionID), { ...m, launchLimit: 1 })
  await h.callTool("codenomad_mission_tick", { missionID, scheduleID: daily.id }, sessionID)
  const link = (await read(h, root.id)).nodes[0].key
  await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [link] }, root.sessionID)
  const original = h.goals.get(sessionID)!
  if (initial === "absent") h.goals.set(sessionID, null)
  if (initial === "complete") h.goals.set(sessionID, { ...original, status: "complete" })
  const { mission: paused } = await h.callRpc("control", { missionID, action: "pause", graceful })
  const stale = ++now
  now += 50_000
  const session = h.sessions.get(sessionID)!
  const resume = (emit: () => Promise<void>) => {
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(emit))),
    })
    return h.callRpc("control", { missionID, action: "resume", compact: true, expectedRevision: paused.revision })
  }
  const statuses = async () => (await read(h, root.id)).nodes.map((n: { status: string }) => n.status)
  return {
    h, sessionID, missionID, original, session, stale, resume, statuses, time: () => ++now,
    failRead: () => { unavailable = true },
    onRead: (hook: () => Promise<void>) => { onRead = hook },
  }
}

for (const newer of [false, true]) {
  it(`rechecks an overlapping activation during the final goal read (newer: ${newer})`, async () => {
    const { h, sessionID, session, time, resume, statuses, onRead } = await fixture("absent", false)
    try {
      let reads = 0
      const { mission } = await resume(async () => {
        const active = h.goals.get(sessionID)!
        await h.emitGoalChanged(sessionID, active)
        session.time = { idle: DateTime.makeUnsafe(time()) }
        await idle(h, sessionID)
        const late = newer ? { ...active, updatedAt: time() } : active
        const completed = { ...active, status: "complete" as const, updatedAt: time() }
        await h.emitGoalChanged(sessionID, completed)
        onRead(async () => {
          if (++reads !== 2) return
          await h.emitGoalChanged(sessionID, late)
          h.goals.set(sessionID, completed)
        })
      })
      assert.ok(reads >= 2)
      assert.equal(mission.status, newer ? "running" : "completed")
      assert.deepEqual(await statuses(), newer ? ["running", "pending"] : ["completed", "ready"])
      if (newer) {
        session.time = { idle: DateTime.makeUnsafe(time()) }
        await idle(h, sessionID)
        assert.deepEqual(await statuses(), ["completed", "ready"])
      }
    } finally { await h.dispose() }
  })
}

for (const initial of ["paused", "absent", "complete"] as const) {
  for (const fresh of [false, true]) {
    it(`uses only native idle newer than the latest dispatch (${initial}, fresh: ${fresh})`, async () => {
      const { h, sessionID, missionID, session, stale, time, resume, statuses } = await fixture(initial)
      try {
        session.time = { idle: DateTime.makeUnsafe(stale) }
        const { mission } = await resume(async () => {
          const goal = h.goals.get(sessionID)!
          await h.emitGoalChanged(sessionID, goal)
          if (fresh) session.time = { idle: DateTime.makeUnsafe(time()) }
          await h.emitGoalChanged(sessionID, { ...goal, status: "complete", updatedAt: time() })
        })
        assert.equal(mission.status, fresh ? "completed" : "running")
        assert.deepEqual(await statuses(), fresh ? ["completed", "ready"] : ["running", "pending"])
        if (!fresh) {
          await h.callTool("mission_report", { outcome: "failed", summary: "Not finished" }, sessionID)
          const saved = await read(h, missionID)
          assert.deepEqual([saved.status, saved.runs.at(-1).status], ["failed", "failed"])
          assert.deepEqual(await statuses(), ["failed", "pending"])
        }
      } finally { await h.dispose() }
    })
  }
}

for (const initial of ["absent", "complete", "paused"] as const) {
  for (const order of ["clear then idle", "idle then clear", "later idle", "before active", "no idle", "no active", "unavailable"]) {
    it(`correlates fast activation and clearing (${initial}, ${order})`, async () => {
      const { h, sessionID, missionID, resume, statuses, failRead } = await fixture(initial, order !== "idle then clear")
      try {
        const { mission } = await resume(async () => {
          const goal = h.goals.get(sessionID)!
          if (order === "before active") await idle(h, sessionID)
          if (order !== "no active") await h.emitGoalChanged(sessionID, goal)
          if (order === "idle then clear") await idle(h, sessionID)
          await h.emitGoalChanged(sessionID, null)
          if (["clear then idle", "no active", "unavailable"].includes(order)) await idle(h, sessionID)
          if (order === "unavailable") failRead()
        })
        const finished = order === "clear then idle" || order === "idle then clear"
        assert.equal(mission.status, finished ? "completed" : "running")
        if (order === "later idle") await idle(h, sessionID)
        const saved = await read(h, missionID)
        const status = finished || order === "later idle" ? "completed" : "running"
        assert.deepEqual([saved.status, saved.runs.at(-1).status], [status, status])
        assert.deepEqual(await statuses(), status === "completed" ? ["completed", "ready"] : ["running", "pending"])
        if (status === "completed") assert.equal(saved.goal?.armingAt, undefined)
        assert.equal(h.automations.size, 0)
      } finally { await h.dispose() }
    })
  }
}

for (const variant of ["old goal", "old timestamp", "different objective", "busy", "old idle", "explicit failure"]) {
  it(`rejects insufficient or superseded activation evidence: ${variant}`, async () => {
    const { h, sessionID, original, session, stale, resume, statuses } = await fixture("complete")
    try {
      const { mission } = await resume(async () => {
        const goal = h.goals.get(sessionID)!
        await h.emitGoalChanged(sessionID, {
          ...goal,
          ...(variant === "old goal" ? { id: original.id } : {}),
          ...(variant === "old timestamp" ? { updatedAt: stale } : {}),
          ...(variant === "different objective" ? { objective: "Not this pass" } : {}),
        })
        if (variant === "busy") session.time = { busy: DateTime.makeUnsafe(goal.updatedAt) }
        if (variant === "old idle") session.time = { idle: DateTime.makeUnsafe(stale) }
        await h.emitGoalChanged(sessionID, null)
        await idle(h, sessionID)
        if (variant === "explicit failure") await h.callTool("mission_report", { outcome: "failed", summary: "Failed" }, sessionID)
      })
      const expected = variant === "explicit failure" ? "failed" : "running"
      assert.equal(mission.status, expected)
      assert.deepEqual(await statuses(), [expected, "pending"])
    } finally { await h.dispose() }
  })
}

for (const initial of ["paused", "absent"] as const) {
  for (const variant of ["current", "stale", "foreign", "unavailable"]) {
    it(`confirms queued activation from idle readback without an active event (${initial}, ${variant})`, async () => {
      const { h, sessionID, missionID, session, stale, time, resume, statuses, failRead } = await fixture(initial)
      try {
        let activated = h.goals.get(sessionID)
        const queued = activated
        const { mission } = await resume(async () => {
          activated = h.goals.get(sessionID)
          h.goals.set(sessionID, queued ?? null)
        })
        assert.ok(mission.goal.armingAt && activated)
        const active = {
          ...activated, updatedAt: variant === "stale" ? stale : time(),
          ...(variant === "foreign" ? initial === "paused" ? { id: "foreign" as typeof activated.id } : { objective: "Other" } : {}),
        }
        h.goals.set(sessionID, active)
        if (variant === "unavailable") failRead()
        await idle(h, sessionID)
        const seen = await read(h, missionID)
        if (variant === "current") {
          assert.equal(seen.goal.activatedAt, active.updatedAt)
          assert.equal(seen.goal.armingAt, undefined)
          await idle(h, sessionID)
          assert.equal((await read(h, missionID)).revision, seen.revision)
        } else assert.equal(seen.revision, mission.revision)
        await h.emitGoalChanged(sessionID, null)
        session.time = { idle: DateTime.makeUnsafe(time()) }
        await idle(h, sessionID)
        const status = variant === "current" ? "completed" : "running"
        const saved = await read(h, missionID)
        assert.deepEqual([saved.status, saved.runs.at(-1).status], [status, status])
        assert.deepEqual(await statuses(), status === "completed" ? ["completed", "ready"] : ["running", "pending"])
      } finally { await h.dispose() }
    })
  }
}

for (const activation of ["missing", "current", "unrelated", "unrelated readback"]) {
  it(`retains the arming guard for notifications after the command returns (activation: ${activation})`, async () => {
    const { h, sessionID, missionID, resume } = await fixture("absent")
    try {
      const { mission } = await resume(async () => {
        h.goals.set(sessionID, activation === "unrelated readback"
          ? { ...h.goals.get(sessionID)!, objective: "Different work" } : null)
      })
      assert.equal(mission.status, "running")
      if (activation === "current" || activation === "unrelated") {
        await h.emitGoalChanged(sessionID, {
          id: "goal_fresh", status: "active", boot: "boot_1", rounds: 0, maxRounds: 20,
          objective: activation === "current" ? h.commands.at(-1)!.text : "Different work",
          updatedAt: mission.goal.armingAt + 1,
        })
      }
      await h.emitGoalChanged(sessionID, null)
      await idle(h, sessionID)
      const saved = await read(h, missionID)
      assert.equal(saved.status, activation === "current" ? "completed" : "running")
    } finally { await h.dispose() }
  })
}

it("rechecks a delayed idle hook against the saved dispatch even after goal updates and reload", async () => {
  const { h, sessionID, missionID, session, stale, time, resume } = await fixture("paused")
  try {
    session.time = { idle: DateTime.makeUnsafe(stale) }
    await resume(async () => {})
    await h.emitGoalChanged(sessionID, { ...h.goals.get(sessionID)!, status: "complete", updatedAt: time() })
    const next = await createMockPluginHarness({ skipStartupReconcile: true, goals: h.goals, storageData: h.storageData, now: time })
    try {
      next.sessions.set(sessionID, session)
      await idle(next, sessionID)
      assert.equal((await read(next, missionID)).status, "running")
      session.time.idle = DateTime.makeUnsafe(time())
      await idle(next, sessionID)
      assert.equal((await read(next, missionID)).status, "completed")
    } finally { await next.dispose() }
  } finally { await h.dispose() }
})

for (const end of ["complete", "clear"]) {
  for (const timing of ["before", "equal", "after"] as const) {
    it(`requires idle after the last activation during resume (${end}, idle ${timing})`, async () => {
      const { h, sessionID, missionID, session, time, resume, statuses } = await fixture(end === "clear" ? "absent" : "paused")
      try {
        const { mission } = await resume(async () => {
          const first = h.goals.get(sessionID)!
          await h.emitGoalChanged(sessionID, first)
          const earlier = time()
          session.time = { idle: DateTime.makeUnsafe(earlier) }
          await idle(h, sessionID)
          const active = { ...first, updatedAt: time() }
          await h.emitGoalChanged(sessionID, active)
          await h.emitGoalChanged(sessionID, first) // Reordered delivery cannot lower the activation fence.
          if (timing !== "before") session.time.idle = DateTime.makeUnsafe(timing === "after" ? time() : active.updatedAt)
          await h.emitGoalChanged(sessionID, end === "clear" ? null : { ...active, status: "complete", updatedAt: time() })
        })
        const fresh = timing === "after"
        assert.equal(mission.status, fresh ? "completed" : "running")
        assert.deepEqual(await statuses(), fresh ? ["completed", "ready"] : ["running", "pending"])
        if (!fresh) {
          await h.callTool("mission_report", { outcome: "failed", summary: "Not finished" }, sessionID)
          assert.equal((await read(h, missionID)).runs.at(-1).status, "failed")
          assert.deepEqual(await statuses(), ["failed", "pending"])
        }
      } finally { await h.dispose() }
    })
  }
}

for (const order of ["old idle end", "idle old end", "end old idle", "idle end old", "active idle old duplicate end"]) {
  it(`filters an obsolete activation before coalescing: ${order}`, async () => {
    const { h, sessionID, original, resume, statuses, time } = await fixture("absent")
    try {
      const { mission } = await resume(async () => {
        const active = h.goals.get(sessionID)!
        const completed = { ...active, status: "complete" as const, updatedAt: time() }
        for (const event of order.split(" ")) {
          if (event === "idle") await idle(h, sessionID)
          else await h.emitGoalChanged(sessionID, event === "old" ? original : event === "end" ? completed : active)
        }
        h.goals.set(sessionID, completed)
      })
      assert.equal(mission.status, "completed")
      assert.equal(mission.goal.goalID, h.goals.get(sessionID)?.id)
      assert.deepEqual(await statuses(), ["completed", "ready"])
    } finally { await h.dispose() }
  })
}

for (const source of ["readback", "event", "queued clear"]) {
  it(`keeps the activation fence through settlement notifications and reload (${source})`, async () => {
    const { h, sessionID, missionID, session, time, resume, statuses } = await fixture("paused")
    try {
      const activate = async () => {
        const first = h.goals.get(sessionID)!
        session.time = { idle: DateTime.makeUnsafe(time()) }
        const active = { ...first, updatedAt: time() }
        if (source === "readback") h.goals.set(sessionID, active)
        else {
          await h.emitGoalChanged(sessionID, active)
          await h.emitGoalChanged(sessionID, first)
          if (source === "queued clear") await h.emitGoalChanged(sessionID, null)
        }
      }
      await resume(async () => { if (source !== "event") await activate() })
      if (source === "event") await activate()
      if (source !== "queued clear") {
        await h.emitGoalChanged(sessionID, { ...h.goals.get(sessionID)!, status: "complete", updatedAt: time() })
      }
      await idle(h, sessionID)
      assert.equal((await read(h, missionID)).status, "running")
      const next = await createMockPluginHarness({ skipStartupReconcile: true, goals: h.goals, storageData: h.storageData, now: time })
      try {
        next.sessions.set(sessionID, session)
        await idle(next, sessionID)
        assert.deepEqual(await statuses(), ["running", "pending"])
        session.time = { idle: DateTime.makeUnsafe(time()) }
        await idle(next, sessionID)
        assert.deepEqual(await statuses(), ["completed", "ready"])
      } finally { await next.dispose() }
    } finally { await h.dispose() }
  })
}
