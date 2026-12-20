import assert from "node:assert/strict"
import { it } from "node:test"
import { Schema } from "effect"
import { createHash } from "node:crypto"
import { InventoryInput, InventoryOutput } from "./inventory"
import { CODENOMAD_MISSIONS_V3_RPC } from "./rpc"
import { missionDocKey, projectTokenFor } from "./schema"
import { createMockPluginHarness } from "./test-harness"

it("keeps a report-heavy Mission readable when brief descriptors would exceed the RPC cap", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const base = await h.callRpc("create", { title: "Reports", objective: "Verify", start: false })
    const nodes = Array.from({ length: 128 }, (_, i) => ({
      id: `n${i}`, key: `key-${i}`, kind: "task", title: "Work", role: "worker", brief: "",
      status: "completed", blockedBy: [], createdAt: 1, updatedAt: 2, summary: "例".repeat(i < 78 ? 8000 : 7600),
    }))
    const reports = nodes.slice(78).map(({ key, summary }) => ({
      id: `r-${key}`, nodeKey: key, sessionID: "ses_worker", outcome: "completed", summary,
      evidence: [], next: [], createdAt: 2,
    }))
    const doc = { ...base, nodes, reports }
    const bytes = (output: unknown) => Buffer.byteLength(JSON.stringify({ output }))
    const cap = 4 * 1024 * 1024
    // Leave less room than the cost of the empty-brief descriptors.
    doc.notes = "x".repeat(cap - bytes({ mission: doc }) - 512)
    h.storageData.set(missionDocKey(projectTokenFor("prj_demo", "/repo/demo"), base.id), doc)
    const { document } = CODENOMAD_MISSIONS_V3_RPC.methods
    const read = async (panel: boolean) => Schema.encodeSync(document.output)(
      await h.callRpc("document", { missionID: base.id, panel }))
    const original = await read(false)
    const panel = await read(true)
    assert.ok(bytes(original) < cap)
    assert.ok(bytes(panel) <= bytes(original), `${bytes(panel)} > ${bytes(original)}`)
    assert.deepEqual(panel, original)
  } finally { await h.dispose() }
})

it("keeps a large Mission's task descriptors, selected brief and control acknowledgement below the RPC cap", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const token = projectTokenFor("prj_demo", "/repo/demo")
    const base = await h.callRpc("create", { title: "Large", objective: "Verify" })
    const nodes = Array.from({ length: 51 }, (_, i) => ({
      id: `n${i}`, key: `key-${i}`, kind: "task", title: "Work", role: "worker", brief: `${i}🦀${"a".repeat(90_000)}`,
      status: "ready", blockedBy: [], createdAt: 1, updatedAt: 2,
    }))
    h.storageData.set(missionDocKey(token, base.id), { ...base, nodes })
    const { document, control } = CODENOMAD_MISSIONS_V3_RPC.methods
    const read = async (options: object) => Schema.encodeSync(document.output)(await h.callRpc("document",
      Schema.decodeUnknownSync(document.input)({ missionID: base.id, ...options })))
    const bytes = (output: unknown) => Buffer.byteLength(JSON.stringify({ output }))
    const cap = 4 * 1024 * 1024
    assert.ok(bytes(await read({})) > cap)
    const panel = await read({ panel: true })
    assert.ok(bytes(panel) < cap)
    const { key, brief } = nodes[50]!
    assert.equal(panel.mission.nodes.length, 51)
    assert.deepEqual(panel.briefs?.[50], {
      characters: brief.length, digest: createHash("sha256").update(brief, "utf16le").digest("base64url"),
    })
    const selected = await read({ panel: true, briefKey: key })
    assert.ok(bytes(selected) < cap)
    assert.equal(selected.mission.nodes[50]?.brief, brief)
    const paused = Schema.encodeSync(control.output)(await h.callRpc("control", Schema.decodeUnknownSync(control.input)({
      missionID: base.id, action: "pause", expectedRevision: base.revision, graceful: true, compact: true,
    })))
    assert.ok(bytes(paused) < cap)
    assert.equal(paused.mission?.status, "paused")
    assert.equal((await read({})).mission.nodes[50]?.brief, brief)
  } finally { await h.dispose() }
})

