import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { Effect } from "effect"
import { childWaitBoundToPass, matchesChildWait, pendingChildRepair, restartedChildWake } from "./child-wait"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import { MissionNativeBridge } from "./runtime-helpers"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const waitReport = { outcome: "progress", summary: "Waiting on children", waitForChildren: true }
const doneReport = { outcome: "completed", summary: "Child done" }
const idle = (h: MockHarness, sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
const read = async (h: MockHarness, missionID: string): Promise<MissionDocV3> =>
  (await h.callRpc("document", { missionID })).mission
const resumes = (h: MockHarness, sid: string) => h.commands.filter(c => c.sessionID === sid && c.text === "resume").length
const pauses = (h: MockHarness, sid: string) => h.commands.filter(c => c.sessionID === sid && c.text === "pause").length

async function flushMicrotasks(turns = 4) {
  for (let i = 0; i < turns; i++) await setImmediate()
}

function makeClock(start = 1_760_000_000_000) {
  let t = start
  return () => (t += 100)
}

function storeFor(h: MockHarness, doc: Pick<MissionDocV3, "projectID" | "projectCanonical">, now: () => number) {
  const kv = h.ctx.storage
  return new MissionStoreV3({
    get: key => Effect.runPromise(kv.get(key)),
    set: (key, value) => Effect.runPromise(kv.set(key, value)),
    remove: key => Effect.runPromise(kv.remove(key)),
    scan: input => Effect.runPromise(kv.scan(input)),
  }, doc.projectID, doc.projectCanonical, now)
}

async function nativeTeam(h: MockHarness) {
  const parent: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Coordinate", start: true })
  const childA: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "A", objective: "Work A" })
  const childB: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "B", objective: "Work B" })
  return { parent, childA, childB, sid: parent.sessionID! }
}

// ---------------------------------------------------------------------------
// 1. Both completion orders (A->B and B->A), including before/during wait
// ---------------------------------------------------------------------------

