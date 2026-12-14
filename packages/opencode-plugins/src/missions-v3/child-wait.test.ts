import assert from "node:assert/strict"
import { it } from "node:test"
import { setTimeout as delay } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, waitUntil, type MockHarness } from "./test-harness"

const wait = { outcome: "progress", summary: "Waiting for review", waitForChildren: true }
const result = { outcome: "completed", summary: "Review passed" }
const idle = (h: MockHarness, sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
const read = async (h: MockHarness, missionID: string) => (await h.callRpc("document", { missionID })).mission
async function team(h: MockHarness) {
  const parent = await h.callRpc("create", {
    title: "Integrate", objective: "Check review", start: true,
    schedules: [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1h" } }],
  })
  const child = await h.callTool("mission_manage", { action: "create", title: "Review", objective: "Review changes" }, parent.sessionID)
  return { parent, child, sid: parent.sessionID as string }
}

it("pauses before idle, keeps the scheduled pass open and wakes it once with the result in context", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { parent, child, sid } = await team(h)
    const goal = h.goals.get(sid)!
    const prompts = h.prompts.length
    await h.callTool("mission_report", wait, sid)
    assert.equal(h.goals.get(sid)?.status, "paused")
    await h.emitGoalChanged(sid, h.goals.get(sid)!)
    await idle(h, sid)
    const tick = await h.callTool("codenomad_mission_tick", { missionID: parent.id, scheduleID: "daily" }, sid)
    assert.equal(tick.reason, "already-running")
    const report = await h.callTool("mission_report", result, child.sessionID)
    assert.equal(report.notifiedParent, true)
    assert.equal(h.goals.get(sid)?.status, "active")
    assert.equal(h.goals.get(sid)?.id, goal.id)
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    assert.equal(h.prompts.length, prompts)
    const system: Array<{ type: "text"; text: string }> = []
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system }))
    assert.match(system.map(s => s.text).join(""), /Review passed/)
    const done = await h.callTool("mission_report", result, sid)
    assert.equal(done.mission.status, "idle")
    assert.equal(done.mission.runs.at(-1).id, parent.runs[0].id)
  } finally { await h.dispose() }
})

function removeReportingChild(h: MockHarness, missionID: string, action: string) {
  if (action === "delete") return h.callRpc("delete", { missionID, deleteSessions: false })
  if (action === "detach") return h.callRpc("update", { missionID, parentID: null })
  return h.callRpc("control", { missionID, action })
}

for (const action of ["stop", "delete", "detach", "pause"]) {
  it(`resumes the same pass when the last reporting child leaves (${action}) without another tick`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { parent, child, sid } = await team(h)
      const goal = h.goals.get(sid)!
      await h.callRpc("create", { title: "Silent", objective: "Check", parentID: parent.id, autoReport: false })
      if (action === "detach") await h.callRpc("update", { missionID: parent.id, schedules: [] })
      assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, true)
      await idle(h, sid)
      const prompts = h.prompts.length
      await removeReportingChild(h, child.id, action)
      await waitUntil(() => h.goals.get(sid)?.status === "active", 500)
      const doc = await read(h, parent.id)
      assert.deepEqual(doc.runs, parent.runs)
      assert.equal(doc.launches, 1)
      assert.equal(doc.goal.childWait, undefined)
      assert.equal(h.goals.get(sid)?.id, goal.id)
      assert.equal(h.commands.filter(c => c.sessionID === sid && c.text === "resume").length, 1)
      assert.equal(h.prompts.length, prompts)
    } finally { await h.dispose() }
  })
}

for (const [action, outcome] of [
  ["delete", "progress"], ["detach", "completed"], ["pause", "completed"], ["stop", "completed"],
  ["pause", "blocked"], ["stop", "blocked"],
] as const) {
  it(`rechecks a saved ${outcome} result when the last child leaves after the read budget (${action})`, async () => {
    let target = "", reads = 0
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: id => id === target && ++reads <= 4 })
    try {
      const { parent, child, sid } = await team(h)
      await h.callRpc("update", { missionID: parent.id, schedules: [] })
      const last = outcome !== "completed" ? child
        : await h.callRpc("create", { title: "Test", objective: "Verify", parentID: parent.id })
      assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, true)
      target = sid
      await h.callTool("mission_report", { ...result, outcome }, child.sessionID)
      await h.emitToolSuccess(child.sessionID)
      await waitUntil(() => reads === 4)
      assert.equal(h.goals.get(sid)?.status, "paused")
      await removeReportingChild(h, last.id, action)
      await waitUntil(() => h.goals.get(sid)?.status === "active", 700)
      const doc = await read(h, parent.id)
      assert.deepEqual(doc.runs, parent.runs)
      assert.equal(doc.goal.childWait, undefined)
      assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    } finally { await h.dispose() }
  })
}

