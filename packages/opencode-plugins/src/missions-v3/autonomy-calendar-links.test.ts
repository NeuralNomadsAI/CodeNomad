import assert from "node:assert/strict"
import { it } from "node:test"
import { Effect } from "effect"
import type { MissionDocV3 } from "./schema"
import { createMockPluginHarness, harnessStore, tickArgs, waitUntil } from "./test-harness"
import { appendCompletedShell, calendarRule, setup } from "./test-autonomy"

function assertPassHistory(child: MissionDocV3, before: MissionDocV3) {
  assert.equal(child.launches, before.launches)
  assert.deepEqual(child.runs, before.runs)
  assert.deepEqual(child.reports, before.reports)
}

async function checkCalendarAttachment({ h, create, read }: Awaited<ReturnType<typeof setup>>,
  id: string, status: "completed" | "failed", summary?: string) {
  const before = structuredClone(await read(id))
  assert.equal(before.status, status)
  const parent = await create()
  await h.callRpc("update", { missionID: id, parentID: parent.id })
  const link = (await read(parent.id)).nodes[0]
  assert.deepEqual([link.childMissionID, link.status, link.summary], [id, status, summary])
  await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [link.key] }, parent.sessionID)
  assert.equal((await read(parent.id)).nodes[1].status, status === "completed" ? "ready" : "pending")
  const child = await read(id)
  assert.equal(child.status, status)
  assertPassHistory(child, before)
  if (!summary) {
    const system: Array<{ type: "text"; text: string }> = []
    await Effect.runPromise(h.contextHooks[0]!({ sessionID: parent.sessionID, system }))
    assert.ok(system.some(s => s.text.includes(`[mission:${status}]`)))
    assert.ok(!system.some(s => s.text.includes("Previous result")))
    assert.ok(!h.prompts.some(p => p.sessionID === parent.sessionID && p.text.includes("Previous result")))
  }
}

for (const outcome of ["failed", "completed"]) {
  it(`serializes shells and closes the active coordinator in mixed history (${outcome})`, async () => {
    let commands = 0
    const { h, read } = await setup({ runShell: async () => { commands++; return { exitCode: 0, output: "ok" } } })
    try {
      h.sessions.set("ses_goal", { id: "ses_goal", title: "Parent", projectID: "prj_demo" })
      const parent = await h.callRpc("create", { title: "Parent", objective: "Watch", sessionID: "ses_goal" })
      const m = await h.callRpc("create", { parentID: parent.id, title: "Mixed", objective: "Check", start: true, schedules: [
        calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" },
      ] })
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sh" }, m.sessionID)
      assert.equal((await tick()).outcome, "skipped")
      assert.equal(commands, 0)
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
      // Imported history can contain a finished command after the active coordinator.
      const shell = { id: "run_shell", trigger: "schedule", scheduleID: "sh", shell: true, status: "completed",
        startedAt: m.runs[0].startedAt, endedAt: m.runs[0].startedAt, summary: "ok" }
      stored().runs.push(shell)
      if (outcome === "failed") {
        await h.callRpc("create", { parentID: parent.id, title: "Sibling", objective: "Check" })
        const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, parent.sessionID)
        assert.ok(wait.waitingForChildren)
        await h.emitSessionEvent("session.execution.failed", { sessionID: m.sessionID, error: { status: 400, message: "Rejected" } })
        await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.id === parent.id && (d as any).nodes[0].status === "failed"))
        assert.equal((await read(parent.id)).nodes[0].summary, "Rejected")
      } else {
        const api = h.ctx.experimental.automation, { list } = api
        let release!: () => void, entered = false
        const gate = new Promise<void>(resolve => { release = resolve })
        Object.assign(api, { list: (...args: Parameters<typeof list>) => {
          Object.assign(api, { list })
          entered = true
          return Effect.promise(() => gate).pipe(Effect.andThen(list(...args)))
        } })
        const pending = tick()
        try {
          await waitUntil(() => entered)
          await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID)
        } finally { release() }
        assert.equal((await pending).outcome, "skipped")
        assert.equal(commands, 0)
      }
      const after = await read(m.id)
      assert.equal(after.status, "idle")
      assert.equal(after.runs[0].status, outcome)
      assert.equal(after.runs[0].summary, outcome === "failed" ? "Rejected" : "Done")
      assert.ok(after.runs[0].endedAt)
      assert.deepEqual(after.runs[1], shell)
      assert.equal((await tick()).outcome, "fired")
      assert.equal(commands, 1)
    } finally { await h.dispose() }
  })
}