for (const order of ["AB", "BA"] as const) {
  it(`wakes once when first child stops and second child completes (${order})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: makeClock() })
    try {
      const { parent, childA, childB, sid } = await nativeTeam(h)
      const [first, second] = order === "AB" ? [childA, childB] : [childB, childA]
      const prompts = h.prompts.length
      assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
      assert.equal(h.goals.get(sid)?.status, "paused")

      await h.callRpc("control", { missionID: first.id, action: "stop" })
      await flushMicrotasks()
      assert.equal(h.goals.get(sid)?.status, "paused")
      assert.equal(resumes(h, sid), 0)
      assert.ok((await read(h, parent.id)).goal?.childWait)

      const rep = await h.callTool("mission_report", doneReport, second.sessionID!)
      assert.equal(rep.notifiedParent, true)
      const doc = await read(h, parent.id)
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.equal(doc.goal?.childWait, undefined)
      assert.equal(doc.goal?.childResult, second.id)
      assert.equal(resumes(h, sid), 1)
      assert.equal(h.prompts.length, prompts)
    } finally { await h.dispose() }
  })

  it(`handles sequential waits across both children finishing via report (${order})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: makeClock() })
    try {
      const { parent, childA, childB, sid } = await nativeTeam(h)
      const [first, second] = order === "AB" ? [childA, childB] : [childB, childA]
      const prompts = h.prompts.length

      assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
      assert.equal((await h.callTool("mission_report", doneReport, first.sessionID!)).notifiedParent, true)
      let doc = await read(h, parent.id)
      assert.equal(doc.goal?.childWait, undefined)
      assert.equal(doc.goal?.childResult, first.id)
      assert.equal(resumes(h, sid), 1)

      // Enter a second wait for the remaining sibling.
      assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
      doc = await read(h, parent.id)
      assert.equal(doc.goal?.childResult, undefined)
      assert.equal((await h.callTool("mission_report", doneReport, second.sessionID!)).notifiedParent, true)
      doc = await read(h, parent.id)
      assert.equal(doc.goal?.childWait, undefined)
      assert.equal(doc.goal?.childResult, second.id)
      assert.equal(resumes(h, sid), 2)
      assert.equal(h.prompts.length, prompts)

      // No eligible children remain: requesting wait returns false without pausing.
      assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, false)
      assert.equal(pauses(h, sid), 2)
      assert.equal(resumes(h, sid), 2)
    } finally { await h.dispose() }
  })

  it(`waits only on remaining child when one already finished before wait (${order})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: makeClock() })
    try {
      const { parent, childA, childB, sid } = await nativeTeam(h)
      const [doneBefore, stillRunning] = order === "AB" ? [childA, childB] : [childB, childA]
      await h.callTool("mission_report", doneReport, doneBefore.sessionID!)

      assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
      assert.equal(h.goals.get(sid)?.status, "paused")
      const rep = await h.callTool("mission_report", doneReport, stillRunning.sessionID!)
      assert.equal(rep.notifiedParent, true)
      const doc = await read(h, parent.id)
      assert.equal(doc.goal?.childWait, undefined)
      assert.equal(doc.goal?.childResult, stillRunning.id)
      assert.equal(resumes(h, sid), 1)
    } finally { await h.dispose() }
  })

  it(`autonomous parent wakes once on first child finish in both orders (${order})`, async () => {
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: makeClock() })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Coordinate", start: true })
      const childA: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "A", objective: "Work A" })
      const childB: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "B", objective: "Work B" })
      const [first, second] = order === "AB" ? [childA, childB] : [childB, childA]
      const sid = parent.sessionID!
      await idle(h, sid)
      const waiting = await read(h, parent.id)
      assert.equal(waiting.autonomy?.phase, "children")
      assert.deepEqual(waiting.autonomy?.waiting, [childA.id, childB.id])

      const promptsBefore = h.prompts.filter(p => p.sessionID === sid).length
      const firstReply = await h.callTool("mission_report", doneReport, first.sessionID!)
      assert.equal(firstReply.notifiedParent, true)
      const afterFirst = await read(h, parent.id)
      assert.equal(afterFirst.autonomy?.phase, "working")
      assert.equal(afterFirst.autonomy?.waiting, undefined)
      assert.equal(h.prompts.filter(p => p.sessionID === sid).length, promptsBefore + 1)

      // Second child finishing while parent is already working does not trigger a duplicate wait wake.
      const secondReply = await h.callTool("mission_report", doneReport, second.sessionID!)
      assert.equal(secondReply.notifiedParent, false)
      assert.equal(h.prompts.filter(p => p.sessionID === sid).length, promptsBefore + 1)
    } finally { await h.dispose() }
  })
}

for (const event of ["report", "stop"] as const) {
  it(`skips /goal pause when the only child settles during pause preflight (${event})`, async () => {
    let target = "", injected = false
    let settle!: () => Promise<void>
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      now: makeClock(),
      beforeGoalRead: async id => {
        if (id !== target || injected) return
        injected = true
        await settle()
      },
    })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Coordinate", start: true })
      const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Only", objective: "Work" })
      const sid = parent.sessionID!
      settle = async () => {
        if (event === "report") await h.callTool("mission_report", doneReport, child.sessionID!)
        else await h.callRpc("control", { missionID: child.id, action: "stop" })
      }
      target = sid
      const reply = await h.callTool("mission_report", waitReport, sid)
      assert.equal(injected, true)
      assert.equal(reply.waitingForChildren, false)
      assert.equal(pauses(h, sid), 0)
      assert.equal(resumes(h, sid), 0)
      assert.equal(h.goals.get(sid)?.status, "active")
      const doc = await read(h, parent.id)
      assert.equal(doc.goal?.childWait, undefined)
      assert.equal(doc.goal?.childResult, event === "report" ? child.id : undefined)
    } finally { await h.dispose() }
  })
}

// ---------------------------------------------------------------------------
// 2. Subset waiting: off-subset children neither unblock nor block falsely
// ---------------------------------------------------------------------------

it("keeps waiting when silent child finishes and wakes when reporting child finishes while silent stays active", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true, now: makeClock() })
  try {
    const parent: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Coordinate", start: true })
    const reporting: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Reporting", objective: "Work" })
    const silentA: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Silent A", objective: "Quiet", autoReport: false })
    const silentB: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Silent B", objective: "Quiet", autoReport: false })
    const sid = parent.sessionID!

    assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, true)

    // Silent A completes and silent B stops: neither may unblock parent while reporting child is still running.
    assert.equal((await h.callTool("mission_report", doneReport, silentA.sessionID!)).notifiedParent, false)
    await h.callRpc("control", { missionID: silentB.id, action: "stop" })
    await flushMicrotasks()
    let doc = await read(h, parent.id)
    assert.equal(h.goals.get(sid)?.status, "paused")
    assert.equal(doc.goal?.childResult, undefined)
    assert.ok(doc.goal?.childWait)
    assert.equal(resumes(h, sid), 0)

    // Attach another silent child that stays running, then stop reporting child: silent child must not keep parent blocked.
    await h.callRpc("create", { parentID: parent.id, title: "Silent C", objective: "Still running", autoReport: false })
    await h.callRpc("control", { missionID: reporting.id, action: "stop" })
    await flushMicrotasks()
    doc = await read(h, parent.id)
    assert.equal(h.goals.get(sid)?.status, "active")
    assert.equal(doc.goal?.childWait, undefined)
    assert.equal(resumes(h, sid), 1)
  } finally { await h.dispose() }
})

it("releases a native Goal parent when its only reporting child's own childWait is interrupted", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true, now: makeClock() })
  try {
    const parent: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Coordinate", start: true })
    const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Child", objective: "Delegate" })
    await h.callRpc("create", { parentID: child.id, title: "Leaf", objective: "Work" })
    const parentSid = parent.sessionID!
    const childSid = child.sessionID!

    assert.equal((await h.callTool("mission_report", waitReport, childSid)).waitingForChildren, true)
    assert.equal((await h.callTool("mission_report", waitReport, parentSid)).waitingForChildren, true)
    assert.equal(h.goals.get(parentSid)?.status, "paused")

    // User interrupts the child's wait: child can no longer advance, so parent must wake once instead of hanging.
    await h.emitUserInterrupt(childSid)
    await flushMicrotasks()
    assert.equal((await read(h, child.id)).goal?.childWait?.interrupted, true)
    assert.equal(h.goals.get(parentSid)?.status, "active")
    assert.equal((await read(h, parent.id)).goal?.childWait, undefined)
    assert.equal(resumes(h, parentSid), 1)
    assert.equal(resumes(h, childSid), 0)

    // Calling waitForChildren again while only the interrupted child exists must refuse to pause.
    assert.equal((await h.callTool("mission_report", waitReport, parentSid)).waitingForChildren, false)
    assert.equal(pauses(h, parentSid), 1)
  } finally { await h.dispose() }
})

it("autonomous parent ignores changes on children outside its recorded waiting subset", async () => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now: makeClock() })
  try {
    const parent: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Coordinate", start: true })
    const awaited: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Awaited", objective: "In subset" })
    const outside: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Outside", objective: "Draft", start: false })
    const sid = parent.sessionID!

    await idle(h, sid)
    let doc = await read(h, parent.id)
    assert.equal(doc.autonomy?.phase, "children")
    assert.deepEqual(doc.autonomy?.waiting, [awaited.id])
    const promptsBefore = h.prompts.filter(p => p.sessionID === sid).length

    // Starting and finishing the off-subset child must not release the parent while awaited is still running.
    await h.callRpc("control", { missionID: outside.id, action: "start" })
    await h.callTool("mission_report", doneReport, outside.sessionID!)
    await flushMicrotasks()
    doc = await read(h, parent.id)
    assert.equal(doc.autonomy?.phase, "children")
    assert.deepEqual(doc.autonomy?.waiting, [awaited.id])
    assert.equal(h.prompts.filter(p => p.sessionID === sid).length, promptsBefore)

    // Finishing the awaited child wakes the parent once.
    assert.equal((await h.callTool("mission_report", doneReport, awaited.sessionID!)).notifiedParent, true)
    doc = await read(h, parent.id)
    assert.equal(doc.autonomy?.phase, "working")
    assert.equal(doc.autonomy?.waiting, undefined)
    assert.equal(h.prompts.filter(p => p.sessionID === sid).length, promptsBefore + 1)
  } finally { await h.dispose() }
})

// ---------------------------------------------------------------------------
// 3. Restart / reconciliation before parent notification (no loss, no duplicate)
// ---------------------------------------------------------------------------

it("recovers a restart pause when childResult landed before any resume command was sent", async () => {
  const now = makeClock()
  let blockResume = false
  const first = await createMockPluginHarness({ skipStartupReconcile: true, now, failGoalCommand: () => blockResume })
  const { parent, childA, sid } = await nativeTeam(first)
  try {
    assert.equal((await first.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
    // Simulate crash right after updateParentNode writes childResult, before resume reaches OpenCode.
    blockResume = true
    assert.equal((await first.callTool("mission_report", doneReport, childA.sessionID!)).notifiedParent, false)
    const beforeRestart = await read(first, parent.id)
    assert.equal(beforeRestart.goal?.childResult, childA.id)
    assert.equal(beforeRestart.goal?.childWait?.queuedIn, undefined)
    assert.equal(beforeRestart.goal?.childWait?.resumeAt, undefined)
    assert.equal(beforeRestart.goal?.childWait?.resumeWindow, undefined)
  } finally { await first.dispose() }

  // OpenCode restarts and replaces the goal pause with MISSION_GOAL_RESTART_REASON.
  const prev = first.goals.get(sid)!
  first.goals.set(sid, { ...prev, status: "paused", reason: MISSION_GOAL_RESTART_REASON, boot: "boot_2", updatedAt: now() })
  const second = await createMockPluginHarness({
    skipStartupReconcile: true, now, storageData: first.storageData, goals: first.goals, sessions: first.sessions,
  })
  try {
    const runtime = new MissionRuntimeV3(second.ctx, storeFor(second, parent, now), { now })
    assert.equal(await runtime.reconcileStartup({ missionIDs: [parent.id], retryDelayMs: 0 }), 1)
    assert.equal(await runtime.reconcileStartup({ missionIDs: [parent.id], retryDelayMs: 0 }), 0)
    const after = await read(second, parent.id)
    assert.equal(second.goals.get(sid)?.status, "active")
    assert.equal(after.goal?.childWait, undefined)
    assert.equal(after.goal?.childResult, childA.id)
    assert.equal(after.goal?.restartResumes, 1)
    assert.equal(resumes(second, sid), 1)
    assert.equal(second.prompts.length, 0)
  } finally { await second.dispose() }
})

for (const withSibling of [true, false]) {
  it(`reconciles a restart pause without childResult after drifted terminal child (sibling active: ${withSibling})`, async () => {
    const now = makeClock()
    const first = await createMockPluginHarness({ skipStartupReconcile: true, now })
    const parent: MissionDocV3 = await first.callRpc("create", { title: "Parent", objective: "Coordinate", start: true })
    const childA: MissionDocV3 = await first.callRpc("create", { parentID: parent.id, title: "A", objective: "Work A" })
    if (withSibling) await first.callRpc("create", { parentID: parent.id, title: "B", objective: "Work B" })
    const sid = parent.sessionID!
    try {
      assert.equal((await first.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
      const token = projectTokenFor(parent.projectID, parent.projectCanonical)
      const childKey = missionDocKey(token, childA.id)
      const storedChild = structuredClone(first.storageData.get(childKey)) as MissionDocV3
      // Simulate child A completing and crashing before updating parent link or setting childResult.
      const endedAt = now()
      first.storageData.set(childKey, {
        ...storedChild, status: "completed", summary: "A done", revision: storedChild.revision + 1, updatedAt: endedAt,
        runs: storedChild.runs.map(r => ({ ...r, status: "completed" as const, endedAt, summary: "A done" })),
      } as any)
    } finally { await first.dispose() }

    const prev = first.goals.get(sid)!
    first.goals.set(sid, { ...prev, status: "paused", reason: MISSION_GOAL_RESTART_REASON, boot: "boot_2", updatedAt: now() })
    const second = await createMockPluginHarness({
      skipStartupReconcile: true, now, storageData: first.storageData, goals: first.goals, sessions: first.sessions,
    })
    try {
      const runtime = new MissionRuntimeV3(second.ctx, storeFor(second, parent, now), { now })
      await runtime.reconcileStartup({ retryDelayMs: 0 })
      await flushMicrotasks()
      const after = await read(second, parent.id)
      assert.equal(after.nodes.find(n => n.kind === "mission" && n.childMissionID === childA.id)?.status, "completed")
      assert.equal(after.goal?.childResult, undefined)
      if (withSibling) {
        assert.equal(second.goals.get(sid)?.status, "paused")
        assert.ok(after.goal?.childWait)
        assert.equal(resumes(second, sid), 0)
      } else {
        assert.equal(second.goals.get(sid)?.status, "active")
        assert.equal(after.goal?.childWait, undefined)
        assert.equal(resumes(second, sid), 1)
        assert.equal(await runtime.reconcileStartup({ retryDelayMs: 0 }), 0)
        assert.equal(resumes(second, sid), 1)
      }
    } finally { await second.dispose() }
  })
}

// ---------------------------------------------------------------------------
// 4. Stale returns: old pass, old wait, stopped/detached child, finished parent
// ---------------------------------------------------------------------------

it("clears prior childWait and childResult on manual start and rejects stale pass predicates", async () => {
  const now = makeClock()
  const h = await createMockPluginHarness({ skipStartupReconcile: true, now })
  try {
    const { parent, childA, sid } = await nativeTeam(h)
    assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
    assert.equal((await h.callTool("mission_report", doneReport, childA.sessionID!)).notifiedParent, true)
    assert.equal((await read(h, parent.id)).goal?.childResult, childA.id)

    // End pass 1 without clearing goal snapshot (simulate stale goal fields before pass 2 start).
    await h.callTool("mission_report", { outcome: "completed", summary: "Pass 1 done" }, sid)
    const token = projectTokenFor(parent.projectID, parent.projectCanonical)
    const parentKey = missionDocKey(token, parent.id)
    const afterPass1 = structuredClone(h.storageData.get(parentKey)) as MissionDocV3
    assert.equal(afterPass1.goal?.childWait, undefined)
    assert.equal(afterPass1.goal?.childResult, undefined)

    // Inject stale childWait/childResult from pass 1 and start pass 2: startMission must clear both.
    const oldRunID = parent.runs[0]!.id
    const staleAt = now()
    h.storageData.set(parentKey, {
      ...afterPass1,
      goal: {
        goalID: "goal_old", status: "paused", restartResumes: 0, updatedAt: staleAt,
        childResult: childA.id,
        childWait: { sessionID: sid, runID: oldRunID, pausedAt: staleAt, resumeAt: staleAt },
      },
    } as any)
    await h.callRpc("control", { missionID: parent.id, action: "start" })
    const pass2 = await read(h, parent.id)
    assert.equal(pass2.goal?.childWait, undefined)
    assert.equal(pass2.goal?.childResult, undefined)

    // Predicate check: a childWait bound to an old runID must fail every binding predicate on pass 2.
    const live = h.goals.get(sid)!
    const staleDoc: MissionDocV3 = {
      ...pass2,
      goal: {
        ...pass2.goal!,
        childWait: { sessionID: sid, runID: oldRunID, pausedAt: live.updatedAt, resumeAt: live.updatedAt },
      },
    }
    assert.equal(childWaitBoundToPass(staleDoc), false)
    assert.equal(pendingChildRepair(staleDoc, live), false)
    assert.equal(matchesChildWait(staleDoc, { ...live, status: "paused", reason: "Paused by the user" }), false)
    assert.equal(restartedChildWake(staleDoc, { ...live, status: "paused", reason: MISSION_GOAL_RESTART_REASON }), false)
  } finally { await h.dispose() }
})

it("treats a late report from a stopped child as evidence only without waking parent", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true, now: makeClock() })
  try {
    const { parent, childA, childB, sid } = await nativeTeam(h)
    assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, true)

    await h.callRpc("control", { missionID: childA.id, action: "stop" })
    await flushMicrotasks()
    assert.equal(h.goals.get(sid)?.status, "paused")
    assert.equal(resumes(h, sid), 0)

    // Stopped child submits a stale report: evidence only, link stays cancelled, parent stays paused on B.
    const late = await h.callTool("mission_report", doneReport, childA.sessionID!)
    assert.equal(late.notifiedParent, false)
    const doc = await read(h, parent.id)
    assert.equal(doc.nodes.find(n => n.kind === "mission" && n.childMissionID === childA.id)?.status, "cancelled")
    assert.equal(doc.goal?.childResult, undefined)
    assert.ok(doc.goal?.childWait)
    assert.equal(h.goals.get(sid)?.status, "paused")
    assert.equal(resumes(h, sid), 0)

    // Remaining child B finishes and wakes parent once.
    assert.equal((await h.callTool("mission_report", doneReport, childB.sessionID!)).notifiedParent, true)
    assert.equal(h.goals.get(sid)?.status, "active")
    assert.equal(resumes(h, sid), 1)
  } finally { await h.dispose() }
})

it("drops a stale child report if the child is detached before updateParentNode writes", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true, now: makeClock() })
  try {
    const { parent, childA, childB, sid } = await nativeTeam(h)
    assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
    const token = projectTokenFor(parent.projectID, parent.projectCanonical)
    const parentKey = missionDocKey(token, parent.id)
    const childAKey = missionDocKey(token, childA.id)
    const { get } = h.ctx.storage
    let detached = false
    let revAfterDetach = 0
    Object.assign(h.ctx.storage, {
      get: (key: string) => get(key).pipe(Effect.tap(() => Effect.sync(() => {
        if (detached || key !== parentKey) return
        const curA = h.storageData.get(childAKey) as MissionDocV3 | undefined
        if (curA?.status !== "completed") return
        // Simulate a concurrent peer detach committing between updateParentNode's pre-read and store.update lock.
        detached = true
        const curP = structuredClone(h.storageData.get(parentKey)) as MissionDocV3
        revAfterDetach = curP.revision + 1
        h.storageData.set(parentKey, {
          ...curP,
          revision: revAfterDetach,
          nodes: curP.nodes.filter(n => !(n.kind === "mission" && n.childMissionID === childA.id)),
        } as any)
      }))),
    })

    const rep = await h.callTool("mission_report", doneReport, childA.sessionID!)
    assert.equal(detached, true)
    assert.equal(rep.notifiedParent, false)
    await flushMicrotasks()
    const doc = await read(h, parent.id)
    assert.equal(doc.revision, revAfterDetach)
    assert.equal(doc.nodes.some(n => n.kind === "mission" && n.childMissionID === childA.id), false)
    assert.equal(doc.goal?.childResult, undefined)
    assert.ok(doc.goal?.childWait)
    assert.equal(h.goals.get(sid)?.status, "paused")
    assert.equal(resumes(h, sid), 0)

    // Still-attached sibling B finishes and wakes parent once.
    assert.equal((await h.callTool("mission_report", doneReport, childB.sessionID!)).notifiedParent, true)
    assert.equal(h.goals.get(sid)?.status, "active")
    assert.equal(resumes(h, sid), 1)
  } finally { await h.dispose() }
})

for (const interrupted of [false, true]) {
  it(`cancels a delayed upward notifyMission prompt if parent entered childWait meanwhile (interrupted: ${interrupted})`, async () => {
    const now = makeClock()
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now })
    try {
      const { parent, childB, sid } = await nativeTeam(h)
      const snapshotBeforeWait = await read(h, parent.id)
      assert.equal(snapshotBeforeWait.goal?.childWait, undefined)

      assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
      if (interrupted) {
        await h.emitUserInterrupt(sid)
        await flushMicrotasks()
        assert.equal((await read(h, parent.id)).goal?.childWait?.interrupted, true)
      }
      const promptsBefore = h.prompts.length
      const native = new MissionNativeBridge(h.ctx, storeFor(h, parent, now), now)
      const delivered = await native.notifyMission(snapshotBeforeWait, "[Sub-mission · A] completed: Late notice")
      assert.equal(delivered, false)
      assert.equal(h.prompts.slice(promptsBefore).filter(p => p.sessionID === sid).length, 0)
      assert.equal(h.goals.get(sid)?.status, "paused")
      assert.equal(resumes(h, sid), 0)

      if (!interrupted) {
        assert.equal((await h.callTool("mission_report", doneReport, childB.sessionID!)).notifiedParent, true)
        assert.equal(h.goals.get(sid)?.status, "active")
        assert.equal(resumes(h, sid), 1)
      }
    } finally { await h.dispose() }
  })
}

for (const terminal of ["completed", "stopped"] as const) {
  it(`ignores a child report when parent is already ${terminal}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: makeClock() })
    try {
      const { parent, childA, sid } = await nativeTeam(h)
      if (terminal === "completed") {
        await h.callTool("mission_report", { outcome: "completed", summary: "Parent finished" }, sid)
      } else {
        await h.callRpc("control", { missionID: parent.id, action: "stop" })
      }
      const prompts = h.prompts.length
      const beforeResumes = resumes(h, sid)
      const rep = await h.callTool("mission_report", doneReport, childA.sessionID!)
      assert.equal(rep.notifiedParent, false)
      await h.emitToolSuccess(childA.sessionID!)
      await flushMicrotasks()
      const doc = await read(h, parent.id)
      assert.equal(doc.status, terminal)
      assert.equal(doc.goal?.childWait, undefined)
      assert.equal(doc.goal?.childResult, undefined)
      assert.equal(resumes(h, sid), beforeResumes)
      assert.equal(h.prompts.length, prompts)
    } finally { await h.dispose() }
  })
}

