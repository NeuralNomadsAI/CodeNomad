import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { Automation } from "@opencode/schema/automation"
import { ProjectID } from "@opencode/schema/project-id"
import { Session } from "@opencode/schema/session"
import { Effect, Schema } from "effect"
import { migrateLegacyMissionsV2ToV3 } from "./migrate"
import { CODENOMAD_MISSIONS_V3_RPC } from "./rpc"
import { missionDocKey, missionProjectPrefix, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, tickArgs, type MockHarness } from "./test-harness"

const encodeList = Schema.encodeSync(CODENOMAD_MISSIONS_V3_RPC.methods.list.output)
const epoch = 1_760_000_000_000
const directory = "/repo/demo", project = "prj_demo", token = projectTokenFor(project, directory)
const missionID = "msn_saved", sessionID = "ses_saved"
const docKey = `codenomad-missions/documents-v1/project/${token}/missions/${missionID}`

async function list(h: MockHarness) {
  const result = encodeList(await h.callRpc("list"))
  assert.equal(result.missions.length, 1)
  return result.missions[0]!.mission
}

function recurring(launchedCount: number, ends: Record<string, number> = {}) {
  const history = Array.from({ length: Math.min(30, launchedCount) }, (_, i) => ({
    id: `psg_${i}`, createdAt: epoch + i * 1000, admittedAt: epoch + i * 1000, settledAt: epoch + i * 1000 + 500,
    outcome: "completed",
  }))
  return {
    version: 1, id: missionID, projectID: project, projectCanonical: directory, state: "running",
    firstPlayedAt: epoch - 60_000, launchedCount, settledCount: launchedCount, successfulCount: launchedCount,
    history, lastSuccessfulPassageID: history.at(-1)?.id ?? null,
    configuration: {
      title: "Daily", objective: "Check", coordinatorSessionID: sessionID,
      launch: { timing: { kind: "cron", expression: "0 9 * * *", zone: "UTC" }, condition: null,
        ends: { at: null, maxLaunches: null, afterMs: null, ...ends } },
    },
  }
}

async function tick(h: MockHarness) {
  const doc = await list(h)
  return h.callTool("codenomad_mission_tick", { missionID, scheduleID: doc.schedules[0]!.id }, sessionID)
}