for (const action of ["pause", "stop"]) {
  it(`rechecks the wait when retrying ${action} repairs the parent link`, async () => {
    let parentKey = "", childKey = "", failed = false
    const status = action === "pause" ? "paused" : "stopped"
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      failStorageGet: key => {
        if (failed || key !== parentKey || (h.storageData.get(childKey) as MissionDocV3).status !== status) return false
        failed = true
        return true
      } })
    try {
      const { parent, child, sid } = await team(h)
      await h.callRpc("update", { missionID: parent.id, schedules: [] })
      await h.callTool("mission_report", wait, sid)
      const token = projectTokenFor(parent.projectID, parent.projectCanonical)
      parentKey = missionDocKey(token, parent.id)
      childKey = missionDocKey(token, child.id)
      await assert.rejects(removeReportingChild(h, child.id, action), /storage get failed/)
      await removeReportingChild(h, child.id, action)
      await waitUntil(() => h.goals.get(sid)?.status === "active", 700)
      assert.equal((await read(h, parent.id)).goal.childWait, undefined)
      assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    } finally { await h.dispose() }
  })
}

it("retries the eligibility read of a silent sibling when the last reporting child leaves", async () => {
  let key = "", reads = 0
  const h = await createMockPluginHarness({ skipStartupReconcile: true,
    failStorageGet: k => k === key && ++reads === 1 })
  try {
    const { parent, child, sid } = await team(h)
    const sibling = await h.callRpc("create", { parentID: parent.id, title: "Test", objective: "Verify", autoReport: false })
    await h.callRpc("update", { missionID: parent.id, schedules: [] })
    await h.callTool("mission_report", wait, sid)
    key = missionDocKey(projectTokenFor(parent.projectID, parent.projectCanonical), sibling.id)
    await removeReportingChild(h, child.id, "delete")
    await waitUntil(() => h.goals.get(sid)?.status === "active", 700)
    assert.ok(reads >= 2)
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
  } finally { await h.dispose() }
})