for (const stage of ["before armGoal", "pass 2 prior complete", "refused restart with childResult"] as const) {
  it(`keeps parent waiting for a native child still starting or pending restart (${stage})`, async () => {
    const now = makeClock()
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now })
    try {
      const { parent, childA, childB, sid } = await nativeTeam(h)
      const token = projectTokenFor(parent.projectID, parent.projectCanonical)
      const childBKey = missionDocKey(token, childB.id)
      const storedB = structuredClone(h.storageData.get(childBKey)) as MissionDocV3
      if (stage === "before armGoal") {
        // Fresh child before armGoal persists its goal snapshot (or readGoal === unavailable with delivered opening).
        const { goal: _, ...withoutGoal } = storedB
        h.storageData.set(childBKey, withoutGoal as any)
      } else if (stage === "pass 2 prior complete") {
        // Pass 2 started after pass 1 completed, before armGoal has written pass 2's dispatchedAt/activatedAt.
        const pass1End = storedB.runs[0]!.startedAt + 10
        const pass2Start = now()
        h.storageData.set(childBKey, {
          ...storedB,
          runs: [
            { ...storedB.runs[0]!, status: "completed", endedAt: pass1End },
            { id: "run_pass2", trigger: "manual", status: "running", startedAt: pass2Start },
          ],
          goal: {
            goalID: "goal_pass1", status: "complete", dispatchedAt: storedB.runs[0]!.startedAt,
            activatedAt: pass1End, restartResumes: 0, updatedAt: pass1End,
          },
        } as any)
      } else {
        // Refused restart resume saved status:"paused" with childResult pending next retry.
        h.storageData.set(childBKey, {
          ...storedB,
          goal: { ...storedB.goal!, status: "paused", childResult: "msn_leaf" },
        } as any)
      }

      // Stop sibling A: child B is still legitimately advancing, so parent must accept wait and stay paused.
      await h.callRpc("control", { missionID: childA.id, action: "stop" })
      assert.equal((await h.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
      assert.equal(h.goals.get(sid)?.status, "paused")
      assert.equal(resumes(h, sid), 0)

      // When B reports completion, parent wakes exactly once.
      assert.equal((await h.callTool("mission_report", doneReport, childB.sessionID!)).notifiedParent, true)
      const doc = await read(h, parent.id)
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.equal(doc.goal?.childWait, undefined)
      assert.equal(doc.goal?.childResult, childB.id)
      assert.equal(resumes(h, sid), 1)
    } finally { await h.dispose() }
  })
}