describe("v2 recurring launch barriers", () => {
  for (const kind of ["mission", "shell"]) {
    it(`preserves the last failed ${kind} pass and its parent link when the next tick expires`, async () => {
      const minute = 60_000
      let now = epoch
      const source = recurring(0, { at: epoch + 90 * minute })
      const launch = { ...source.configuration.launch, timing: { kind: "every", intervalMs: 60 * minute } }
      const storageData = new Map<string, Schema.Json>([[docKey, { ...source, configuration: { ...source.configuration, launch } }]])
      const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true, now: () => now,
        runShell: async () => ({ exitCode: 1, output: "Failed" }) })
      try {
        h.sessions.set(sessionID, { id: sessionID, title: "Hourly", projectID: project })
        const migrated = await list(h)
        const parent = await h.callRpc("create", { title: "Parent", objective: "Review", start: false })
        const rule = migrated.schedules[0]!
        const child = await h.callRpc("update", { missionID, parentID: parent.id,
          schedules: [kind === "shell" ? { ...rule, kind, command: "mock" } : rule] })
        const id = child.schedules[0].automationID
        const args = tickArgs(h, id)
        const fire = () => h.callTool("codenomad_mission_tick", args, sessionID, id)
        const read = async (id: string) => (await h.callRpc("document", { missionID: id })).mission
        now += 60 * minute
        assert.equal((await fire()).outcome, kind === "shell" ? "failed" : "fired")
        if (kind === "mission") await h.callTool("mission_report", { outcome: "failed", summary: "Failed" }, sessionID)
        const settled = await read(missionID)
        assert.equal(settled.status, "idle")
        assert.equal(settled.runs[0].status, "failed")
        now += 60 * minute
        assert.deepEqual(await fire(), { outcome: "skipped", reason: "schedule-exhausted" })
        const expired = await read(missionID)
        assert.deepEqual(expired.runs, settled.runs)
        assert.equal(expired.launches, 1)
        assert.deepEqual([expired.status, (await read(parent.id)).nodes[0].status], ["failed", "failed"])
      } finally { await h.dispose() }
    })
  }

  for (const bound of ["count", "deadline"] as const) {
    it(`stops admitting ticks at the migrated ${bound}`, async () => {
      let now = epoch + 10_000
      const deadline = now + 60_000
      const doc = recurring(1, bound === "count" ? { maxLaunches: 2 } : { at: deadline + 60_000, afterMs: 130_000 })
      const data = new Map<string, Schema.Json>([[docKey, { ...doc, slotEndsAt: bound === "count" ? null : deadline }]])
      const h = await createMockPluginHarness({ storageData: data, skipStartupReconcile: true, now: () => now })
      try {
        h.sessions.set(sessionID, { id: sessionID, title: "Daily", projectID: project })
        assert.equal((await tick(h)).outcome, "fired")
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
        now = deadline + 1
        assert.equal((await tick(h)).outcome, "skipped")
        const after = await list(h)
        assert.equal(after.launches, 2)
        assert.ok(after.schedules.every(rule => !rule.enabled))
        assert.equal(h.prompts.length, 1)
      } finally { await h.dispose() }
    })
  }

  it("persists both document limits at the earlier relative deadline", async () => {
    const data = new Map<string, Schema.Json>([[docKey, recurring(1, { maxLaunches: 3, at: epoch + 240_000, afterMs: 180_000 })]])
    const h = await createMockPluginHarness({ storageData: data, skipStartupReconcile: true, now: () => epoch + 10_000 })
    try {
      const doc = await list(h)
      assert.deepEqual([doc.launchLimit, doc.launchEndsAt], [3, epoch + 120_000])
    } finally { await h.dispose() }
  })

  it("suspends a relative end with no recorded anchor", async () => {
    const data = new Map<string, Schema.Json>([[docKey, { ...recurring(0, { afterMs: 180_000 }), firstPlayedAt: null }]])
    const h = await createMockPluginHarness({ storageData: data, skipStartupReconcile: true })
    try {
      const doc = await list(h)
      assert.deepEqual([doc.status, doc.schedules[0].enabled], ["paused", false])
    } finally { await h.dispose() }
  })
})