for (const fault of ["set", "set-lost", "remove-lost", "read-parent", "remove-refused"]) {
  it(`wakes the same pass once only after the last child's deletion is confirmed (${fault})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { parent, child, sid } = await team(h)
      const token = projectTokenFor(parent.projectID, parent.projectCanonical)
      const parentKey = missionDocKey(token, parent.id), childKey = missionDocKey(token, child.id)
      const goal = h.goals.get(sid)!.id
      assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, true)
      const { get, set, remove } = h.ctx.storage
      const failure = Effect.fail(new Error("storage fault"))
      let injected = false, removals = 0
      Object.assign(h.ctx.storage, {
        get: (key: string) => {
          if (injected || fault !== "read-parent" || key !== parentKey || h.storageData.has(childKey)) return get(key)
          injected = true
          return failure
        },
        set: (key: string, value: Parameters<typeof set>[1]) => {
          if (injected || !fault.startsWith("set") || key !== parentKey || h.storageData.has(childKey)) return set(key, value)
          injected = true
          return fault === "set" ? failure : set(key, value).pipe(Effect.andThen(failure))
        },
        remove: (key: string) => {
          if (key === childKey) removals++
          if (injected || !fault.startsWith("remove") || key !== childKey) return remove(key)
          injected = true
          return fault === "remove-refused" ? failure : remove(key).pipe(Effect.andThen(failure))
        },
      })
      const deletion = removeReportingChild(h, child.id, "delete")
      const refused = fault === "remove-refused"
      if (refused) await assert.rejects(deletion, /storage fault/)
      else {
        await deletion
        await waitUntil(() => h.goals.get(sid)?.status === "active")
      }
      assert.ok(injected)
      assert.equal(removals, 1)
      const doc = await read(h, parent.id)
      assert.equal(h.storageData.has(childKey), refused)
      assert.equal(doc.nodes.length, refused ? 1 : 0)
      assert.equal(!!doc.goal.childWait, refused)
      assert.deepEqual(doc.runs, parent.runs)
      assert.equal(doc.launches, 1)
      assert.equal(h.goals.get(sid)?.id, goal)
      assert.equal(h.goals.get(sid)?.status, refused ? "paused" : "active")
      assert.equal(h.commands.filter(c => c.sessionID === sid && c.text === "resume").length, refused ? 0 : 1)
    } finally { await h.dispose() }
  })
}

it("recovers a transient receipt read after the last child link is deleted", async () => {
  let key = "", failures = 0
  const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
    failStorageGet: k => k === key && !failures && (h.storageData.get(k) as MissionDocV3).nodes.length === 0 && ++failures === 1 })
  try {
    const { parent, child, sid } = await team(h)
    await h.callRpc("update", { missionID: parent.id, schedules: [] })
    await h.callTool("mission_report", wait, sid)
    key = missionDocKey(projectTokenFor(parent.projectID, parent.projectCanonical), parent.id)
    await removeReportingChild(h, child.id, "delete")
    await waitUntil(() => h.goals.get(sid)?.status === "active", 700)
    assert.equal(failures, 1)
    assert.equal((await read(h, parent.id)).goal.childWait, undefined)
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
  } finally { await h.dispose() }
})

for (const event of ["stop", "delete", "detach", "pause", "idle", "report", "tick"]) {
  it(`recovers an unavailable wake read on the same pass (${event})`, async () => {
    let target = "", reads = 0, offline = event === "tick"
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: id => id === target && (++reads <= (event === "report" ? 2 : 1) || offline) })
    try {
      const { parent, child, sid } = await team(h)
      if (event === "idle") await h.callRpc("update", { missionID: child.id, schedules: parent.schedules })
      if (event !== "tick") await h.callRpc("update", { missionID: parent.id, schedules: [] })
      assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, true)
      const prompts = h.prompts.length
      target = sid
      if (event === "idle") {
        h.goals.set(child.sessionID, { ...h.goals.get(child.sessionID)!, status: "complete" })
        await idle(h, child.sessionID)
      } else if (event === "report" || event === "tick") {
        assert.equal((await h.callTool("mission_report", result, child.sessionID)).notifiedParent, false)
        if (event === "tick") {
          await waitUntil(() => reads >= 3)
          await delay(300)
          assert.equal(reads, 3)
          offline = false
          const tick = await h.callTool("codenomad_mission_tick", { missionID: parent.id, scheduleID: "daily" }, sid)
          assert.equal(tick.reason, "already-running")
          assert.equal(h.goals.get(sid)?.status, "active")
        }
      } else await removeReportingChild(h, child.id, event)
      await waitUntil(() => h.goals.get(sid)?.status === "active", 1000)
      const doc = await read(h, parent.id)
      assert.deepEqual(doc.runs, parent.runs)
      assert.equal(doc.goal.childWait, undefined)
      if (["report", "idle", "tick"].includes(event)) assert.equal(doc.goal.childResult, child.id)
      assert.equal(h.commands.filter(c => c.sessionID === sid && c.text === "resume").length, 1)
      assert.equal(h.prompts.length, prompts)
    } finally { await h.dispose() }
  })
}

for (const event of ["idle", "report", "detach", "delete", "new sibling"]) {
  it(`rechecks the saved delivery receipt after a refused wake and unavailable read (${event})`, async () => {
    const lostReadback = event === "delete" || event === "new sibling"
    let target = "", reads = 0, checks = 0, attempts = 0
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: id => lostReadback && id === target && ++reads === 4 })
    try {
      const { parent, child, sid } = await team(h)
      if (event === "idle") await h.callRpc("update", { missionID: child.id, schedules: parent.schedules })
      await h.callRpc("update", { missionID: parent.id, schedules: [] })
      await h.callTool("mission_report", wait, sid)
      target = sid
      const prompts = h.prompts.length
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => {
          if (i.sessionID !== sid || i.text !== "resume" || ++attempts > 1) return command(i)
          const refused = Effect.fail(new Error("refused"))
          return lostReadback ? refused : command(i).pipe(Effect.andThen(refused))
        },
        context: () => ++checks === 1 ? Effect.fail(new Error("offline")) : Effect.succeed([]),
      })
      if (event === "idle") {
        h.goals.set(child.sessionID, { ...h.goals.get(child.sessionID)!, status: "complete" })
        await idle(h, child.sessionID)
      } else if (event === "report") await h.callTool("mission_report", result, child.sessionID)
      else await removeReportingChild(h, child.id, lostReadback ? "delete" : event)
      const key = missionDocKey(projectTokenFor(parent.projectID, parent.projectCanonical), parent.id)
      const receipt = () => (h.storageData.get(key) as MissionDocV3).goal?.childWait
      await waitUntil(() => !!(lostReadback ? receipt()?.resumeWindow : receipt()?.resumeAt))
      if (event === "new sibling") {
        const sibling = await h.callRpc("create", { title: "Test", objective: "Verify", parentID: parent.id })
        await waitUntil(() => reads > 4)
        await idle(h, sid)
        assert.equal(h.goals.get(sid)?.status, "paused")
        assert.equal((await h.callTool("mission_report", result, sibling.sessionID)).notifiedParent, true)
      }
      await waitUntil(() => !receipt(), 900)
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.equal(attempts, lostReadback ? 2 : 1)
      assert.equal(h.prompts.slice(prompts).filter(p => p.sessionID === sid).length, lostReadback ? 0 : 1)
      assert.deepEqual((await read(h, parent.id)).runs, parent.runs)
    } finally { await h.dispose() }
  })
}

it("keeps a child asleep while an ancestor waits for Stop to finish", async () => {
  let target = "", failures = 0
  const h = await createMockPluginHarness({ skipStartupReconcile: true,
    failGoalRead: id => id === target && ++failures <= 2 })
  try {
    const root = await h.callRpc("create", { title: "Root", objective: "Check" })
    const child = await h.callRpc("create", { title: "Child", objective: "Check", parentID: root.id })
    const grand = await h.callRpc("create", { title: "Grandchild", objective: "Check", parentID: child.id })
    await h.callTool("mission_report", wait, child.sessionID)
    target = child.sessionID
    await h.callTool("mission_report", result, grand.sessionID)
    const stop = () => h.callRpc("control", { missionID: root.id, action: "stop" })
    await assert.rejects(stop(), { data: { code: "conflict" } })
    assert.ok((await read(h, root.id)).pendingStopSessionIDs)
    assert.equal((await read(h, child.id)).status, "running")
    await delay(550)
    assert.equal(h.goals.get(target)?.status, "paused")
    assert.equal(h.commands.some(c => c.text === "resume"), false)
    assert.equal((await stop()).mission.status, "stopped")
  } finally { await h.dispose() }
})

it("keeps the delayed notice when a goal event confirms the activation before context is available", async () => {
  let lost = false, checks = 0
  const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalRead: () => {
    const once = lost
    lost = false
    return once
  } })
  try {
    const { parent, child, sid } = await team(h)
    await h.callRpc("update", { missionID: parent.id, schedules: [] })
    await h.callTool("mission_report", wait, sid)
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i) : command(i).pipe(
        Effect.andThen(Effect.sync(() => { lost = true })), Effect.andThen(Effect.fail(new Error("refused")))),
      context: () => ++checks === 1 ? Effect.fail(new Error("offline")) : Effect.succeed([]),
    })
    const prompts = h.prompts.length
    await removeReportingChild(h, child.id, "delete")
    const key = missionDocKey(projectTokenFor(parent.projectID, parent.projectCanonical), parent.id)
    const receipt = () => (h.storageData.get(key) as MissionDocV3).goal?.childWait
    await waitUntil(() => !!receipt()?.resumeWindow)
    const active = h.goals.get(sid)!
    await h.emitGoalChanged(sid, active)
    assert.equal(receipt()?.resumeAt, active.updatedAt)
    await waitUntil(() => !receipt(), 900)
    assert.deepEqual(h.prompts.slice(prompts).map(p => p.sessionID), [sid])
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
  } finally { await h.dispose() }
})

for (const timing of [0, 1, 2, 3, "held"] as const) {
  it(`keeps waiting for a reporting sibling attached ${timing ? `during wake read ${timing}` : "before stop"}`, async () => {
    let target = "", sibling = "", reads = 0
    let attach: () => Promise<void>, release!: () => void
    const hold = new Promise<void>(resolve => { release = resolve })
    const h = await createMockPluginHarness({ skipStartupReconcile: true,
      beforeGoalRead: async id => {
        if (id !== target || ++reads !== (timing === "held" ? 3 : timing)) return
        await attach()
        if (timing === "held") await hold
      } })
    try {
      const { parent, child, sid } = await team(h)
      attach = async () => {
        sibling = (await h.callRpc("create", { title: "Sibling", objective: "Check", parentID: parent.id })).sessionID
      }
      if (!timing) await attach()
      await h.callTool("mission_report", wait, sid)
      target = sid
      await h.callRpc("control", { missionID: child.id, action: "stop" })
      await waitUntil(() => !!sibling, 500)
      await idle(h, sid)
      assert.ok((await read(h, parent.id)).goal.childWait)
      assert.equal(h.commands.some(c => c.text === "resume"), false)
      assert.equal(h.goals.get(sid)?.status, "paused")
      // The report may return before the in-flight wake drains its replay.
      await h.callTool("mission_report", result, sibling)
      release()
      const key = missionDocKey(projectTokenFor(parent.projectID, parent.projectCanonical), parent.id)
      await waitUntil(() => !(h.storageData.get(key) as MissionDocV3).goal?.childWait)
      assert.equal(h.goals.get(sid)?.status, "active")
      assert.deepEqual((await read(h, parent.id)).runs, parent.runs)
      assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    } finally { release(); await h.dispose() }
  })
}

for (const [action, timing, retry] of [
  ["stop", 1], ["stop", 2], ["stop", 3], ["delete", 3], ["detach", 3], ["pause", 3], ["stop", 4],
  ["delete", 2, true],
] as const) {
  it(`honours an interruption during wake read ${timing} after losing the last child (${action})`, async () => {
    let target = "", parentID = "", reads = 0
    const h: MockHarness = await createMockPluginHarness({ skipStartupReconcile: true,
      failGoalRead: id => !!retry && id === target && reads === 1,
      beforeGoalRead: async id => {
        if (id !== target) return
        if (++reads === timing) await h.emitUserInterrupt(id)
        else if (timing === 4 && reads === 3) {
          // A changed link requires another verification but cannot satisfy the wait.
          await h.callRpc("create", { title: "Silent", objective: "Check", parentID, autoReport: false })
        }
      } })
    try {
      const { parent, child, sid } = await team(h)
      assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, true)
      const pause = h.goals.get(sid)
      const prompts = h.prompts.length
      const key = missionDocKey(projectTokenFor(parent.projectID, parent.projectCanonical), parent.id)
      target = sid
      parentID = parent.id
      await removeReportingChild(h, child.id, action)
      await waitUntil(() => h.goals.get(sid)?.status === "active"
        || !!(h.storageData.get(key) as MissionDocV3)?.goal?.childWait?.interrupted)
      assert.equal(h.commands.some(c => c.text === "resume"), false)
      assert.deepEqual(h.goals.get(sid), pause)
      assert.equal(h.prompts.slice(prompts).some(p => p.sessionID === sid), false)
      assert.equal((await read(h, parent.id)).goal.childWait.interrupted, true)
    } finally { await h.dispose() }
  })
}

it("requires explicit coordinator progress, an eligible child and no independent work", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { parent, child, sid } = await team(h)
    await h.callTool("mission_report", { ...wait, waitForChildren: false }, sid)
    await assert.rejects(h.callTool("mission_report", { ...wait, outcome: "completed" }, sid))
    await assert.rejects(h.callTool("mission_report", { ...wait, missionID: parent.id }, child.sessionID))
    await h.callTool("mission_task", { action: "create", key: "check" }, sid)
    await assert.rejects(h.callTool("mission_report", { ...wait, taskKey: "check" }, sid))
    assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, false)
    await h.callTool("mission_task", { action: "update", key: "check", status: "running", sessionID: "ses_worker" }, sid)
    await assert.rejects(h.callTool("mission_report", wait, "ses_worker"))
    assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, false)
    await h.callTool("mission_report", { ...result, taskKey: "check" }, sid)
    await h.callTool("mission_report", result, child.sessionID)
    await h.callRpc("create", { parentID: parent.id, title: "Silent", objective: "Check", autoReport: false })
    assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, false)
    assert.equal(h.commands.some(c => c.text === "pause"), false)
  } finally { await h.dispose() }
})

it("rechecks the live pause just before waking, even with no change event", async () => {
  let reads = 0
  let waiting = ""
  const h: MockHarness = await createMockPluginHarness({
    skipStartupReconcile: true,
    beforeGoalRead: async sid => {
      if (sid !== waiting || ++reads !== 2) return
      const previous = h.goals.get(sid)!
      h.goals.set(sid, { ...previous, updatedAt: previous.updatedAt + 1 })
    },
  })
  try {
    const { sid, child } = await team(h)
    await h.callTool("mission_report", wait, sid)
    waiting = sid
    const report = await h.callTool("mission_report", result, child.sessionID)
    assert.equal(report.notifiedParent, false)
    assert.equal(h.commands.some(c => c.text === "resume"), false)
  } finally { await h.dispose() }
})

it("never pauses a replacement, even after its changed event and with the same objective", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { sid } = await team(h)
    await h.emitGoalChanged(sid, { ...h.goals.get(sid)!, id: "replacement" })
    assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, false)
    assert.equal(h.goals.get(sid)?.status, "active")
  } finally { await h.dispose() }
})

for (const change of ["replaced", "manual pause", "limit", "stop", "pause", "user interrupt"]) {
  it(`leaves the coordinator alone after ${change}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { parent, child, sid } = await team(h)
      await h.callTool("mission_report", wait, sid)
      const paused = h.goals.get(sid)!
      const prompts = h.prompts.length
      if (change === "user interrupt") {
        const events = h.rpcEvents.length
        await h.emitUserInterrupt(sid)
        await waitUntil(() => h.rpcEvents.length > events)
      } else if (change === "stop" || change === "pause") {
        await h.callRpc("control", { action: change, missionID: parent.id, graceful: true })
      } else {
        await h.emitGoalChanged(sid, { ...paused, ...(change === "replaced" ? { id: "another" }
          : change === "manual pause" ? { updatedAt: paused.updatedAt + 1 } : { reason: "Reached the limit of 50 rounds" }) })
      }
      const report = await h.callTool("mission_report", result, child.sessionID)
      assert.equal(report.notifiedParent, false)
      assert.equal(h.prompts.length, prompts)
      assert.equal(h.commands.some(c => c.text === "resume"), false)
    } finally { await h.dispose() }
  })
}