for (const action of ["attach", "remove", "expire"]) for (const history of ["dev", "marked", "inverse", "later", "skipped", "tie"]) {
  it(`uses the latest admission for calendar results (${action}, ${history})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, create } = await setup({ now, runShell: async () => ({ exitCode: 0, output: "New command" }) })
    try {
      const parent = await create()
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true,
        parentID: action === "attach" ? undefined : parent.id,
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const stored = (key = id) => [...h.storageData.values()].find(d => (d as any)?.id === key) as any
      const tick = (scheduleID: string) => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID }, sessionID)
      const doc = stored()
      if (action === "expire") doc.launchEndsAt = time + 1000
      if (history !== "later" && history !== "tie") appendCompletedShell(doc, history === "marked", now())
      if (history === "inverse") {
        doc.runs[1].status = "failed"
        await h.callTool("mission_report", { outcome: "completed", summary: "Verified" }, sessionID)
      } else {
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Rejected" } })
        await waitUntil(() => stored().status === "idle" && (action === "attach" || stored(parent.id).nodes[0].status === "failed"))
      }
      if (history === "later" || history === "tie") {
        assert.equal((await tick("sh")).outcome, "fired")
        if (history === "tie") stored().runs[1].startedAt = stored().runs[0].startedAt
      }
      if (history === "skipped") stored().runs.push({ id: "run_skip", trigger: "schedule", status: "skipped", startedAt: now() })
      const saved = structuredClone(stored().runs)
      if (action === "attach") await h.callRpc("update", { missionID: id, parentID: parent.id })
      else if (action === "remove") await h.callRpc("update", { missionID: id, schedules: [] })
      else {
        time += 2000
        assert.equal((await tick(calendarRule.id)).reason, "schedule-exhausted")
      }
      const success = ["inverse", "later", "tie"].includes(history)
      const expected = success ? "completed" : "failed"
      const link = stored(parent.id).nodes[0]
      await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [link.key] }, parent.sessionID)
      assert.equal(stored().status, action === "attach" ? "idle" : expected)
      assert.equal(link.status, expected)
      assert.equal(stored(parent.id).nodes[1].status, success ? "ready" : "pending")
      assert.deepEqual(stored().runs, saved)
      assert.equal(stored().launches, 2)
    } finally { await h.dispose() }
  })
}

for (const [name, prior, silent] of [
  ["keeps a missed one-shot distinct from the prior successful pass on attachment", "completed", false],
  ["keeps the failed pass and its summary after a missed one-shot", "failed", false],
  ["fails a missed one-shot without a prior admission", undefined, false],
  ["keeps the prior pass private on a silent move after a missed one-shot", "completed", true],
] as const) {
  it(name, async () => {
    let time = Date.now()
    const fixture = await setup({ now: () => time })
    const { h, create, read } = fixture
    try {
      const old = silent ? await create() : undefined
      const once = { ...calendarRule, trigger: { type: "at", at: new Date(time + 60_000).toISOString() } }
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: !!prior,
        parentID: old?.id, autoReport: silent ? false : undefined, schedules: [once] })
      if (prior) await h.callTool("mission_report", { outcome: prior, summary: "Previous result" }, sessionID)
      const before = structuredClone(await read(id))
      assert.equal(before.status, "idle")
      assert.equal(before.launches, prior ? 1 : 0)
      assert.equal(before.runs.length, before.launches)
      if (prior) assert.deepEqual([before.runs[0].status, before.runs[0].summary], [prior, "Previous result"])
      const native = before.schedules[0].automationID
      const stale = tickArgs(h, native)
      const { set } = h.ctx.storage
      Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
        if (!args[0].endsWith("/" + id)) return set(...args)
        Object.assign(h.ctx.storage, { set })
        assert.ok(!h.automations.has(native))
        time += 60_001
        return Effect.fail(new Error("refused edit"))
      } })
      await assert.rejects(h.callRpc("update", { missionID: id, schedules: [] }), /refused edit/)
      const retired = await read(id)
      const rule = retired.schedules[0]
      assert.deepEqual([rule.enabled, rule.automationID, rule.lastOutcome], [false, undefined, "failed"])
      assert.deepEqual([rule.lastTickAt, rule.lastRunID], [undefined, undefined])
      assertPassHistory(retired, before)
      await checkCalendarAttachment(fixture, id, prior ?? "failed", prior && !silent ? "Previous result" : undefined)
      if (old) assert.equal((await read(old.id)).nodes.length, 0)
      assert.equal((await h.callTool("codenomad_mission_tick", stale, sessionID, native)).outcome, "skipped")
      assertPassHistory(await read(id), before)
    } finally { await h.dispose() }
  })
}

for (const end of ["second pass without a reason", "mismatched terminal status"]) {
  it(`never copies a successful summary onto a failed calendar link (${end})`, async () => {
    let time = Date.now()
    const fixture = await setup({ autonomous: false, now: () => ++time })
    const { h, read, idle } = fixture
    try {
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", start: true, schedules: [calendarRule] })
      await h.callTool("mission_report", { outcome: "completed", summary: "Previous result" }, sessionID)
      if (end === "second pass without a reason") {
        await h.callRpc("control", { missionID: id, action: "start" })
        h.goals.set(sessionID, { ...h.goals.get(sessionID)!, status: "paused", reason: undefined, updatedAt: ++time })
        await idle(sessionID)
        assert.equal((await read(id)).status, "idle")
      }
      await h.callRpc("update", { missionID: id, schedules: [] })
      const child = await read(id)
      assert.equal(child.runs.length, child.launches)
      assert.deepEqual([child.runs[0].status, child.runs[0].summary], ["completed", "Previous result"])
      if (end === "mismatched terminal status") {
        assert.equal(child.launches, 1)
        assert.equal(child.status, "completed")
        const key = [...h.storageData.keys()].find(k => k.endsWith("/" + id))!
        h.storageData.set(key, { ...child, status: "failed" })
      } else {
        assert.equal(child.launches, 2)
        assert.deepEqual([child.runs[1].status, child.runs[1].summary], ["failed", undefined])
      }
      await checkCalendarAttachment(fixture, id, "failed")
    } finally { await h.dispose() }
  })
}

for (const stage of ["report", "provider", "move", "silent", "edit", "later failure", "admitted", "sibling"]) {
  it(`keeps calendar failure provenance after a failed pass (${stage})`, async () => {
    let time = Date.now()
    const { h, create, read } = await setup({ now: () => time })
    const target = await create()
    const old = stage === "move" || stage === "silent" ? await create() : undefined
    const once = { ...calendarRule, trigger: { type: "at", at: new Date(time + 60_000).toISOString() } }
    const sibling = { ...calendarRule, id: "sibling" }
    const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID: old?.id,
      autoReport: stage !== "silent", start: true, schedules: stage === "sibling" ? [once, sibling] : [once] })
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const fail = (text: string) => h.callTool("mission_report", { outcome: "failed", summary: text }, sessionID)
    try {
      if (stage === "provider") {
        await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Earlier failure" } })
        await waitUntil(() => stored().status === "idle")
      } else await fail("Earlier failure")
      const before = structuredClone(stored())
      if (stage === "admitted") await h.callRpc("update", { missionID: id, schedules: [] })
      else {
        const { set } = h.ctx.storage
        Object.assign(h.ctx.storage, { set: (...args: Parameters<typeof set>) => {
          if (!args[0].endsWith("/" + id)) return set(...args)
          Object.assign(h.ctx.storage, { set })
          time += 60_001
          return Effect.fail(new Error("refused edit"))
        } })
        await assert.rejects(h.callRpc("update", { missionID: id, schedules: stage === "sibling" ? [sibling] : [] }), /refused edit/)
        assert.equal(stored().status, stage === "sibling" ? "idle" : "failed")
        assert.equal(stored().schedules[0].lastOutcome, "failed")
        assert.equal(stored().schedules[0].lastRunID, undefined)
        assert.equal(stored().schedules[0].lastTickAt, undefined)
      }
      assert.equal(stored().launches, 1)
      assert.deepEqual(stored().runs, before.runs)
      assert.deepEqual(stored().reports, before.reports)
      if (stage === "edit") await h.callRpc("update", { missionID: id, title: "Edited", schedules: [] })
      if (stage === "later failure") {
        await h.callRpc("control", { missionID: id, action: "start" })
        await fail("Current failure")
      }
      if (old) assert.deepEqual((await read(old.id)).nodes.map((n: any) => [n.status, n.summary]),
        [["failed", stage === "silent" ? undefined : "Earlier failure"]])
    } finally { await h.dispose() }
    const peer = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true,
      storageData: h.storageData, sessions: h.sessions, now: () => ++time })
    try {
      const before = structuredClone(stored())
      await peer.callRpc("update", { missionID: id, parentID: target.id })
      const link = (await peer.callRpc("document", { missionID: target.id })).mission.nodes[0]
      const summary = stage === "silent" ? undefined : stage === "later failure" ? "Current failure" : "Earlier failure"
      assert.deepEqual([link.status, link.summary], ["failed", summary])
      assert.equal(stored().launches, before.launches)
      assert.deepEqual(stored().runs, before.runs)
      assert.deepEqual(stored().reports, before.reports)
    } finally { await peer.dispose() }
  })
}

for (const action of ["remove", "expire", "last launch", "move", "silent", "stopped"]) for (const goal of [false, true]) {
  it(`links the final calendar result after a separate edit (${action}, Goal: ${goal})`, async () => {
    let time = Date.now()
    const { h, create, read, idle } = await setup({ now: () => ++time })
    try {
      const target = await create()
      const old = action === "move" || action === "silent" ? await create() : undefined
      if (goal) h.sessions.set("ses_child", { id: "ses_child", title: "Adopted", projectID: "prj_demo" })
      const { id, sessionID } = await h.callRpc("create", { title: "Periodic", objective: "Verify",
        sessionID: goal ? "ses_child" : undefined, parentID: old?.id, autoReport: action !== "silent",
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: calendarRule.id }, sessionID)
      if (action === "last launch") stored().launchLimit = 2
      if (action === "expire") stored().launchEndsAt = time + 1000
      await tick()
      await h.callTool("mission_report", { outcome: goal ? "failed" : "completed", summary: "Previous result" }, sessionID)
      await tick()
      if (action === "move" || action === "remove") appendCompletedShell(stored(), false, ++time)
      if (goal) {
        h.goals.set(sessionID, { ...h.goals.get(sessionID)!, status: "complete", updatedAt: ++time })
        await idle(sessionID)
      } else await h.emitSessionEvent("session.execution.failed", { sessionID, error: { status: 400, message: "Rejected" } })
      const status = goal ? "completed" : "failed"
      await waitUntil(() => stored().status === (action === "last launch" ? status : "idle"))
      const runs = structuredClone(stored().runs)
      if (action === "expire") {
        time += 2000
        assert.equal((await tick()).reason, "schedule-exhausted")
      } else if (action === "stopped") await h.callRpc("control", { missionID: id, action: "stop" })
      else if (action !== "last launch") await h.callRpc("update", { missionID: id, schedules: [] })
      assert.equal(stored().status, action === "stopped" ? "stopped" : status)
      await h.callRpc("update", { missionID: id, parentID: target.id })
      const link = (await read(target.id)).nodes[0]
      assert.equal(link.status, action === "stopped" ? "cancelled" : status)
      if (action !== "stopped") assert.equal(link.summary, goal || action === "silent" ? undefined : "Rejected")
      if (old) assert.equal((await read(old.id)).nodes.length, 0)
      assert.deepEqual(stored().runs, runs)
    } finally { await h.dispose() }
  })
}

for (const stage of ["attach", "move", "silent", "later"]) {
  it(`pairs an idle child's outcome and summary on a new link (${stage})`, async () => {
    let time = Date.now()
    const { h, create, read, idle } = await setup({ autonomous: false, now: () => ++time,
      runShell: async () => ({ exitCode: 0, output: "New command" }) })
    try {
      const parent = await create()
      const parentID = stage === "attach" ? undefined : (await create()).id
      const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", parentID,
        autoReport: stage !== "silent", start: true,
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      await h.callTool("mission_report", { outcome: "completed", summary: "Previous report" }, sessionID)
      if (stage === "later") {
        await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: "sh" }, sessionID)
      } else {
        await h.callRpc("control", { missionID: id, action: "start" })
        const doc = [...h.storageData.values()].find(d => (d as any)?.id === id) as any
        appendCompletedShell(doc, false, ++time)
        h.goals.set(sessionID, { ...h.goals.get(sessionID)!, status: "paused", reason: "Rejected" })
        await idle(sessionID)
      }
      const before = await read(id)
      assert.equal(before.status, "idle")
      await h.callRpc("update", { missionID: id, parentID: parent.id })
      const link = (await read(parent.id)).nodes[0]
      assert.equal(link.status, stage === "later" ? "completed" : "failed")
      assert.equal(link.summary, stage === "silent" ? undefined : stage === "later" ? "New command" : "Rejected")
      assert.deepEqual((await read(id)).runs, before.runs)
    } finally { await h.dispose() }
  })
}