describe("v2 launch total repair", () => {
  const key = missionDocKey(token, missionID)
  const marker = `${missionProjectPrefix(token)}_repaired_v2`
  const oldRepair = { version: 3, repairedAt: epoch + 60_000, missionIDs: [], launches: true }

  for (const admitted of [false, true]) {
    it(`restores limits after v3 settled its passes (already admitted=${admitted})`, async () => {
      const source = recurring(0, { maxLaunches: admitted ? 2 : 1, at: epoch + 100_000 })
      const storageData = new Map<string, Schema.Json>([[docKey, {
        ...source, launchedCount: admitted ? 1 : 0,
        pending: admitted ? { admittedAt: epoch + 1_000, coordinatorSessionID: sessionID } : null,
      }]])
      const first = await createMockPluginHarness({ storageData, skipStartupReconcile: true, now: () => epoch + 60_000 })
      try {
        const { launchLimit: _, launchEndsAt: _end, launches: _count, ...old } = await list(first)
        const runs = [
          ...old.runs.map(r => ({ ...r, status: "completed", endedAt: epoch + 65_000, summary: "First" })),
          { id: "run_next", scheduleID: old.schedules[0].id, trigger: "schedule", status: "completed",
            startedAt: epoch + 70_000, endedAt: epoch + 75_000 },
        ]
        storageData.set(key, { ...old, status: "idle", runs, revision: 12 } as Schema.Json)
        storageData.set(marker, oldRepair)
      } finally { await first.dispose() }
      const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true, now: () => epoch + 110_000 })
      try {
        assert.equal((await tick(h)).outcome, "skipped")
        const doc = await list(h)
        assert.deepEqual([doc.launchLimit, doc.launchEndsAt, doc.launches], [admitted ? 2 : 1, epoch + 100_000, admitted ? 2 : 1])
        assert.equal(doc.runs.at(-1)?.id, "run_next")
        if (admitted) assert.equal(doc.runs[0].summary, "First")
      } finally { await h.dispose() }
    })
  }

  for (const later of [false, true]) it(`counts the omitted settled calendar slot (later v3 pass=${later})`, async () => {
    const storageData = new Map<string, Schema.Json>()
    const { launches: _, ...old } = await converted("calendar", true, storageData)
    const runs = old.runs.slice(0, -1)
    if (later) runs.push({ id: "run_followup", startedAt: epoch + 70_000, trigger: "manual", status: "completed" })
    storageData.set(key, { ...old, runs } as Schema.Json)
    storageData.set(marker, oldRepair)
    const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true, now: () => epoch + 90_000 })
    try {
      assert.equal((await tick(h)).outcome, "fired")
      const doc = await list(h)
      assert.equal(doc.launches, later ? 39 : 38)
      assert.deepEqual(doc.runs.slice(0, old.runs.length), old.runs)
      if (later) assert.equal(doc.runs.at(-2)?.id, "run_followup")
    } finally { await h.dispose() }
  })

  for (const matches of [true, false]) {
    it(`repairs a marked conversion only with matching receipts (match=${matches})`, async () => {
      const storageData = new Map<string, Schema.Json>([[docKey, recurring(37, { maxLaunches: 39 })]])
      const options = { storageData, skipStartupReconcile: true, now: () => epoch + 60_000 }
      const first = await createMockPluginHarness(options)
      try {
        const { launches: _, launchLimit: _limit, ...old } = await list(first)
        const runs = old.runs.map((r, i) => !matches && i === 12 ? { ...r, startedAt: r.startedAt + 1 } : r)
        storageData.set(missionDocKey(token, missionID), { ...old, runs, title: "Edited", revision: 42 } as Schema.Json)
        storageData.set(marker, { version: 3, repairedAt: options.now(), missionIDs: [] })
      } finally { await first.dispose() }
      const h = await createMockPluginHarness(options)
      let revision
      try {
        const before = await list(h)
        if (!matches) assert.deepEqual([before.revision, before.launches, before.launchLimit], [42, undefined, undefined])
        assert.equal((await tick(h)).outcome, "fired")
        const doc = await list(h)
        assert.equal(doc.launches, matches ? 38 : 31)
        if (matches) assert.equal(doc.launchLimit, 39)
        assert.equal(doc.title, "Edited")
        revision = doc.revision
      } finally { await h.dispose() }
      const restarted = await createMockPluginHarness(options)
      try {
        const doc = await list(restarted)
        assert.deepEqual([doc.launches, doc.revision], [matches ? 38 : 31, revision])
      } finally { await restarted.dispose() }
    })
  }

  it("adds only the later v3 runs to a proven suffix, keeping the replacement schedule", async () => {
    const storageData = new Map<string, Schema.Json>([[docKey, recurring(37, { maxLaunches: 39 })]])
    const options = { storageData, skipStartupReconcile: true, now: () => epoch + 60_000 }
    const first = await createMockPluginHarness(options)
    try {
      const { launches: _, launchLimit: _limit, ...old } = await list(first)
      const runs = [...old.runs.slice(1), { id: "run_new", startedAt: epoch + 80_000, trigger: "manual", status: "completed" }]
      const schedules = [{ ...old.schedules[0], trigger: { type: "every", every: "1 hour" } }]
      storageData.set(missionDocKey(token, missionID), { ...old, runs, schedules } as Schema.Json)
      storageData.set(marker, { version: 3, repairedAt: options.now(), missionIDs: [] })
    } finally { await first.dispose() }
    const h = await createMockPluginHarness(options)
    try {
      const doc = await list(h)
      assert.deepEqual([doc.launches, doc.launchLimit, doc.schedules[0].trigger.type], [38, undefined, "every"])
    } finally { await h.dispose() }
  })
})