it("drains a report delivered during the native pause without waiting on its own lock", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { child, sid } = await team(h)
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => input.text !== "pause" ? command(input)
        : command(input).pipe(Effect.tap(() => Effect.promise(() => h.callTool("mission_report", result, child.sessionID)))),
    })
    const prompts = h.prompts.length
    const report = await h.callTool("mission_report", wait, sid)
    assert.equal(report.waitingForChildren, false)
    assert.equal(h.goals.get(sid)?.status, "active")
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    assert.equal(h.prompts.length, prompts)
  } finally { await h.dispose() }
})

for (const refused of [false, true]) {
  it(`restores the wait after reload (report already saved: ${refused})`, async () => {
    let refuse = false
    const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalCommand: () => refuse })
    const { child, sid } = await team(h)
    try {
      await h.callTool("mission_report", wait, sid)
      if (refused) {
        refuse = true
        const report = await h.callTool("mission_report", { ...result, outcome: "progress" }, child.sessionID)
        assert.equal(report.notifiedParent, false)
        assert.equal(h.goals.get(sid)?.status, "paused")
      }
    } finally { await h.dispose() }
    let reads = 0
    const next = await createMockPluginHarness({
      goals: h.goals, storageData: h.storageData, reconcileRetryDelayMs: 5,
      failGoalRead: id => refused && id === sid && ++reads === 3,
    })
    try {
      for (const [id, session] of h.sessions) next.sessions.set(id, session)
      if (!refused) {
        assert.equal(next.goals.get(sid)?.status, "paused")
        await next.callTool("mission_report", result, child.sessionID)
      }
      await waitUntil(() => next.goals.get(sid)?.status === "active")
      assert.equal(next.commands.filter(c => c.text === "resume").length, 1)
      assert.equal(next.prompts.length, 0)
    } finally { await next.dispose() }
  })
}

