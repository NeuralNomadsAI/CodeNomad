import assert from "node:assert/strict"
import { it } from "node:test"
import { Effect, Schema } from "effect"
import { CODENOMAD_MISSIONS_V3_RPC } from "./rpc"
import { missionDocKey, projectTokenFor } from "./schema"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 hour" } }
const { control, document } = CODENOMAD_MISSIONS_V3_RPC.methods

for (const [launchLimit, outcome] of [[1, "completed"], [1, "failed"], [2, "completed"]] as const) {
  it(`proves settlement of the same scheduled pass before calendar readback (limit ${launchLimit}, ${outcome})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [daily] })
      const key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
      h.storageData.set(key, { ...m, launchLimit })
      const missionID = m.id
      await h.callTool("codenomad_mission_tick", { missionID, scheduleID: daily.id }, m.sessionID)
      await h.callRpc("control", { missionID, action: "pause", graceful: true })
      const { mission: before } = await h.callRpc("document", { missionID, compact: true })
      const calendars = async () => (await h.callRpc("inventory", { view: "calendars", offset: 0 })).missions
      assert.equal((await calendars()).length, 1)
      assert.equal(before.runs.at(-1).status, "running")
      reportDuringResume(h, m.sessionID, outcome)
      const result = await h.callRpc("control", { missionID, action: "resume", compact: true, expectedRevision: before.revision })
      const { mission } = Schema.decodeUnknownSync(control.output)(result)
      assert.ok(mission && mission.revision > before.revision)
      assert.equal(mission.sessionID, before.sessionID)
      assert.equal(mission.runs.at(-1)?.id, before.runs.at(-1).id)
      assert.equal(mission.runs.at(-1)?.status, outcome)
      assert.equal(mission.status, launchLimit === 1 ? outcome : "idle")
      assert.equal(mission.schedules[0]?.enabled, launchLimit === 2)
      assert.equal(mission.launches, 1)
      assert.equal(mission.launchLimit, launchLimit)
      const { mission: panel } = Schema.encodeSync(document.output)(await h.callRpc("document", { missionID, panel: true }))
      assert.deepEqual([panel.sessionID, panel.revision, panel.status, panel.runs.at(-1)?.id],
        [mission.sessionID, mission.revision, mission.status, mission.runs.at(-1)?.id])
      const rows = await calendars()
      assert.equal(rows.length, launchLimit === 1 ? 0 : 1)
      if (rows.length) assert.equal(rows[0].revision, mission.revision)
    } finally { await h.dispose() }
  })
}

for (const refused of [false, true]) {
  it(`recovers one transient owner scan during deferred delivery (resume refused: ${refused})`, async () => {
    let fail = false, faults = 0
    const h = await createMockPluginHarness({
      skipStartupReconcile: true, failStorageScan: () => {
        if (!fail) return false
        fail = false
        faults++
        return true
      },
    })
    try {
      const { id: missionID, sessionID } = await h.callRpc("create", { title: "Scan", objective: "Finish" })
      const worker = "ses_worker"
      await h.callTool("mission_task", { action: "create", key: "work", sessionID: worker, status: "running" }, sessionID)
      await h.callTool("mission_task", { action: "create", key: "next", blockedBy: ["work"] }, sessionID)
      await h.callRpc("control", { missionID, action: "pause", graceful: true })
      const before = h.prompts.length
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => input.text !== "resume" ? command(input)
          : Effect.promise(async () => {
            await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, worker)
            fail = true
          }).pipe(Effect.andThen(refused ? Effect.fail(new Error("refused")) : command(input))),
      })
      const resume = h.callRpc("control", { missionID, action: "resume" })
      if (refused) await assert.rejects(resume, { data: { code: "conflict" } })
      else await resume
      assert.equal(faults, 1)
      const { mission } = await h.callRpc("document", { missionID })
      assert.equal(mission.status, refused ? "paused" : "running")
      assert.equal(mission.reports.length, 1)
      assert.deepEqual(mission.nodes.map((n: { status: string }) => n.status), ["completed", "ready"])
      assert.equal(h.prompts.length - before, refused ? 0 : 1)
    } finally { await h.dispose() }
  })
}

function reportDuringResume(h: MockHarness, sessionID: string, outcome = "completed") {
  const { command } = h.ctx.session
  Object.assign(h.ctx.session, {
    command: (input: Parameters<typeof command>[0]) => input.text !== "resume" ? command(input)
      : Effect.promise(() => h.callTool("mission_report", { outcome, summary: "Done" }, sessionID))
        .pipe(Effect.andThen(command(input))),
  })
}

for (const scheduled of [false, true]) {
  for (const compact of [false, true]) {
    it(`returns the same pass settled during resume (scheduled: ${scheduled}, compact: ${compact})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const { id: missionID, sessionID } = await h.callRpc("create", {
          title: "Check", objective: "Verify", start: true, schedules: scheduled ? [daily] : [],
        })
        await h.callRpc("control", { missionID, action: "pause", graceful: true })
        const { mission: before } = await h.callRpc("document", { missionID, compact: true })
        const pass = before.runs.at(-1)
        assert.equal(before.status, "paused")
        assert.equal(pass.status, "running")
        reportDuringResume(h, sessionID)
        const input = Schema.decodeUnknownSync(control.input)({
          missionID, action: "resume", expectedRevision: before.revision, compact,
        })
        const { mission, affectedIDs } = Schema.decodeUnknownSync(control.output)(await h.callRpc("control", input))
        assert.ok(mission)
        assert.deepEqual(affectedIDs, [missionID])
        assert.equal(mission.status, scheduled ? "idle" : "completed")
        assert.equal(mission.sessionID, sessionID)
        assert.ok(mission.revision > before.revision)
        const last = mission.runs.at(-1)!
        assert.equal(last.id, pass.id)
        assert.equal(last.startedAt, pass.startedAt)
        assert.equal(last.status, "completed")
        assert.ok(last.endedAt)
        assert.equal(mission.reports.length, compact ? 0 : 1)
        const { mission: stored } = await h.callRpc("document", { missionID })
        assert.equal(mission.revision, stored.revision)
        assert.equal(stored.status, mission.status)
        if (!compact) assert.equal(mission.reports[0]?.summary, "Done")
      } finally { await h.dispose() }
    })
  }
}

it("does not acknowledge a refused resume even when a report advances the revision", async () => {
  let refuse = false
  const h = await createMockPluginHarness({ skipStartupReconcile: true, failGoalCommand: () => refuse })
  try {
    const { id: missionID, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify" })
    const { mission: before } = await h.callRpc("control", { missionID, action: "pause", graceful: true })
    reportDuringResume(h, sessionID)
    refuse = true
    await assert.rejects(h.callRpc("control", {
      missionID, action: "resume", compact: true, expectedRevision: before.revision,
    }), { data: { code: "conflict" } })
    const { mission } = await h.callRpc("document", { missionID })
    assert.ok(mission.revision > before.revision)
    assert.equal(mission.status, "paused")
    assert.equal(mission.runs.at(-1).status, "running")
  } finally { await h.dispose() }
})
