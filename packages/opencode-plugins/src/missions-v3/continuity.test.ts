import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { Automation } from "@opencode/schema/automation"
import { ProjectID } from "@opencode/schema/project-id"
import { Session } from "@opencode/schema/session"
import { Effect, type Schema } from "effect"
import { evaluateConditions, type EventEvaluatorDeps } from "./events"
import { migrateLegacyMissionsV2ToV3 } from "./migrate"
import { MISSION_GOAL_RESTART_REASON } from "./runtime"
import {
  MISSION_MAX_NODES, MISSION_MAX_RUNS, missionMigratedKey, stableToken, type MissionDocV3,
} from "./schema"
import type { MockHarness } from "./test-harness"
import { daily, directory, docKey, fixture, id, input, project, sid, storage, token } from "./test-continuity"

describe("continuity between launches", () => {
  it("does not acknowledge an active schedule when the native service refused its creation", async () => {
    const { h, store } = await fixture()
    try {
      let attempts = 0
      const create = h.ctx.experimental.automation.create
      Object.assign(h.ctx.experimental.automation, {
        create: () => { attempts++; return Effect.fail(new Error("creation refused")) },
      })
      const doc: MissionDocV3 = await h.callRpc("create", input)
      assert.ok(attempts > 0)
      assert.equal(h.automations.size, 0)
      assert.equal(doc.status, "paused")
      assert.equal((await store.get(doc.id))?.schedules[0]?.lastOutcome, "failed")
      Object.assign(h.ctx.experimental.automation, { create })
      const { mission } = await h.callRpc("control", { missionID: doc.id, action: "resume" })
      assert.equal(mission.status, "idle")
      assert.deepEqual([...h.automations.keys()], [mission.schedules[0].automationID])
    } finally { await h.dispose() }
  })

  it("does not submit a consumed one-time trigger again when a sibling recurring rule resumes", async () => {
    const due = Date.UTC(2026, 11, 24, 9, 30)
    let now = due - 600_000
    const { h, tick, finish, restart } = await fixture({ now: () => now })
    try {
      // OpenCode's relative `at` is measured from creation, so registering it again sets a new future date.
      const once = { ...daily, id: "sch_once", name: "Once", trigger: { type: "at", at: "in 10 minutes", tz: "UTC" } }
      const m: MissionDocV3 = await h.callRpc("create", { ...input, schedules: [once, daily] })
      now = due
      assert.equal((await tick(m, once.id)).outcome, "fired")
      await finish(m)
      now += 60_000
      await h.callRpc("control", { missionID: m.id, action: "pause" })
      const created: string[] = []
      const api = h.ctx.experimental.automation, create = api.create
      Object.assign(api, { create: (args: Parameters<typeof create>[0]) => {
        created.push(args.trigger.type)
        return create(args)
      } })
      await h.callRpc("control", { missionID: m.id, action: "resume" })
      await restart()
      assert.deepEqual(created, ["cron"])
      assert.equal(h.automations.size, 1)
      await h.callRpc("update", {
        missionID: m.id, schedules: [{ ...once, trigger: { ...once.trigger, at: "in 20 minutes" } }, daily],
      })
      assert.deepEqual(created, ["cron", "at"])
    } finally { await h.dispose() }
  })

  it("keeps the most recent 30 runs in order after the 31st launch and restart", async () => {
    const { h, tick, finish, restart, store } = await fixture()
    try {
      const m: MissionDocV3 = await h.callRpc("create", input)
      const admitted: string[] = []
      for (let i = 0; i <= MISSION_MAX_RUNS; i++) {
        const run = await tick(m)
        assert.equal(run.outcome, "fired")
        admitted.push(run.runID)
        await finish(m)
      }
      await restart()
      assert.equal(new Set(admitted).size, MISSION_MAX_RUNS + 1)
      assert.deepEqual((await store.get(m.id))?.runs.map(r => r.id), admitted.slice(1))
    } finally { await h.dispose() }
  })

  it("lets a new passage declare the same task after its predecessor completed", async () => {
    const { h, tick, finish, store } = await fixture()
    try {
      const m: MissionDocV3 = await h.callRpc("create", input)
      const scan = (sessionID: string) => h.callTool("mission_task", { action: "create", key: "scan", sessionID }, m.sessionID!)
      const first = await tick(m)
      const previous = (await scan("ses_old")).mission.nodes[0]
      const { report } = await h.callTool("mission_report", {
        taskKey: "scan", outcome: "completed", summary: "Previous result", evidence: ["log"], artifact: { count: 1 },
      }, "ses_old")
      await finish(m)
      assert.equal((await store.get(m.id))?.reports[0]?.nodeKey, "scan")
      assert.equal((await tick(m)).outcome, "fired")
      const plan: MissionDocV3 = (await scan("ses_new")).mission
      assert.notEqual(plan.nodes[0]?.id, previous.id)
      assert.deepEqual([plan.nodes[0]?.status, plan.nodes[0]?.summary], ["ready", undefined])
      assert.deepEqual([plan.runs[0]?.id, plan.runs[0]?.summary], [first.runID, "Done"])
      assert.deepEqual(plan.reports[0], { ...report, nodeKey: `${previous.id}:scan` })
      await assert.rejects(h.callTool("mission_report", { outcome: "failed", summary: "Late" }, "ses_old"))
      await h.callTool("mission_report", { outcome: "completed", summary: "New result" }, "ses_new")
      const current = await store.get(m.id)
      assert.deepEqual(current?.reports.filter(r => r.nodeKey === "scan").map(r => r.summary), ["New result"])
    } finally { await h.dispose() }
  })

  it("preserves children, open tasks and their prerequisites when retiring a previous plan", async () => {
    const { h, tick, finish, store } = await fixture()
    try {
      const m: MissionDocV3 = await h.callRpc("create", input)
      await tick(m)
      const task = (key: string, status: string, blockedBy: string[] = []) =>
        h.callTool("mission_task", { action: "create", key, status, blockedBy }, m.sessionID!)
      await task("base", "completed")
      await task("build", "completed", ["base"])
      await task("live", "running", ["build"])
      await task("old", "cancelled")
      const child = await h.callRpc("create", { title: "Child", objective: "Check", parentID: m.id })
      await finish(m)
      const before = await store.get(m.id)
      assert.equal((await tick(m)).outcome, "fired")
      const after = await store.get(m.id)
      assert.deepEqual(after?.nodes, before?.nodes.filter(n => n.key !== "old"))
      assert.equal((await store.get(child.id))?.parentID, m.id)
    } finally { await h.dispose() }
  })

  it("keeps capacity for new work after a previous launch filled its plan", async () => {
    const { h, tick, finish } = await fixture()
    try {
      const m: MissionDocV3 = await h.callRpc("create", input)
      await tick(m)
      for (let i = 1; i <= MISSION_MAX_NODES; i++) {
        await h.callTool("mission_task", { action: "create", key: `done_${i}`, status: "completed" }, m.sessionID!)
      }
      await finish(m)
      assert.equal((await tick(m)).outcome, "fired")
      const result = await h.callTool("mission_task", { action: "create", key: "new_work" }, m.sessionID!)
      assert.ok(result.assignment)
    } finally { await h.dispose() }
  })

  it("ends the running parent link when a child completes at idle without a final report", async () => {
    const { h, tick, store } = await fixture()
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Follow" })
      const child: MissionDocV3 = await h.callRpc("create", { ...input, parentID: parent.id })
      await tick(child)
      await h.callTool("mission_report", { outcome: "progress", summary: "Working" }, child.sessionID!)
      const link = async () => (await store.get(parent.id))?.nodes[0]?.status
      assert.equal(await link(), "running")
      h.goals.set(child.sessionID!, { ...h.goals.get(child.sessionID!)!, status: "complete" })
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: child.sessionID!, background: [] }))
      const ended = await store.get(child.id)
      assert.deepEqual([ended?.status, ended?.runs.at(-1)?.status], ["idle", "completed"])
      assert.equal(await link(), "completed")
    } finally { await h.dispose() }
  })

  it("recovers a restart-paused pass after a transient refusal to resume", async () => {
    let refused = false
    const { h, tick, restart, store } = await fixture({ failGoalCommand: () => refused })
    try {
      const m: MissionDocV3 = await h.callRpc("create", input)
      await tick(m)
      h.goals.set(m.sessionID!, { ...h.goals.get(m.sessionID!)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON })
      refused = true
      await restart()
      assert.equal((await store.get(m.id))?.goal?.restartResumes, 0)
      refused = false
      assert.equal((await tick(m)).outcome, "skipped")
      const doc = await store.get(m.id)
      assert.equal(h.goals.get(m.sessionID!)?.status, "active")
      assert.equal(doc?.goal?.restartResumes, 1)
      assert.equal(doc?.runs.length, 1)
      assert.equal(h.commands.filter(c => c.text === "resume").length, 1)
    } finally { await h.dispose() }
  })

  it("does not consume an event or run a command when unloaded during observation", async () => {
    let reading!: () => void, release!: () => void
    const started = new Promise<void>(resolve => { reading = resolve })
    const resume = new Promise<void>(resolve => { release = resolve })
    let first = true, calls = 0
    const { h, store, tick } = await fixture({
      runGit: async () => {
        if (first) { first = false; return "a".repeat(40) }
        reading()
        await resume
        return "b".repeat(40)
      },
      runShell: async () => { calls++; return { exitCode: 0, output: "done" } },
    })
    try {
      const m: MissionDocV3 = await h.callRpc("create", {
        ...input, schedules: [{ ...daily, kind: "shell", command: "fake", conditions: [{ kind: "branch-commits", ref: "refs/heads/main" }] }],
      })
      assert.equal((await tick(m)).outcome, "waiting")
      const pending = tick(m).catch(() => undefined)
      await started
      await h.dispose()
      release()
      await pending
      const after = await store.get(m.id)
      assert.deepEqual([calls, after?.runs.length, after?.schedules[0]?.checkpoints?.[0]?.fingerprint], [0, 0, "a".repeat(40)])
    } finally { release(); await h.dispose() }
  })
})