it("reads a single calendar independently of a multi-window project", async () => {
  const h = await createMockPluginHarness()
  try {
    const token = projectTokenFor("prj_demo", "/repo/demo")
    const base = await h.callRpc("create", { title: "Manual", objective: "Check", start: false })
    for (let i = 0; i < 70; i++) {
      const id = `msn_${i}`
      h.storageData.set(missionDocKey(token, id), {
        ...base, id, rootID: id, objective: "例".repeat(20_000),
        schedules: [{ id: "sch_1", name: "Every day", kind: "mission", enabled: true,
          trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }],
      })
    }
    const read = async (input: object) => Schema.decodeUnknownSync(InventoryOutput)(
      await h.callRpc("inventory", Schema.decodeUnknownSync(InventoryInput)({ view: "calendars", offset: 0, ...input })),
    )
    const rows = []
    let order
    do {
      const page = await read({ offset: rows.length })
      assert.equal(page.total, 70)
      order ??= page.order
      assert.equal(page.order, order)
      assert.ok(page.missions.length && Buffer.byteLength(JSON.stringify(page)) < 4 * 1024 * 1024)
      rows.push(...page.missions)
    } while (rows.length < 70)
    assert.ok(Buffer.byteLength(JSON.stringify(rows)) > 4 * 1024 * 1024)
    assert.equal((await read({ missionID: base.id })).total, 0)
    assert.deepEqual((await read({ missionID: rows.at(-1)!.id })).missions, rows.slice(-1))
  } finally { await h.dispose() }
})

it("keeps the admitted launch total, including zero, in both inventory views", async () => {
  const h = await createMockPluginHarness()
  try {
    const token = projectTokenFor("prj_demo", "/repo/demo")
    const base = await h.callRpc("create", { title: "Nightly", objective: "Check changes", start: false })
    for (const launches of [31, 0]) {
      h.storageData.set(missionDocKey(token, base.id), {
        ...base, launches,
        schedules: [{ id: "sch_1", name: "Every day", kind: "mission", enabled: true,
          trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }],
      })
      for (const view of ["summaries", "calendars"]) {
        const page = Schema.decodeUnknownSync(InventoryOutput)(await h.callRpc("inventory", { view, offset: 0 }))
        assert.equal(page.missions[0]?.launches, launches, view)
      }
    }
  } finally {
    await h.dispose()
  }
})

it("lists every Mission and its calendars without transferring the project's task and report bodies", async () => {
  const h = await createMockPluginHarness()
  try {
    const token = projectTokenFor("prj_demo", "/repo/demo")
    const base = await h.callRpc("create", { title: "Nightly", objective: "Check changes", start: false })
    const evidence = "a".repeat(90_000)
    for (let i = 0; i < 104; i++) {
      const id = `msn_${i}`
      h.storageData.set(missionDocKey(token, id), {
        ...base, id, rootID: id, createdAt: base.createdAt + i + 1,
        objective: "x".repeat(1003) + "🌍", notes: "Calendar notes",
        nodes: [{ id: "n", key: "t", kind: "task", title: "Work", role: "worker", brief: evidence,
          status: "running", sessionID: "worker", blockedBy: [], createdAt: 1, updatedAt: 2 }],
        reports: [{ id: "r", nodeKey: "t", sessionID: "worker", outcome: "progress",
          summary: "Running", evidence: [evidence], next: [], createdAt: 2 }],
        schedules: i === 0 ? [{ id: "sch_1", name: "Every day", kind: "mission", enabled: true,
          trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }] : [],
      })
    }
    const read = async (view: string, offset: number) => {
      const result = await h.callRpc("inventory", { view, offset })
      assert.ok(Buffer.byteLength(JSON.stringify(result)) < 4 * 1024 * 1024)
      return Schema.decodeUnknownSync(InventoryOutput)(result)
    }
    const first = await read("summaries", 0)
    assert.equal(first.total, 105)
    assert.equal(first.missions[0]?.id, "msn_103")
    assert.equal(first.missions[0]?.actorCount, 2)
    assert.equal(first.missions[0]?.taskCount, 1)
    assert.equal(first.missions[0]?.objective, "x".repeat(1003))
    const ids = new Set(first.missions.map(d => d.id))
    for (const offset of [50, 100]) {
      const page = await read("summaries", offset)
      assert.equal(page.order, first.order)
      for (const d of page.missions) ids.add(d.id)
    }
    assert.equal(ids.size, first.total)
    const calendars = await read("calendars", 0)
    assert.equal(calendars.total, 1)
    assert.equal(calendars.missions[0]?.notes, "Calendar notes")
    assert.equal(calendars.missions[0]?.schedules[0]?.id, "sch_1")
    assert.equal((await h.callRpc("document", { missionID: "msn_0" })).mission.nodes[0].brief, evidence)
  } finally {
    await h.dispose()
  }
})