for (const action of ["move", "remove", "detach"]) for (const later of [false, true]) {
  it(`rechecks a stale parent link against admission order (${action}, later command: ${later})`, async () => {
    let time = Date.now()
    const { h, create, read } = await setup({ now: () => ++time })
    try {
      const parent = await create()
      const target = await create()
      const { id, sessionID } = await h.callRpc("create", { parentID: parent.id, title: "Check", objective: "Verify",
        start: true, schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      await h.callTool("mission_report", { outcome: "failed", summary: "Rejected" }, sessionID)
      const stored = (key: string) => [...h.storageData.values()].find(d => (d as any)?.id === key) as any
      const child = stored(id)
      appendCompletedShell(child, false, ++time)
      // dev appends shell outcomes without publishing a parent link. A link
      // built from the tail alone can also contain a stale success.
      if (later) child.runs[1].startedAt = child.schedules[1].lastTickAt = child.runs[1].endedAt
      else stored(parent.id).nodes[0].status = "completed"
      const history = structuredClone(child.runs)
      if (action !== "move") await h.callTool("mission_task", { action: "create", key: "after",
        blockedBy: [stored(parent.id).nodes[0].key] }, parent.sessionID)
      if (action === "detach") {
        const detach = () => h.callRpc("update", { missionID: id, parentID: null })
        if (later) {
          await detach()
          assert.equal((await read(parent.id)).nodes[0].status, "ready")
        } else {
          await assert.rejects(detach(), /dependency/)
          assert.equal(stored(id).parentID, parent.id)
        }
      } else {
        await h.callRpc("update", { missionID: id, ...(action === "move" ? { parentID: target.id } : { schedules: [] }) })
        const [link, task] = (await read(action === "move" ? target.id : parent.id)).nodes
        assert.deepEqual([link.status, link.summary], later ? ["completed", "ok"] : ["failed", "Rejected"])
        if (task) assert.equal(task.status, later ? "ready" : "pending")
      }
      assert.deepEqual(stored(id).runs, history)
    } finally { await h.dispose() }
  })
}

for (const end of ["complete", "clear", "reason", "report"]) for (const history of ["normal", "dev", "marked", "later"]) {
  it(`publishes only the closing child's summary to a waiting Goal (${end}, ${history})`, async () => {
    let time = Date.now()
    const { h, read, idle } = await setup({ autonomous: false, now: () => ++time })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check", start: true, schedules: [calendarRule] })
      const sid = parent.sessionID
      const child = await h.callTool("mission_manage", { action: "create", title: "Review", objective: "Verify" }, sid)
      const { id, sessionID } = child
      await h.callRpc("update", { missionID: id, schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      if (history !== "normal") {
        appendCompletedShell(stored(), history === "marked", ++time)
        stored().runs[1].summary = "Unrelated command output"
        // Even a command with a later start cannot supply the Goal's own result.
        if (history === "later") stored().runs[1].startedAt = stored().runs[1].endedAt
      }
      const before = structuredClone(stored().runs)
      const link = (await read(parent.id)).nodes[0].key
      await h.callTool("mission_task", { action: "create", key: "after", blockedBy: [link] }, sid)
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, sid)
      assert.equal(wait.waitingForChildren, true)
      if (end === "report") await h.callTool("mission_report", { outcome: "completed", summary: "Verified" }, sessionID)
      else {
        const goal = h.goals.get(sessionID)!
        h.goals.set(sessionID, end === "clear" ? null : end === "reason" ? { ...goal, status: "paused", reason: "Rejected" }
          : { ...goal, status: "complete" })
        await idle(sessionID)
      }
      await waitUntil(() => h.goals.get(sid)?.status === "active")
      const [node, task] = (await read(parent.id)).nodes
      const system: Array<{ type: "text"; text: string }> = []
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system }))
      const context = system.map(s => s.text).join("")
      const summary = end === "report" ? "Verified" : end === "reason" ? "Rejected" : undefined
      assert.equal(node.status, end === "reason" ? "failed" : "completed")
      assert.equal(task.status, end === "reason" ? "pending" : "ready")
      assert.equal(h.commands.filter(c => c.sessionID === sid && c.text === "resume").length, 1)
      assert.equal(stored().runs[0].id, before[0].id)
      assert.equal(stored().runs[0].summary, summary)
      assert.deepEqual(stored().runs.slice(1), before.slice(1))
      assert.ok(context.includes(`Sub-Mission ${id} [${node.status}]`))
      assert.deepEqual([node.summary, context.includes("Unrelated command output")], [summary, false])
      if (summary) assert.ok(context.includes(summary))
    } finally { await h.dispose() }
  })
}