for (const event of ["report", "stop"] as const) {
  it(`wakes a parent waiting under MISSION_GOAL_RESTART_REASON once when the last active sibling finishes (${event})`, async () => {
    const now = makeClock()
    const first = await createMockPluginHarness({ skipStartupReconcile: true, now })
    const parent: MissionDocV3 = await first.callRpc("create", { title: "Parent", objective: "Coordinate", start: true })
    const childA: MissionDocV3 = await first.callRpc("create", { parentID: parent.id, title: "A", objective: "Work A" })
    const childB: MissionDocV3 = await first.callRpc("create", { parentID: parent.id, title: "B", objective: "Work B" })
    const sid = parent.sessionID!
    try {
      assert.equal((await first.callTool("mission_report", waitReport, sid)).waitingForChildren, true)
      const token = projectTokenFor(parent.projectID, parent.projectCanonical)
      const childAKey = missionDocKey(token, childA.id)
      const storedA = structuredClone(first.storageData.get(childAKey)) as MissionDocV3
      const endedAt = now()
      first.storageData.set(childAKey, {
        ...storedA, status: "completed", summary: "A done", revision: storedA.revision + 1, updatedAt: endedAt,
        runs: storedA.runs.map(r => ({ ...r, status: "completed" as const, endedAt, summary: "A done" })),
      } as any)
    } finally { await first.dispose() }

    // OpenCode restarted: parent's paused goal now carries MISSION_GOAL_RESTART_REASON.
    const prev = first.goals.get(sid)!
    first.goals.set(sid, { ...prev, status: "paused", reason: MISSION_GOAL_RESTART_REASON, boot: "boot_2", updatedAt: now() })
    const second = await createMockPluginHarness({
      skipStartupReconcile: true, now, storageData: first.storageData, goals: first.goals, sessions: first.sessions,
    })
    try {
      const runtime = new MissionRuntimeV3(second.ctx, storeFor(second, parent, now), { now })
      await runtime.reconcileStartup({ retryDelayMs: 0 })
      await flushMicrotasks()
      // Sibling B is still running: parent must stay paused under MISSION_GOAL_RESTART_REASON.
      assert.equal(second.goals.get(sid)?.status, "paused")
      assert.ok((await read(second, parent.id)).goal?.childWait)
      assert.equal(resumes(second, sid), 0)

      // Now the last sibling B finishes (via report or stop): parent must wake exactly once.
      if (event === "report") {
        assert.equal((await second.callTool("mission_report", doneReport, childB.sessionID!)).notifiedParent, true)
      } else {
        await second.callRpc("control", { missionID: childB.id, action: "stop" })
        await flushMicrotasks()
      }
      const after = await read(second, parent.id)
      assert.equal(second.goals.get(sid)?.status, "active")
      assert.equal(after.goal?.childWait, undefined)
      assert.equal(after.goal?.childResult, event === "report" ? childB.id : undefined)
      assert.equal(after.goal?.restartResumes, 1)
      assert.equal(resumes(second, sid), 1)

      // Subsequent reconciliation must not send a second resume.
      assert.equal(await runtime.reconcileStartup({ retryDelayMs: 0 }), 0)
      assert.equal(resumes(second, sid), 1)
    } finally { await second.dispose() }
  })
}