describe("continuity from v2 documents and calendar slots", () => {
  const legacy = { title: "Check", objective: "Check", template: "custom" }
  const cron = { kind: "cron", expression: "0 9 * * *", zone: "UTC" }
  const now = Date.UTC(2026, 11, 24, 9)
  const saved = { id, version: 1, projectID: project, projectCanonical: directory, state: "running", firstPlayedAt: now - 60_000 }

  it("reconciles an active recurring document without an existing coordinator", async () => {
    const data = new Map<string, Schema.Json>()
    data.set(docKey, { ...saved, configuration: { ...legacy, launch: { when: [cron] } } })
    const { h, store, restart } = await fixture({ storageData: data })
    try {
      await restart()
      const m = await store.get(id)
      assert.equal(m?.status, "idle")
      assert.ok(m.schedules[0]?.enabled)
      assert.ok(m.sessionID && h.automations.get(m.schedules[0].automationID!)?.sessionID === m.sessionID,
        "enabled schedule has no coordinator-bound Automation")
    } finally { await h.dispose() }
  })

  const ends = { at: null, maxLaunches: null, afterMs: null }
  const barriers: [string, Schema.Json, Record<string, Schema.Json>][] = [
    ["unresolved outcome", { when: [cron] }, {
      blocked: "ended-without-report", launchedCount: 1, settledCount: 1,
      history: [{ id: "psg_old", createdAt: now - 50_000, admittedAt: now - 49_000, settledAt: now - 40_000, outcome: "ended-without-report" }],
    }],
    ["passed end date", { timing: cron, condition: null, ends: { ...ends, at: now - 1 } }, { slotEndsAt: now - 1 }],
    ["exhausted budget", { timing: cron, condition: null, ends: { ...ends, maxLaunches: 2 } }, { launchedCount: 2 }],
    ["future one-time delay", { timing: { kind: "in", delayMs: 120_000 }, condition: null, ends }, { oneShotAt: now + 90_000 }],
  ]
  for (const [label, policy, fields] of barriers) {
    it(`does not launch early or past a barrier on restart: ${label}`, async () => {
      const data = new Map<string, Schema.Json>()
      data.set(docKey, { ...saved, ...fields, configuration: { ...legacy, coordinatorSessionID: sid, launch: policy } })
      const { h, restart, store } = await fixture({ storageData: data, now: () => now })
      try {
        h.sessions.set(sid, { id: sid, title: "Saved", projectID: project })
        await restart()
        const doc = await store.get(id)
        assert.ok(doc)
        if (typeof fields.oneShotAt === "number") {
          const rule = doc.schedules[0]
          assert.ok(rule?.trigger.type === "at" && rule.automationID)
          assert.equal(Date.parse(rule.trigger.at), fields.oneShotAt)
          assert.deepEqual(h.automations.get(rule.automationID)?.trigger, rule.trigger)
        } else {
          assert.equal(h.automations.size, 0)
        }
        assert.deepEqual({
          commands: h.commands.length, active: doc.runs.filter(r => r.status === "running").map(r => r.trigger),
        }, { commands: 0, active: [] })
      } finally { await h.dispose() }
    })
  }

  it("preserves the instant of an unconsumed v2 numeric date", async () => {
    const data = new Map<string, Schema.Json>()
    const at = now + 600_000
    const launch = { timing: { kind: "at", at, zone: "Europe/Paris" }, condition: null, ends }
    data.set(docKey, { ...saved, oneShotAt: at, configuration: { ...legacy, coordinatorSessionID: sid, launch } })
    const { h, restart, store } = await fixture({ storageData: data, now: () => now })
    try {
      h.sessions.set(sid, { id: sid, title: "Saved", projectID: project })
      await restart()
      const doc = await store.get(id)
      assert.equal(doc?.status, "idle")
      assert.equal(h.commands.length, 0)
      const trigger = doc.schedules[0]?.trigger
      assert.ok(trigger?.type === "at")
      assert.equal(Date.parse(trigger.at), at)
    } finally { await h.dispose() }
  })

  // v2 kept the current launch separately and only moved it into history on the next launch.
  const condition = { directory, kind: "branch-commits", ref: "refs/heads/main" }
  async function importCalendar(h: MockHarness, source = condition) {
    h.storageData.delete(missionMigratedKey(token))
    h.storageData.set(`codenomad-missions/calendar-v1/${token}/cal_saved`, {
      version: 1, coordinatorSessionID: sid, launches: 2,
      launched: { automationID: "aut_saved", run: 2, at: now - 100, missionID: id, outcome: "failed" },
      history: [{ at: now - 500, missionID: "msn_before", outcome: "completed" }],
      checkpoints: [{
        key: stableToken(JSON.stringify(source), 64), kind: condition.kind,
        placementDigest: "c".repeat(64), value: { oid: "a".repeat(40) },
      }],
    })
    await migrateLegacyMissionsV2ToV3(storage(h), project, directory, () => now, async () => [{
      id: Automation.ID.make("aut_saved"), projectID: ProjectID.make(project), directory,
      sessionID: Session.ID.make(`ses_cn_schedule_calendar_${token}`),
      name: legacy.title, status: "active", tz: "UTC", trigger: { type: "cron", cron: cron.expression },
      action: {
        type: "code", code: "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }",
        args: { ...legacy, calendar: "cal_saved", when: [condition] },
      },
    }])
    h.sessions.set(sid, { id: sid, title: legacy.title, projectID: project })
  }

  it("retains the latest settled launch in addition to the earlier history", async () => {
    const { h, store, restart } = await fixture()
    try {
      await importCalendar(h)
      await restart()
      const doc = await store.get(id)
      assert.equal(doc?.status, "idle")
      assert.deepEqual(doc.runs.map(r => [r.startedAt, r.status]), [[now - 500, "completed"], [now - 100, "failed"]])
    } finally { await h.dispose() }
  })

  it("does not silently consume a branch change across migration as a new baseline", async () => {
    const { h, store, restart, tick } = await fixture({ runGit: async () => "b".repeat(40) })
    try {
      await importCalendar(h)
      await restart()
      const doc = await store.get(id)
      assert.ok(doc)
      assert.equal(doc.schedules[0]?.checkpoints?.[0]?.fingerprint, "a".repeat(40))
      assert.equal((await tick(doc, "cal:cal_saved")).outcome, "fired")
      assert.equal((await store.get(id))?.schedules[0]?.checkpoints?.[0]?.fingerprint, "b".repeat(40))
    } finally { await h.dispose() }
  })

  it("does not transfer a different checkout's checkpoint for the same ref", async () => {
    const { h, store, restart, tick } = await fixture({ runGit: async () => "b".repeat(40) })
    try {
      await importCalendar(h, { ...condition, directory: "/repo/other" })
      await restart()
      const doc = await store.get(id)
      assert.ok(doc)
      assert.equal((await tick(doc, "cal:cal_saved")).outcome, "waiting")
    } finally { await h.dispose() }
  })
})