for (const stage of ["command", "expire", "expire later", "expire empty"]) {
  it(`publishes the admitted result when a waiting parent observes a calendar (${stage})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, read } = await setup({ autonomous: false, now, runShell: async () => ({ exitCode: 0, output: "New command" }) })
    try {
      const parent = await h.callRpc("create", { title: "Integrate", objective: "Verify" })
      const { id, sessionID } = await h.callRpc("create", { parentID: parent.id, title: "Review", objective: "Check",
        start: stage !== "command" && stage !== "expire empty",
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
      const tick = (scheduleID: string) => h.callTool("codenomad_mission_tick", { missionID: id, scheduleID }, sessionID)
      if (stage === "expire" || stage === "expire later") {
        appendCompletedShell(stored(), false, now())
        await h.callTool("mission_report", { outcome: "failed", summary: "Verification failed" }, sessionID)
        if (stage === "expire later") assert.equal((await tick("sh")).outcome, "fired")
      }
      if (stage !== "command") stored().launchEndsAt = time
      await h.callRpc("create", { parentID: parent.id, title: "Other", objective: "Keep the parent waiting" })
      const wait = await h.callTool("mission_report", { outcome: "progress", summary: "Wait", waitForChildren: true }, parent.sessionID)
      assert.equal(wait.waitingForChildren, true)
      const result = await tick(stage === "command" ? "sh" : calendarRule.id)
      assert.equal(result.outcome, stage === "command" ? "fired" : "skipped")
      await waitUntil(() => h.goals.get(parent.sessionID)?.status === "active")
      const node = (await read(parent.id)).nodes[0]
      const summary = stage === "expire" ? "Verification failed" : stage === "expire empty" ? undefined : "New command"
      assert.deepEqual([node.status, node.summary], [stage === "expire" ? "failed" : "completed", summary])
      assert.equal(h.commands.filter(c => c.sessionID === parent.sessionID && c.text === "resume").length, 1)
    } finally { await h.dispose() }
  })
}

for (const stage of ["manual", "graceful", "paused", "recognized"]) for (const child of [false, true]) {
  it(`restores the original message behind a completed command (${stage}, child: ${child})`, async () => {
    let time = Date.now()
    const now = () => ++time
    const { h, create } = await setup({ now })
    const parentID = child ? (await create()).id : undefined
    const { id, sessionID } = await h.callRpc("create", { title: "Mixed", objective: "Verify", parentID, start: true,
      schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
    await h.dispose()
    const stored = () => [...h.storageData.values()].find(d => (d as any)?.id === id) as any
    const text = "Verify the original release"
    Object.assign(stored().autonomy, { since: 0, pendingPrompt: text })
    appendCompletedShell(stored(), false, now())
    const history = structuredClone(stored().runs)
    if (stage === "paused") stored().status = "paused"
    const manual = stage === "manual" || stage === "recognized"
    const goal = { id: "other", objective: "Manual", status: "active" as const, updatedAt: now(), boot: "boot", rounds: 0, maxRounds: 10 }
    if (manual) h.goals.set(sessionID, goal)
    const peer = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: !manual,
      sessions: h.sessions, goals: h.goals, storageData: h.storageData, now })
    try {
      if (manual) await waitUntil(() => stored().status === "paused")
      if (stage === "graceful") await peer.callRpc("control", { missionID: id, action: "pause", graceful: true })
      const resume = () => peer.callRpc("control", { missionID: id, action: "resume" })
      peer.goals.set(sessionID, goal)
      const saved = stored().pendingInstruction
      await assert.rejects(resume())
      const receipt = stored().pendingInstruction
      assert.equal(receipt?.text, text)
      assert.equal(receipt.runID, history[0].id)
      if (manual) assert.deepEqual(receipt, saved)
      assert.equal(peer.prompts.length, 0)
      peer.goals.delete(sessionID)
      const { prompt } = peer.ctx.session
      const ids: unknown[] = []
      Object.assign(peer.ctx.session, { prompt: (input: Parameters<typeof prompt>[0]) => {
        ids.push(input.id)
        return prompt(input)
      } })
      if (stage === "recognized") Object.assign(peer.ctx.session, { context: () => Effect.succeed([{ id: receipt.messageID }]) })
      await resume()
      assert.deepEqual(ids, stage === "recognized" ? [] : [receipt.messageID])
      assert.deepEqual(peer.prompts.map(p => p.text), stage === "recognized" ? [] : [text])
      assert.equal(stored().pendingInstruction, undefined)
      assert.deepEqual(stored().runs, history)
    } finally { await peer.dispose() }
  })
}

for (const change of ["command", "pass", "session", "finished", "stop", "shell"]) {
  it(`checks the active coordinator behind a completed command (${change})`, async () => {
    const { h } = await setup()
    try {
      const m = await h.callRpc("create", { title: "Mixed", objective: "Check", start: true,
        schedules: [calendarRule, { ...calendarRule, id: "sh", kind: "shell", command: "echo ok" }] })
      const store = harnessStore(h, m)
      const stored = [...h.storageData.values()].find(d => (d as any)?.id === m.id) as any
      const receipt = { runID: m.runs[0].id, sessionID: m.sessionID, messageID: "msg_original", text: "Check logs" }
      stored.pendingInstruction = receipt
      const previous = structuredClone(stored)
      appendCompletedShell(stored, false, Date.now())
      if (change !== "command") previous.runs = structuredClone(stored.runs)
      if (change === "pass") stored.runs[0].id = "run_replacement"
      if (change === "session") stored.sessionID = "ses_other"
      if (change === "finished") stored.runs[0].status = "completed"
      if (change === "stop") stored.pendingStopSessionIDs = [m.sessionID]
      if (change === "shell") stored.runs[0].shell = true
      const history = structuredClone(stored.runs)
      if (change !== "stop" && change !== "shell") {
        const check = () => store.assertCoordinator(previous)
        const control = () => store.withControlSessions([previous], async () => true)
        if (change === "command") {
          assert.ok(await check())
          assert.ok(await control())
        } else {
          await assert.rejects(check(), /pass changed/)
          await assert.rejects(control(), /pass changed/)
        }
      }
      const updated = await store.update(m.id, undefined, cur => ({ ...cur, title: "Updated" }))
      assert.deepEqual(updated.pendingInstruction, change === "command" ? receipt : undefined)
      assert.deepEqual(updated.runs, history)
    } finally { await h.dispose() }
  })
}