it("keeps bounded normalized failure summaries only for failed runs in calendar inventory", async () => {
  const h = await createMockPluginHarness()
  try {
    const token = projectTokenFor("prj_demo", "/repo/demo")
    const base = await h.callRpc("create", { title: "Nightly", objective: "Check changes", start: false })
    const exact240 = "a".repeat(240)
    const runs = [
      { id: "run_short", trigger: "schedule" as const, scheduleID: "sch_1", status: "failed" as const,
        startedAt: 1, endedAt: 2, summary: "Quota exhausted" },
      { id: "run_normalized", trigger: "schedule" as const, scheduleID: "sch_1", status: "failed" as const,
        startedAt: 3, endedAt: 4, summary: " \t\x00Build\r\nfailed:\u00A0exit\x1F\u0085code\u30001\x7F " },
      { id: "run_exact_240", trigger: "schedule" as const, scheduleID: "sch_1", status: "failed" as const,
        startedAt: 5, endedAt: 6, summary: exact240 },
      { id: "run_long_astral", trigger: "schedule" as const, scheduleID: "sch_1", status: "failed" as const,
        startedAt: 7, endedAt: 8, summary: "🚀".repeat(245) },
      { id: "run_space_boundary", trigger: "schedule" as const, scheduleID: "sch_1", status: "failed" as const,
        startedAt: 9, endedAt: 10, summary: `${exact240} overflow` },
      { id: "run_blank", trigger: "schedule" as const, scheduleID: "sch_1", status: "failed" as const,
        startedAt: 11, endedAt: 12, summary: " \t\r\n\x00\x1F\u0085\u3000 " },
      { id: "run_no_summary", trigger: "schedule" as const, scheduleID: "sch_1", status: "failed" as const,
        startedAt: 13, endedAt: 14 },
      { id: "run_completed", trigger: "schedule" as const, scheduleID: "sch_1", status: "completed" as const,
        startedAt: 15, endedAt: 16, summary: "All checks passed" },
      { id: "run_stopped", trigger: "schedule" as const, scheduleID: "sch_1", status: "stopped" as const,
        startedAt: 17, endedAt: 18, summary: "Stopped by operator" },
      { id: "run_skipped", trigger: "schedule" as const, scheduleID: "sch_1", status: "skipped" as const,
        startedAt: 19, endedAt: 20, summary: "Previous pass still active" },
      { id: "run_running", trigger: "schedule" as const, scheduleID: "sch_1", status: "running" as const,
        startedAt: 21, summary: "Working on task" },
    ]
    h.storageData.set(missionDocKey(token, base.id), {
      ...base,
      runs,
      schedules: [{ id: "sch_1", name: "Every day", kind: "mission", enabled: true,
        trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" } }],
    })

    const rawCalendars = await h.callRpc(
      "inventory",
      Schema.decodeUnknownSync(InventoryInput)({ view: "calendars", offset: 0 }),
    )
    const calendars = Schema.decodeUnknownSync(InventoryOutput)(rawCalendars)
    Schema.encodeSync(InventoryOutput)(calendars)
    assert.equal(calendars.missions[0]?.id, base.id)
    const rawCalRuns = new Map(
      (rawCalendars.missions[0].runs as Array<Record<string, unknown>>).map(run => [String(run.id), run] as const),
    )
    const calRuns = new Map(calendars.missions[0]!.runs.map(run => [run.id, run]))

    assert.equal(calRuns.get("run_short")?.summary, "Quota exhausted")
    assert.equal(calRuns.get("run_normalized")?.summary, "Build failed: exit code 1")
    assert.equal(calRuns.get("run_exact_240")?.summary, exact240)
    assert.equal(calRuns.get("run_long_astral")?.summary, "🚀".repeat(240) + "…")
    assert.equal(Array.from(calRuns.get("run_long_astral")!.summary!).length, 241)
    assert.equal(calRuns.get("run_space_boundary")?.summary, `${exact240}…`)
    assert.equal(Array.from(calRuns.get("run_space_boundary")!.summary!).length, 241)

    for (const id of ["run_blank", "run_no_summary", "run_completed", "run_stopped", "run_skipped", "run_running"]) {
      assert.equal("summary" in rawCalRuns.get(id)!, false, `raw calendars ${id}`)
      assert.equal("summary" in calRuns.get(id)!, false, `decoded calendars ${id}`)
    }

    const rawSummaries = await h.callRpc(
      "inventory",
      Schema.decodeUnknownSync(InventoryInput)({ view: "summaries", offset: 0 }),
    )
    const summaries = Schema.decodeUnknownSync(InventoryOutput)(rawSummaries)
    Schema.encodeSync(InventoryOutput)(summaries)
    assert.equal(summaries.missions[0]?.id, base.id)
    for (const run of rawSummaries.missions[0].runs as Array<Record<string, unknown>>) {
      assert.equal("summary" in run, false, `raw summaries ${String(run.id)}`)
    }
    for (const run of summaries.missions[0]!.runs) {
      assert.equal("summary" in run, false, `decoded summaries ${run.id}`)
    }
  } finally {
    await h.dispose()
  }
})