for (const missing of [false, true]) {
  it(`wakes native parent once when a child with a refused restart is manually paused (lost readback: ${missing})`, async () => {
    const now = makeClock()
    let failChildRead = false, refuseChildResume = false
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      now,
      failGoalRead: id => {
        if (!failChildRead || id !== childSid) return false
        failChildRead = false
        return true
      },
    })
    let childSid = ""
    try {
      const parent: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Coordinate", start: true })
      const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Child", objective: "Delegate" })
      const leaf: MissionDocV3 = await h.callRpc("create", { parentID: child.id, title: "Leaf", objective: "Work" })
      const parentSid = parent.sessionID!
      childSid = child.sessionID!

      // Leaf completes during child's wait so child has childResult = leaf.id on its active goal.
      assert.equal((await h.callTool("mission_report", waitReport, childSid)).waitingForChildren, true)
      assert.equal((await h.callTool("mission_report", doneReport, leaf.sessionID!)).notifiedParent, true)
      assert.equal((await read(h, child.id)).goal?.childResult, leaf.id)

      // Parent enters childWait on child.
      assert.equal((await h.callTool("mission_report", waitReport, parentSid)).waitingForChildren, true)
      assert.equal(h.goals.get(parentSid)?.status, "paused")

      // Intercept child's resume command to simulate a refused restart (with or without lost readback).
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => {
          if (i.sessionID !== childSid || i.text !== "resume" || !refuseChildResume) return command(i)
          return Effect.sync(() => { failChildRead = missing }).pipe(Effect.andThen(Effect.fail(new Error("refused"))))
        },
      })

      // Simulate daemon restart pause on child and trigger refusal handling.
      const restartPause = {
        ...h.goals.get(childSid)!, status: "paused" as const,
        reason: MISSION_GOAL_RESTART_REASON, boot: "boot_2", updatedAt: now(),
      }
      h.goals.set(childSid, restartPause)
      refuseChildResume = true
      await h.emitGoalChanged(childSid, restartPause)
      await flushMicrotasks()
      refuseChildResume = false

      const midChild = await read(h, child.id)
      assert.equal(midChild.goal?.status, "paused")
      assert.equal(midChild.goal?.childResult, leaf.id)
      if (missing) {
        assert.ok(midChild.goal?.childWait?.resumeWindow)
        assert.equal(midChild.goal?.childWait?.pausedAt, undefined)
        assert.equal(midChild.goal?.childWait?.interrupted, undefined)
      } else {
        assert.equal(midChild.goal?.childWait, undefined)
      }
      // Child is still waiting to retry its restart: parent must remain paused.
      assert.equal(h.goals.get(parentSid)?.status, "paused")
      assert.equal(resumes(h, parentSid), 0)

      // User manually pauses the child's goal: child can no longer advance, so parent must wake once.
      const manualPause = { ...restartPause, reason: "Paused by the user", updatedAt: now() }
      h.goals.set(childSid, manualPause)
      await h.emitGoalChanged(childSid, manualPause)
      await flushMicrotasks()

      const finalChild = await read(h, child.id)
      if (missing) {
        assert.equal(finalChild.goal?.childWait?.interrupted, true)
      } else {
        assert.equal(finalChild.goal?.childResult, undefined)
        assert.equal(finalChild.goal?.status, "paused")
      }
      assert.equal(h.goals.get(parentSid)?.status, "active")
      assert.equal((await read(h, parent.id)).goal?.childWait, undefined)
      assert.equal(resumes(h, parentSid), 1)

      // Re-requesting wait while only the manually paused child exists must not pause parent again.
      assert.equal((await h.callTool("mission_report", waitReport, parentSid)).waitingForChildren, false)
      assert.equal(pauses(h, parentSid), 1)
    } finally { await h.dispose() }
  })
}