describe("calendar launch totals beyond history retention", () => {
  it("counts admitted launches once across eviction, excluding waiting and skipped ticks", async () => {
    let head = 0
    const h = await createMockPluginHarness({
      skipStartupReconcile: true, runGit: async () => head.toString(16).padStart(40, "0"),
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        title: "Check", objective: "Check",
        schedules: [{
          id: "sch_main", name: "Main", kind: "mission", enabled: true,
          trigger: { type: "every", every: "15 minutes" },
          conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }],
        }],
      })
      const tick = () => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: "sch_main" }, m.sessionID!)
      assert.equal((await tick()).outcome, "waiting")
      const ids: string[] = []
      for (head = 1; head <= 31; head++) {
        const fired = await tick()
        assert.equal(fired.outcome, "fired")
        ids.push(fired.runID)
        if (head === 1) assert.equal((await tick()).outcome, "skipped")
        await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID!)
      }
      const result = await list(h)
      assert.deepEqual(result.runs.map(run => run.id), ids.slice(1))
      assert.equal(result.launches, 31)
    } finally { await h.dispose() }
  })

  it("continues an older v3 from only its retained non-skipped receipts", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m: MissionDocV3 = await h.callRpc("create", { title: "Check", objective: "Check", start: false })
      const { launches: _, ...old } = m
      h.storageData.set(missionDocKey(token, m.id), {
        ...old, revision: 90,
        runs: Array.from({ length: 30 }, (_, i) => ({
          id: `run_${i}`, trigger: "schedule", status: i === 1 ? "skipped" : "completed", startedAt: epoch + i,
        })),
      } as Schema.Json)
      await h.callRpc("control", { missionID: m.id, action: "start" })
      const result = await list(h)
      assert.equal(result.launches, 30)
      assert.equal(result.runs.length, 30)
    } finally { await h.dispose() }
  })

  for (const source of ["document", "calendar"] as const) {
    it(`preserves the historical launch total from a v2 ${source} independently of its bounded history`, async () => {
      const result = await converted(source)
      assert.equal(result.runs.length, source === "document" ? 30 : 21)
      assert.equal(result.launches, 37)
    })
  }

  it("uses a calendar's surviving receipts when only its one-time document has a counter", async () => {
    const result = await converted("calendar", false)
    assert.equal(result.launches, 21)
  })

  it("keeps a failed v2 reservation without counting it as an admitted launch", async () => {
    const storageData = new Map<string, Schema.Json>()
    storageData.set(`codenomad-missions/documents-v1/project/${token}/missions/${missionID}`, {
      id: missionID, state: "paused", launchedCount: 0, settledCount: 1,
      history: [{ id: "psg_old", outcome: "failed", reason: "not-started", admittedAt: null, createdAt: epoch }],
    })
    const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
    try {
      const result = await list(h)
      assert.equal(result.runs[0]?.status, "failed")
      assert.equal(result.launches, 0)
    } finally { await h.dispose() }
  })
})

async function converted(source: "document" | "calendar", hasCalendarTotal = true, storageData = new Map<string, Schema.Json>()) {
  const h = await createMockPluginHarness({ storageData, skipStartupReconcile: true })
  try {
    const kv = h.ctx.storage
    storageData.clear()
    if (source === "document") {
      storageData.set(docKey, recurring(37))
    } else {
      storageData.set(docKey, { id: missionID, state: "finished", launchedCount: 1, history: [] })
      storageData.set(`codenomad-missions/calendar-v1/${token}/cal_saved`, {
        version: 1, coordinatorSessionID: sessionID, ...(hasCalendarTotal ? { launches: 37 } : {}),
        history: Array.from({ length: 20 }, (_, i) => ({ at: epoch + i * 1000, outcome: "completed" })),
        launched: { automationID: "aut_saved", run: 40, missionID, at: epoch + 20_000, outcome: "completed" },
      })
    }
    await migrateLegacyMissionsV2ToV3({
      get: key => Effect.runPromise(kv.get(key)),
      set: (key, value) => Effect.runPromise(kv.set(key, value)),
      remove: key => Effect.runPromise(kv.remove(key)),
      scan: options => Effect.runPromise(kv.scan(options)),
    }, project, directory, () => epoch + 60_000, async () => source === "document" ? [] : [{
      id: Automation.ID.make("aut_saved"), projectID: ProjectID.make(project), directory,
      sessionID: Session.ID.make(`ses_cn_schedule_calendar_${token}`),
      name: "Daily", status: "active", tz: "UTC", trigger: { type: "cron", cron: "0 9 * * *" },
      action: {
        type: "code", code: "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }",
        args: { calendar: "cal_saved", title: "Daily", objective: "Check" },
      },
    }])
    return await list(h)
  } finally { await h.dispose() }
}