it("never resets the last active round before the native limit check", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { sid } = await team(h)
    h.goals.set(sid, { ...h.goals.get(sid)!, rounds: 50, maxRounds: 50 })
    assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, false)
    assert.equal(h.commands.some(c => c.text === "pause"), false)
  } finally { await h.dispose() }
})

for (const end of ["complete", "clear"]) {
  it(`wakes when an implicit scheduled child finish unblocks work (${end})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { child, parent, sid } = await team(h)
      await h.callRpc("update", { missionID: child.id, schedules: parent.schedules })
      const link = (await read(h, parent.id)).nodes[0].key
      await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [link] }, sid)
      await h.callTool("mission_report", wait, sid)
      h.goals.set(child.sessionID, end === "clear" ? null : { ...h.goals.get(child.sessionID)!, status: "complete" })
      await idle(h, child.sessionID)
      await waitUntil(() => h.goals.get(sid)?.status === "active")
      assert.equal((await read(h, parent.id)).nodes[1].status, "ready")
      assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    } finally { await h.dispose() }
  })
}

for (const fault of ["lost acknowledgement", "unavailable reads"]) {
  it(`keeps the scheduled wait on an applied pause with ${fault}`, async () => {
    let failures = 0
    const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalRead: () => failures-- > 0 })
    try {
      const { child, sid } = await team(h)
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => input.text !== "pause" ? command(input)
          : command(input).pipe(Effect.andThen(fault === "lost acknowledgement"
            ? Effect.fail(new Error("lost")) : Effect.sync(() => { failures = 2 }))),
      })
      assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, true)
      await h.emitGoalChanged(sid, h.goals.get(sid)!)
      await idle(h, sid)
      assert.equal((await h.callTool("mission_report", result, child.sessionID)).notifiedParent, true)
      assert.equal(h.goals.get(sid)?.status, "active")
    } finally { await h.dispose() }
  })
}

it("allows reentrant idle and a second child report, ignoring the delayed pause after resume", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { parent, child, sid } = await team(h)
    const other = await h.callTool("mission_manage", { action: "create", title: "Test", objective: "Check" }, sid)
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => input.sessionID !== sid ? command(input)
        : Effect.promise(async () => {
          await idle(h, sid)
          if (input.text !== "resume") return
          await h.emitGoalChanged(sid, h.goals.get(sid)!)
          await h.callTool("mission_report", result, other.sessionID)
        }).pipe(Effect.andThen(command(input))),
    })
    await h.callTool("mission_report", wait, sid)
    await h.callTool("mission_report", result, child.sessionID)
    const doc = await read(h, parent.id)
    assert.equal(doc.goal.status, "active")
    assert.deepEqual(doc.nodes.map((n: { status: string }) => n.status), ["completed", "completed"])
    assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    const system: Array<{ type: "text"; text: string }> = []
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system }))
    assert.match(system[0]!.text, /Review passed/)
  } finally { await h.dispose() }
})

for (const stage of ["resume", "context", "repair"]) for (const outcome of ["failed", "completed", "progress", "sibling", "write refused"]) {
  it(`rechecks the wake after a report during the last ${stage} check (${outcome})`, async () => {
    let reads = 0, target = "", entered = false, release!: () => void
    const hold = new Promise<void>(resolve => { release = resolve })
    const block = async () => { entered = true; await hold }
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      beforeGoalRead: async id => {
        if (id === target && ++reads === (stage === "resume" ? 2 : stage === "repair" ? 4 : -1)) await block()
      },
    })
    try {
      const { parent, child, sid } = await team(h)
      const sibling = outcome === "sibling" && await h.callTool("mission_manage", { action: "create", title: "Test", objective: "Check" }, sid)
      assert.equal((await h.callTool("mission_report", wait, sid)).waitingForChildren, true)
      target = sid
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text === "resume" && stage !== "resume"
          ? command(i).pipe(Effect.andThen(Effect.fail(new Error("lost")))) : command(i),
        context: () => Effect.promise(async () => { if (stage === "context") await block(); return [] }),
      })
      const pending = h.callTool("mission_report", result, child.sessionID)
      await waitUntil(() => entered)
      if (sibling) {
        assert.equal((await h.callTool("mission_report", result, sibling.sessionID)).notifiedParent, false)
      } else if (outcome === "write refused") {
        const set = h.ctx.storage.set
        Object.assign(h.ctx.storage, { set: () => Effect.fail(new Error("offline")) })
        try { await assert.rejects(h.callTool("mission_report", result, sid)) }
        finally { Object.assign(h.ctx.storage, { set }) }
      } else {
        const ack = await h.callTool("mission_report", { outcome, summary: "Explicit" }, sid)
        assert.equal((await read(h, parent.id)).reports.at(-1).id, ack.report.id)
      }
      const commands = h.commands.length, prompts = h.prompts.length
      release()
      const reply = await pending
      const saved = await read(h, parent.id)
      const wake = outcome !== "failed" && outcome !== "completed"
      assert.equal(saved.summary, sibling || outcome === "write refused" ? wait.summary : "Explicit")
      assert.equal(saved.runs[0].status, wake ? "running" : outcome)
      assert.equal(saved.nodes[0].status, "completed")
      assert.equal(saved.goal.childWait, undefined)
      assert.equal(h.commands.slice(commands).filter(c => c.text === "resume").length, wake && stage === "resume" ? 1 : 0)
      assert.equal(h.prompts.length - prompts, wake && stage !== "resume" ? 1 : 0)
      assert.equal(reply.notifiedParent, wake)
    } finally { release(); await h.dispose() }
  })
}

for (const delivered of [false, true]) {
  it(`repairs a refused resume only if its synthetic input is missing (delivered: ${delivered})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { child, sid } = await team(h)
      await h.callTool("mission_report", wait, sid)
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => input.text !== "resume" ? command(input)
          : command(input).pipe(Effect.andThen(Effect.fail(new Error("synthetic refused")))),
        context: () => Effect.sync(() => delivered ? [{
          type: "synthetic", metadata: { goalID: h.goals.get(sid)!.id },
          time: { created: DateTime.makeUnsafe(h.goals.get(sid)!.updatedAt) },
        }] : []),
      })
      const prompts = h.prompts.length
      assert.equal((await h.callTool("mission_report", result, child.sessionID)).notifiedParent, true)
      assert.equal(h.prompts.length - prompts, delivered ? 0 : 1)
      assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    } finally { await h.dispose() }
  })
}