describe("forge coverage", () => {
  it("includes GitLab releases, issues and merge requests in all, without replay", async () => {
    const source = { provider: "gitlab", host: "gitlab.com", repository: "org/repo", kind: "repository-activity" } as const
    const feeds = new Map<string, unknown[]>()
    const deps: EventEvaluatorDeps = { forge: { openRepository: async () => ({
      status: "ok", repository: { ...source, path: source.repository, webUrl: "https://gitlab.com/org/repo", access: "cli" },
      transport: { access: "cli", request: async endpoint => ({
        status: 200, headers: new Map(),
        body: JSON.stringify(feeds.get(endpoint.split("?")[0]!) ?? []),
      }) },
    }) } }
    for (const activity of ["releases", "all"] as const) {
      feeds.clear()
      const rules = [{ ...source, activity }]
      let result = await evaluateConditions(rules, directory, [], deps)
      assert.equal(result.status, "unchanged")
      for (const feed of ["releases", "issues", "merge_requests"]) {
        const id = feed === "releases" ? { tag_name: "v1" } : { iid: 1 }
        feeds.set(`projects/org%2Frepo/${feed}`, [{ ...id, created_at: "2026-01-01T10:00:00Z" }])
        result = await evaluateConditions(rules, directory, result.checkpoints, deps)
        assert.equal(result.status, activity === "all" || feed === "releases" ? "changed" : "unchanged", `${activity}: ${feed}`)
        assert.equal((await evaluateConditions(rules, directory, result.checkpoints, deps)).status, "unchanged")
      }
    }
  })

  it("finds the matching new PR behind 25 newer PRs by another author", async () => {
    const rules = [{ kind: "github-pull-request", repository: "org/repo", author: "alice" }] as const
    let rows: { number: number; user: { login: string }; created_at: string; updated_at: string }[] = []
    const pages: number[] = []
    const deps: EventEvaluatorDeps = { githubTransport: () => ({
      access: "cli",
      request: async endpoint => {
        assert.ok(endpoint.startsWith("repos/org/repo/pulls?"))
        const query = new URL(endpoint, "https://example.invalid").searchParams
        const size = Number(query.get("per_page") ?? 30), page = Number(query.get("page") ?? 1), start = (page - 1) * size
        pages.push(page)
        const headers = new Map([["date", rows.length ? "2026-01-01T11:00:00Z" : "2026-01-01T10:00:00Z"]])
        if (rows.length > start + size) headers.set("link", `<https://example.invalid/?page=${page + 1}>; rel="next"`)
        return { status: 200, headers, body: JSON.stringify(rows.slice(start, start + size)) }
      },
    }) }
    const first = await evaluateConditions(rules, directory, [], deps)
    assert.equal(first.status, "unchanged")
    rows = Array.from({ length: 26 }, (_, i) => {
      const at = new Date(Date.UTC(2026, 0, 1, 10, 26 - i)).toISOString()
      return { number: 26 - i, user: { login: i === 25 ? "alice" : "bob" }, created_at: at, updated_at: at }
    })
    const second = await evaluateConditions(rules, directory, first.checkpoints, deps)
    assert.equal(second.status, "changed")
    assert.deepEqual(pages, [1, 1, 2])
    assert.equal((await evaluateConditions(rules, directory, second.checkpoints, deps)).status, "unchanged")

    pages.length = 0
    rows = Array.from({ length: 101 }, (_, i) => ({ ...rows[0]!, number: 127 - i }))
    const incomplete = await evaluateConditions(rules, directory, second.checkpoints, deps)
    assert.deepEqual(pages, [1, 2, 3, 4])
    assert.equal(incomplete.status, "unread")
    assert.deepEqual(incomplete.checkpoints, second.checkpoints)

    const busy = await evaluateConditions(rules, directory, [], deps)
    assert.equal(busy.status, "unchanged")
    rows.unshift({ ...rows[0]!, number: 128, user: { login: "alice" } })
    assert.equal((await evaluateConditions(rules, directory, busy.checkpoints, deps)).status, "changed")
  })
})