it("recovers a result committed by an old tool after startup, without a second reload", async () => {
  let refused = false
  const old = await createMockPluginHarness({ skipStartupReconcile: true, failGoalRead: () => refused })
  try {
    const { sid, child } = await team(old)
    await old.callTool("mission_report", wait, sid)
    let seen = false
    const h = await createMockPluginHarness({
      goals: old.goals, storageData: old.storageData, beforeGoalRead: async id => { if (id === sid) seen = true },
    })
    try {
      for (const [id, session] of old.sessions) h.sessions.set(id, session)
      await waitUntil(() => seen)
      refused = true
      assert.equal((await old.callTool("mission_report", result, child.sessionID)).notifiedParent, false)
      await h.emitToolSuccess(child.sessionID)
      await waitUntil(() => h.goals.get(sid)?.status === "active")
      assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
      assert.equal(h.goals.get(child.sessionID), null)
    } finally { await h.dispose() }
  } finally { await old.dispose() }
})

it("retains a missing synthetic delivery across the active event and reload if the fallback also fails", async () => {
  let refuse = false
  const old = await createMockPluginHarness({ skipStartupReconcile: true, failPrompt: () => refuse })
  const { child, sid } = await team(old)
  try {
    await old.callTool("mission_report", wait, sid)
    refuse = true
    const command = old.ctx.session.command
    Object.assign(old.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => input.text !== "resume" ? command(input)
        : command(input).pipe(Effect.andThen(Effect.fail(new Error("synthetic refused")))),
    })
    assert.equal((await old.callTool("mission_report", result, child.sessionID)).notifiedParent, false)
    await old.emitGoalChanged(sid, old.goals.get(sid)!)
    await idle(old, sid)
  } finally { await old.dispose() }
  const h = await createMockPluginHarness({ storageData: old.storageData, goals: old.goals })
  try {
    for (const [id, session] of old.sessions) h.sessions.set(id, session)
    await waitUntil(() => h.prompts.length > 0)
    assert.equal(h.prompts.length, 1)
    assert.equal(h.prompts[0]!.sessionID, sid)
    assert.equal(h.commands.some(c => c.text === "resume"), false)
  } finally { await h.dispose() }
})
