import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { Automation } from "@opencode/schema/automation"
import { ProjectID } from "@opencode/schema/project-id"
import { Session } from "@opencode/schema/session"
import { Effect, type Schema } from "effect"
import { migrateLegacyMissionsV2ToV3, recoverGlobalProjectMissions } from "./migrate"
import { assertProfilesFit } from "./runtime-helpers"
import { MissionRuntimeV3 } from "./runtime"
import { MISSION_MAX_NODES, MISSION_MAX_REPORTS, MISSION_V3_VERSION, missionMigratedKey, projectTokenFor, stableToken, type MissionDocV3 } from "./schema"
import { MissionStoreV3, type MissionStorageAdapter } from "./store"
import { createMockPluginHarness } from "./test-harness"

/** Earlier converters wrote no repair marker. */
function forgetRepair(storage: { data: Map<string, Schema.Json> }) {
  for (const key of [...storage.data.keys()]) if (key.endsWith("_repaired_v2")) storage.data.delete(key)
}

function createMemoryStorage(): MissionStorageAdapter & { data: Map<string, Schema.Json> } {
  const data = new Map<string, Schema.Json>()
  return {
    data,
    async get(key) {
      return data.get(key)
    },
    async set(key, value) {
      data.set(key, JSON.parse(JSON.stringify(value)) as Schema.Json)
    },
    async remove(key) {
      data.delete(key)
    },
    async scan({ prefix, after, limit = 100 }) {
      const keys = [...data.keys()].filter(k => k.startsWith(prefix) && (!after || k > after)).sort()
      const slice = keys.slice(0, limit)
      const entries = slice.map(key => ({ key, value: data.get(key)! }))
      const next = keys.length > limit ? slice.at(-1) : undefined
      return { entries, ...(next ? { next } : {}) }
    },
  }
}

describe("migrateLegacyMissionsV2ToV3 (anonymized codenomad-career fixture)", () => {
  it("migrates 1 master + 10 scheduled children, skips 54 tombstones, fixes running/finished drift, deduplicates leaked Source Registry Manager, preserves legacy keys, and short-circuits on rerun", async () => {
    const projectID = "prj_career_anon"
    const projectCanonical = "/workspace/codenomad-career"
    const token = projectTokenFor(projectID, projectCanonical)
    const storage = createMemoryStorage()
    const baseTime = 1_760_000_000_000

    const docsPrefix = `codenomad-missions/documents-v1/project/${token}`
    const journalPrefix = `codenomad-missions/v2/${token}`
    const calendarPrefix = `codenomad-missions/calendar-v1/${token}`
    const goalPrefix = `codenomad-missions/coordinator-goal-v1/${token}`

    // 1. Master Mission with coordinatorGoal=true + coordinator-goal-v1 record
    const masterID = "msn_career_master"
    await storage.set(`${docsPrefix}/missions/${masterID}`, {
      version: 1,
      id: masterID,
      projectID,
      projectCanonical,
      revision: 12,
      createdAt: baseTime,
      state: "running",
      configuration: {
        title: "Career Search Master",
        objective: "Coordinate weekly job discovery, scoring, and outreach pipelines.",
        template: "wayfinder",
        coordinatorGoal: true,
        launch: { when: [] },
      },
      oneTime: { coordinatorSessionID: "ses_career_master" },
      history: [],
    })
    await storage.set(`${journalPrefix}/${masterID}/evt_001`, {
      version: 1,
      id: "evt_001",
      missionID: masterID,
      projectID,
      type: "mission.created",
      createdAt: baseTime,
      projectCanonical,
      title: "Career Search Master",
      objective: "Coordinate weekly job discovery, scoring, and outreach pipelines.",
      template: "wayfinder",
      coordinatorGoal: true,
      coordinator: { sessionID: "ses_career_master", title: "Career Search Master", location: { directory: projectCanonical } },
    })
    await storage.set(`${goalPrefix}/${masterID}`, {
      version: 1,
      missionID: masterID,
      sessionID: "ses_career_master",
      goalID: "goal_master_live",
      restartResumes: 1,
      lastResumedBoot: "boot_prev",
      updatedAt: baseTime + 5000,
    })

    // 2. 10 scheduled child Missions prepared by master
    const childTitles = [
      "Source Registry Manager",
      "Daily Board Scraper",
      "Role Fit Scorer",
      "Resume Tailor",
      "Company Signal Watcher",
      "Recruiter Follow-up",
      "Portfolio Metrics Sync",
      "Interview Prep Digest",
      "Salary Benchmark Pulse",
      "Weekly Executive Summary",
    ]

    for (let i = 0; i < childTitles.length; i++) {
      const childID = `msn_child_${String(i + 1).padStart(2, "0")}`
      const sessionID = i === 0 ? "ses_source_registry" : `ses_child_${String(i + 1).padStart(2, "0")}`
      const isDrifted = i === 1

      await storage.set(`${docsPrefix}/missions/${childID}`, {
        version: 1,
        id: childID,
        projectID,
        projectCanonical,
        revision: 4 + i,
        createdAt: baseTime + (i + 1) * 1000,
        state: "running",
        configuration: {
          title: childTitles[i]!,
          objective: `Run scheduled workflow: ${childTitles[i]!}`,
          template: "delivery",
          coordinatorSessionID: sessionID,
          launch: { timing: { kind: "immediate" } },
        },
        history: [{ id: `psg_${i}_1`, createdAt: baseTime + 10_000, settledAt: baseTime + 20_000, outcome: "completed" }],
      })

      await storage.set(`${journalPrefix}/${childID}/evt_001`, {
        version: 1,
        id: "evt_001",
        missionID: childID,
        projectID,
        type: "mission.created",
        createdAt: baseTime + (i + 1) * 1000,
        projectCanonical,
        title: childTitles[i]!,
        objective: `Run scheduled workflow: ${childTitles[i]!}`,
        template: "delivery",
        coordinator: { sessionID, title: childTitles[i]!, location: { directory: projectCanonical } },
        preparedBy: { missionID: masterID, coordinatorSessionID: "ses_career_master" },
      })

      if (isDrifted) {
        await storage.set(`${journalPrefix}/${childID}/evt_002`, {
          version: 1,
          id: "evt_002",
          missionID: childID,
          projectID,
          type: "mission.finished",
          createdAt: baseTime + 30_000,
          outcome: "completed",
          summary: "Scraped 42 new roles cleanly.",
        })
      }

      if (i < 8) await storage.set(`${calendarPrefix}/cal_${i + 1}`, {
        version: 1,
        launched: { automationID: `aut_${i + 1}`, run: 2, missionID: childID, at: baseTime + 20_000, outcome: "completed" },
        coordinatorSessionID: sessionID,
        history: [{ at: baseTime + 20_000, outcome: "completed", missionID: childID }],
        launches: 2,
      })
    }

    // 3. One-time Mission with documents-v1 `running` drifted vs journal `mission.finished`
    const driftedOneTimeID = "msn_drifted_onetime"
    await storage.set(`${docsPrefix}/missions/${driftedOneTimeID}`, {
      version: 1,
      id: driftedOneTimeID,
      projectID,
      projectCanonical,
      revision: 3,
      createdAt: baseTime + 50_000,
      state: "running",
      configuration: { title: "One-time Audit", objective: "Audit initial CV archive", template: "custom", launch: { when: [] } },
      oneTime: { coordinatorSessionID: "ses_audit_once" },
      history: [],
    })
    await storage.set(`${journalPrefix}/${driftedOneTimeID}/evt_001`, {
      version: 1,
      id: "evt_001",
      missionID: driftedOneTimeID,
      projectID,
      type: "mission.created",
      createdAt: baseTime + 50_000,
      projectCanonical,
      title: "One-time Audit",
      objective: "Audit initial CV archive",
      template: "custom",
      coordinator: { sessionID: "ses_audit_once", title: "One-time Audit", location: { directory: projectCanonical } },
    })
    await storage.set(`${journalPrefix}/${driftedOneTimeID}/evt_002`, {
      version: 1,
      id: "evt_002",
      missionID: driftedOneTimeID,
      projectID,
      type: "mission.finished",
      createdAt: baseTime + 55_000,
      outcome: "completed",
      summary: "Archive audit complete with zero missing CVs.",
    })

    // 4. Leaked duplicate "Source Registry Manager" sharing the same coordinatorSessionID
    const leakedDupID = "msn_leaked_source_registry_dup"
    await storage.set(`${journalPrefix}/${leakedDupID}/evt_001`, {
      version: 1,
      id: "evt_001",
      missionID: leakedDupID,
      projectID,
      type: "mission.created",
      createdAt: baseTime + 500,
      projectCanonical,
      title: "Source Registry Manager",
      objective: "Leaked duplicate copy without schedule",
      template: "delivery",
      coordinator: { sessionID: "ses_source_registry", title: "Source Registry Manager", location: { directory: projectCanonical } },
    })

    // 5. 54 deletion tombstones (30 registry + 14 document tombstones + 10 journal mission.deleted)
    const registryTombstones = Array.from({ length: 30 }, (_, idx) => ({
      id: `msn_dead_reg_${idx + 1}`,
      requestID: `req_${idx + 1}`,
      deletedAt: baseTime + 60_000 + idx,
    }))
    await storage.set(`${docsPrefix}/tombstones`, { version: 1, revision: 30, entries: registryTombstones })
    await storage.set(`${journalPrefix}/msn_dead_reg_1/evt_001`, {
      version: 1,
      id: "evt_001",
      missionID: "msn_dead_reg_1",
      projectID,
      type: "mission.created",
      createdAt: baseTime,
      projectCanonical,
      title: "Should Never Migrate",
      objective: "Deleted in registry",
      template: "custom",
      coordinator: { sessionID: "ses_dead_1", title: "Dead", location: { directory: projectCanonical } },
    })

    for (let i = 0; i < 14; i++) {
      const deadID = `msn_dead_doc_${i + 1}`
      await storage.set(`${docsPrefix}/missions/${deadID}`, {
        version: 1,
        id: deadID,
        projectID,
        projectCanonical,
        revision: 2,
        deletedAt: baseTime + 70_000 + i,
      })
    }

    for (let i = 0; i < 10; i++) {
      const deadID = `msn_dead_jrn_${i + 1}`
      await storage.set(`${journalPrefix}/${deadID}/evt_001`, {
        version: 1,
        id: "evt_001",
        missionID: deadID,
        projectID,
        type: "mission.created",
        createdAt: baseTime + 100,
        projectCanonical,
        title: `Dead Journal ${i}`,
        objective: "Deleted in journal",
        template: "custom",
        coordinator: { sessionID: `ses_dead_jrn_${i}`, title: "Dead", location: { directory: projectCanonical } },
      })
      await storage.set(`${journalPrefix}/${deadID}/evt_002`, {
        version: 1,
        id: "evt_002",
        missionID: deadID,
        projectID,
        type: "mission.deleted",
        createdAt: baseTime + 200,
      })
    }

    const legacySnapshotBefore = new Map(storage.data)

    const automations = childTitles.map((title, i) => ({
      id: Automation.ID.make(`aut_${i + 1}`),
      projectID: ProjectID.make(projectID),
      directory: projectCanonical,
      sessionID: Session.ID.make(`ses_cn_schedule_calendar_${token}`),
      name: title,
      status: i === 9 ? "paused" as const : "active" as const,
      tz: "Europe/Paris",
      trigger: { type: "cron" as const, cron: `0 ${7 + i} * * 1-5` },
      action: {
        type: "code" as const,
        code: "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }",
        args: {
          calendar: `cal_${i + 1}`, title,
          prepared: i < 8 ? `msn_previous_${i}` : `msn_child_${String(i + 1).padStart(2, "0")}`,
        },
      },
    }))
    const report = await migrateLegacyMissionsV2ToV3(
      storage, projectID, projectCanonical, () => baseTime + 100_000, async () => automations,
    )
    assert.equal(report.skipped, false)
    assert.equal(report.migrated, 12)
    assert.equal(report.skippedTombstones, 54)
    assert.equal(report.deduplicated, 1)

    const store = new MissionStoreV3(storage, projectID, projectCanonical)
    const docs = await store.list()
    assert.equal(docs.length, 12)

    const master = docs.find(d => d.id === masterID)!
    assert.equal(master.parentID, null)
    assert.equal(master.rootID, masterID)
    assert.equal(master.goal?.goalID, "goal_master_live")
    assert.equal(master.goal?.restartResumes, 1)
    assert.equal(master.nodes.filter(n => n.kind === "mission").length, 10)

    const children = docs.filter(d => d.parentID === masterID)
    assert.equal(children.length, 10)
    for (const [i, title] of childTitles.entries()) {
      const child = children.find(doc => doc.title === title)!
      assert.equal(child.rootID, masterID)
      assert.equal(child.autoReport, true)
      assert.equal(child.schedules.length, 1)
      assert.equal(child.schedules[0]!.id, `cal:cal_${i + 1}`)
      assert.deepEqual(child.schedules[0]!.trigger, { type: "cron", cron: `0 ${7 + i} * * 1-5`, tz: "Europe/Paris" })
      assert.equal(child.status, i === 9 ? "paused" : "idle")
      assert(child.schedules[0]!.enabled)
    }

    const driftedChild = docs.find(d => d.id === "msn_child_02")!
    assert.equal(driftedChild.summary, "Scraped 42 new roles cleanly.")
    assert.equal(driftedChild.status, "idle")

    const driftedOneTime = docs.find(d => d.id === driftedOneTimeID)!
    assert.equal(driftedOneTime.status, "completed")
    assert.equal(driftedOneTime.summary, "Archive audit complete with zero missing CVs.")

    assert.deepEqual(
      docs.filter(d => d.title === "Source Registry Manager").map(d => d.id),
      ["msn_child_01"],
    )
    assert.equal(docs.some(d => d.id.startsWith("msn_dead_")), false)
    assert.notEqual(await storage.get(missionMigratedKey(token)), undefined)

    for (const [legacyKey, legacyVal] of legacySnapshotBefore) {
      assert.deepEqual(storage.data.get(legacyKey), legacyVal)
    }

    const secondRun = await migrateLegacyMissionsV2ToV3(storage, projectID, projectCanonical,
      () => baseTime + 200_000, () => assert.fail("Already migrated projects must not read native calendars"))
    assert.deepEqual(secondRun, {
      skipped: true,
      migrated: 0,
      skippedTombstones: 0,
      deduplicated: 0,
      missionIDs: [],
    })
  })

  it("preserves 3-level grandparent -> parent -> child sub-mission nodes regardless of order and sanitizes non-integer revisions & blockedBy cycles", async () => {
    const projectID = "prj_3level"
    const projectCanonical = "/workspace/3level"
    const token = projectTokenFor(projectID, projectCanonical)
    const storage = createMemoryStorage()
    const baseTime = 1_760_000_000_000
    const journalPrefix = `codenomad-missions/v2/${token}`
    const docsPrefix = `codenomad-missions/documents-v1/project/${token}`

    // Intentionally name IDs so child ("msn_a_child") scans BEFORE parent ("msn_b_parent") and grandparent ("msn_c_grand").
    await storage.set(`${journalPrefix}/msn_a_child/evt_001`, {
      version: 1, id: "evt_001", missionID: "msn_a_child", projectID, type: "mission.created",
      createdAt: baseTime + 2000, projectCanonical, title: "Grandchild", objective: "Leaf work", template: "custom",
      coordinator: { sessionID: "ses_grandchild", title: "Grandchild", location: { directory: projectCanonical } },
      preparedBy: { missionID: "msn_b_parent", coordinatorSessionID: "ses_parent" },
    })
    await storage.set(`${journalPrefix}/msn_b_parent/evt_001`, {
      version: 1, id: "evt_001", missionID: "msn_b_parent", projectID, type: "mission.created",
      createdAt: baseTime + 1000, projectCanonical, title: "Parent", objective: "Mid work", template: "custom",
      coordinator: { sessionID: "ses_parent", title: "Parent", location: { directory: projectCanonical } },
      preparedBy: { missionID: "msn_c_grand", coordinatorSessionID: "ses_grand" },
    })
    await storage.set(`${journalPrefix}/msn_c_grand/evt_001`, {
      version: 1, id: "evt_001", missionID: "msn_c_grand", projectID, type: "mission.created",
      createdAt: baseTime, projectCanonical, title: "Grandparent", objective: "Top work", template: "custom",
      coordinator: { sessionID: "ses_grand", title: "Grandparent", location: { directory: projectCanonical } },
    })
    // Also seed a fractional revision and cyclic blockedBy tasks on grandparent.
    await storage.set(`${docsPrefix}/missions/msn_c_grand`, {
      version: 1, id: "msn_c_grand", projectID, projectCanonical, revision: 3.7, createdAt: baseTime, state: "running",
      configuration: { title: "Grandparent", objective: "Top work", template: "custom" },
    })
    await storage.set(`${journalPrefix}/msn_c_grand/evt_002`, {
      version: 1, id: "evt_002", missionID: "msn_c_grand", projectID, type: "task.created", createdAt: baseTime + 10,
      task: { key: "t1", title: "T1", blockedBy: ["t2"] },
    })
    await storage.set(`${journalPrefix}/msn_c_grand/evt_003`, {
      version: 1, id: "evt_003", missionID: "msn_c_grand", projectID, type: "task.created", createdAt: baseTime + 20,
      task: { key: "t2", title: "T2", blockedBy: ["t1"] },
    })

    const report = await migrateLegacyMissionsV2ToV3(storage, projectID, projectCanonical, () => baseTime + 10_000)
    assert.equal(report.migrated, 3)

    const store = new MissionStoreV3(storage, projectID, projectCanonical)
    const grand = await store.get("msn_c_grand")
    const parent = await store.get("msn_b_parent")
    const child = await store.get("msn_a_child")
    assert.ok(grand && parent && child)

    assert.equal(grand.revision, 3)
    assert.equal(grand.parentID, null)
    assert.equal(grand.rootID, "msn_c_grand")
    assert.equal(parent.parentID, "msn_c_grand")
    assert.equal(parent.rootID, "msn_c_grand")
    assert.equal(child.parentID, "msn_b_parent")
    assert.equal(child.rootID, "msn_c_grand")

    assert.equal(grand.nodes.some(n => n.kind === "mission" && n.childMissionID === "msn_b_parent"), true)
    assert.equal(parent.nodes.some(n => n.kind === "mission" && n.childMissionID === "msn_a_child"), true)
  })

  it("keeps v2 profiles, and restores them once into documents migrated without them", async () => {
    const storage = createMemoryStorage()
    const projectID = "proj_profiles", projectCanonical = "/workspace/repo"
    const token = projectTokenFor(projectID, projectCanonical)
    const coordinator = { model: { providerID: "anthropic", id: "claude-opus-5-5", variant: "high" } }
    const profiles = { coordinator, roles: { specialist: { agent: "general" } } }
    await storage.set(`codenomad-missions/documents-v1/project/${token}/missions/msn_p`, {
      version: 1, id: "msn_p", projectID, projectCanonical, revision: 2, createdAt: 1000, state: "running",
      configuration: { title: "Profiled", objective: "Keep models", template: "custom", profiles },
    })
    await migrateLegacyMissionsV2ToV3(storage, projectID, projectCanonical, () => 2000)
    const store = new MissionStoreV3(storage, projectID, projectCanonical)
    assert.deepEqual((await store.get("msn_p"))?.profiles, profiles)

    // Simulate an earlier converter that dropped profiles: the next start restores them, once.
    forgetRepair(storage)
    const key = [...storage.data.keys()].find(k => k.endsWith("/msn_p") && !k.startsWith("codenomad-missions/documents-v1"))!
    const { profiles: _dropped, ...withoutProfiles } = storage.data.get(key) as Record<string, Schema.Json>
    // The Mission has since moved to Debug: only the coordinator still fits its playbook.
    storage.data.set(key, { ...withoutProfiles, template: "debug" })
    await migrateLegacyMissionsV2ToV3(storage, projectID, projectCanonical, () => 3000)
    assert.deepEqual((await store.get("msn_p"))?.profiles, { coordinator })

    storage.data.set(key, withoutProfiles)
    await migrateLegacyMissionsV2ToV3(storage, projectID, projectCanonical, () => 4000)
    assert.equal((await store.get("msn_p"))?.profiles, undefined)
  })

  it("keeps report timing across v2 retirements, dependency updates and repairs with or without a marker", async () => {
    const storage = createMemoryStorage()
    const projectID = "proj_revised", projectCanonical = "/workspace/repo"
    const journal = `codenomad-missions/v2/${projectTokenFor(projectID, projectCanonical)}/msn_r`
    const evt = (id: string, createdAt: number, body: Record<string, unknown>) =>
      storage.set(`${journal}/${id}`, { version: 1, id, missionID: "msn_r", projectID, createdAt, ...body } as Schema.Json)
    await evt("evt_1", 1000, { type: "mission.created", projectCanonical, title: "Revised", objective: "Plan", template: "custom",
      coordinator: { sessionID: "ses_r", title: "Revised", location: { directory: projectCanonical } } })
    await evt("evt_2", 1100, { type: "task.created", task: { key: "old", title: "Old", blockedBy: [] } })
    await evt("evt_3", 1200, { type: "task.created", task: { key: "next", title: "Next", blockedBy: ["old"] } })
    await evt("evt_early", 1250, { type: "task.reported", report: { id: "rpt_applied", taskKey: "old", sessionId: "ses_o",
      outcome: "progress", summary: "Applied", evidence: [], next: [], createdAt: 1350 } })
    await evt("evt_4", 1300, { type: "mission.revised", retiredTasks: [{ taskKey: "old" }], dependencyUpdates: [{ taskKey: "next", blockedBy: [] }] })
    await evt("evt_5", 1400, { type: "task.reported", report: { id: "rpt_1", taskKey: "next", sessionId: "ses_w", outcome: "completed",
      summary: "Done", evidence: ["log"], next: [], createdAt: 1400, artifact: { kind: "diagnosis", evidence: "x" } } })
    // A late report on the retired task stays in history without reviving it.
    await evt("evt_6", 1500, { type: "task.reported", report: { id: "rpt_2", taskKey: "old", sessionId: "ses_o", outcome: "completed",
      summary: "Late", evidence: [], next: [], createdAt: 1500 } })
    await migrateLegacyMissionsV2ToV3(storage, projectID, projectCanonical, () => 2000)
    const store = new MissionStoreV3(storage, projectID, projectCanonical)
    const expectConverted = async () => {
      const doc = (await store.get("msn_r"))!
      assert.deepEqual(doc.nodes.map(n => [n.key, n.status, n.blockedBy]), [["old", "cancelled", []], ["next", "completed", []]])
      assert.deepEqual([doc.reports[1]!.evidence, doc.reports[1]!.artifact], [["log"], { kind: "diagnosis", evidence: "x" }])
      assert.equal(doc.nodes[0]?.summary, "Applied")
      assert.deepEqual(doc.reports.map(r => r.late), [false, false, true])
    }
    await expectConverted()

    // Simulate the earlier converter's output: the next start repairs it once.
    forgetRepair(storage)
    const key = [...storage.data.keys()].find(k => k.endsWith("/msn_r") && k.startsWith("missions-v3/"))!
    const stored = storage.data.get(key) as any
    storage.data.set(key, {
      ...stored,
      nodes: stored.nodes.map((n: any) => (n.key === "old"
        ? { ...n, status: "completed", summary: "Late", updatedAt: 1500 } : { ...n, blockedBy: ["old"] })),
      reports: stored.reports.map(({ artifact: _dropped, late: _late, ...r }: any) => r),
    })
    await migrateLegacyMissionsV2ToV3(storage, projectID, projectCanonical, () => 3000)
    await expectConverted()

    forgetRepair(storage)
    const [applied, completed, { late: _flag, ...late }] = stored.reports
    storage.data.set(key, { ...stored, reports: [
      { ...applied, late: true }, { ...completed, late: false }, { ...late, nodeKey: "other" },
    ] })
    await migrateLegacyMissionsV2ToV3(storage, projectID, projectCanonical, () => 4000)
    assert.deepEqual((await store.get("msn_r"))!.reports.map(r => r.late), [true, false, undefined])

    // A prior repair already handled artifacts and dependencies. Restore only missing timing on exact matches.
    const marker = `missions-v3/${projectTokenFor(projectID, projectCanonical)}/_repaired_v2`
    await storage.set(marker, { version: 3, repairedAt: 2000, missionIDs: [] })
    const { late: _applied, ...progress } = applied
    const { late: _completed, artifact: _artifact, ...changed } = completed
    const reports = [progress, changed, stored.reports[2]]
    await storage.set(key, { ...stored, reports })
    await migrateLegacyMissionsV2ToV3(storage, projectID, projectCanonical, () => 5000)
    const repaired = (await store.get("msn_r"))!
    assert.deepEqual(repaired.reports, [applied, changed, stored.reports[2]])
    assert.deepEqual(repaired.nodes, stored.nodes)
    const once = { ...storage, scan: async () => assert.fail("repeat scan") }
    await migrateLegacyMissionsV2ToV3(once, projectID, projectCanonical, () => 6000)
    assert.deepEqual(await store.get("msn_r"), repaired)
  })

  async function retirementJournal(stop = false) {
    const storage = createMemoryStorage()
    const project = "prj_demo", directory = "/repo/demo", id = "msn_retired"
    const token = projectTokenFor(project, directory)
    const key = `missions-v3/${token}/${id}`, prefix = `codenomad-missions/v2/${token}/${id}/`
    const event = (createdAt: number, fields: Record<string, Schema.Json>) => storage.set(prefix + createdAt, { createdAt, ...fields })
    await event(10, { type: "mission.created", title: "Work", objective: "Check", coordinator: { sessionID: "ses_coord" } })
    await event(20, { type: "task.created", task: { key: "work", title: "Work" } })
    await event(30, { type: "task.dispatching", taskKey: "work", actor: { sessionID: "ses_worker" } })
    await event(stop ? 180 : 40, stop ? { type: "mission.control-requested", action: "stop" }
      : { type: "mission.revised", retiredTasks: [{ taskKey: "work" }] })
    await event(stop ? 190 : 50, { type: "task.reported", report: { taskKey: "work", sessionId: "ses_worker", outcome: "completed",
      summary: "Late", evidence: ["proof"], late: true } })
    return { storage, project, directory, id, token, key, prefix, event }
  }

  for (const stage of ["original", "repaired", "edited", "changed report", "extra evidence", "missing", "duplicate", "new result", "unmarked", "same time"]) {
    it(`removes a retired summary copied from late evidence only on an exact match (${stage})`, async () => {
      const { storage, project, directory, id, token, key } = await retirementJournal()
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 100)
      const store = new MissionStoreV3(storage, project, directory)
      const fresh = (await store.get(id))!
      const { late: _, ...report } = fresh.reports[0]!
      const node = { ...fresh.nodes[0]!, status: stage === "original" ? "completed" : "cancelled",
        summary: stage === "edited" ? "New" : "Late", updatedAt: stage === "edited" ? 150 : 50 }
      const extra = { ...report, id: stage === "duplicate" ? report.id : "rpt_extra", sessionID: "ses_coord",
        summary: "Additional", evidence: ["second"], createdAt: stage === "same time" ? 50 : 150,
        ...(stage === "unmarked" || stage === "same time" ? {} : { late: stage !== "new result" }) }
      const original = stage === "changed report" ? { ...report, evidence: [] } : report
      const additions = stage === "original" || stage === "repaired" ? [] : [extra]
      const reports = stage === "missing" ? additions : [original, ...additions]
      await storage.set(key, { ...fresh, nodes: [node], reports } as Schema.Json)
      if (stage === "original") forgetRepair(storage)
      else await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 120, missionIDs: [id] })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 200)
      const saved = (await store.get(id))!
      if (!["original", "repaired", "extra evidence", "unmarked"].includes(stage)) {
        assert.deepEqual(saved.nodes[0], node)
        return assert.deepEqual(saved.reports.at(-1), extra)
      }
      assert.deepEqual(saved.nodes, fresh.nodes)
      assert.deepEqual(saved.reports, [...fresh.reports, ...additions.map(r => ({ ...r, late: true }))])
    })
  }

  for (const [at, receipt] of [[50, "initial"], [150, "initial"], [150, "repaired"], [50, "unknown"]] as const) {
    it(`keeps a direct retired summary with an identical late report (${at}, ${receipt})`, async () => {
      const { storage, project, directory, id, token, key } = await retirementJournal()
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 100)
      const store = new MissionStoreV3(storage, project, directory)
      const fresh = (await store.get(id))!
      assert.equal(fresh.nodes[0]!.summary, undefined)
      const node = { ...fresh.nodes[0]!, summary: "Late", updatedAt: at }
      const { late: _, ...report } = fresh.reports[0]!
      await storage.set(key, { ...fresh, nodes: [node], reports: [report], revision: 2 } as Schema.Json)
      await storage.set(`missions-v3/${token}/_repaired_v2`, receipt === "initial" ? { version: 3, repairedAt: 100, missionIDs: [] }
        : { version: 3, repairedAt: 120, missionIDs: receipt === "repaired" ? [id] : [] })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 200)
      const saved = (await store.get(id))!
      assert.deepEqual(saved.nodes, [node])
      assert.deepEqual(saved.reports, receipt === "initial" ? fresh.reports : [report])
    })
  }

  for (const stage of ["full", "shifted", "stop", "changed", "edited", "missing journal", "no overlap", "direct"]) {
    it(`checks the retained window before restoring a retired summary (${stage})`, async () => {
      const stop = stage === "stop"
      const { storage, project, directory, id, token, key, prefix, event } = await retirementJournal(stop)
      await event(35, { type: "task.reported", report: { taskKey: "work", sessionId: "ses_coord", delivery: "coordinator-readout",
        outcome: "blocked", summary: "Before" } })
      const count = stage === "shifted" ? MISSION_MAX_REPORTS - 1 : MISSION_MAX_REPORTS
      for (let i = 0; i < count; i++) {
        const taskKey = `other-${i}`
        const sessionID = `ses_other_${i}`
        await event(60 + i * 2, { type: "task.created", task: { key: taskKey, title: taskKey } })
        await event(61 + i * 2, { type: "task.dispatching", taskKey, actor: { sessionID } })
        await event(201 + i, { type: "task.reported", report: { taskKey, sessionId: sessionID, outcome: "completed", summary: taskKey, late: stop } })
      }
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 300)
      const store = new MissionStoreV3(storage, project, directory)
      const fresh = (await store.get(id))!
      assert.equal(fresh.nodes[0]!.summary, "Before")
      const node = { ...fresh.nodes[0]!, status: stop ? "completed" : "cancelled",
        summary: stage === "edited" ? "New" : "Late", updatedAt: stage === "direct" ? 400 : stop ? 190 : 50 }
      const reports = fresh.reports.map(({ late: _, ...r }) => r)
      if (stage === "shifted") {
        reports.shift()
        reports.push({ ...reports[0]!, id: "extra", nodeKey: "work", sessionID: "ses_coord", summary: "Additional", createdAt: 400 })
      }
      if (stage === "changed") reports[0]!.summary = "Edited"
      if (stage === "no overlap") reports.forEach((r, i) => { r.id = `extra-${i}`; r.createdAt = 400 + i })
      if (stage === "missing journal") await storage.remove(prefix + 50)
      const others = fresh.nodes.slice(1).map((n, i) => stop ? { ...n, status: "completed", summary: n.key, updatedAt: 201 + i } : n)
      const { workerOrder: _, workerExecution: _execution, ...converted } = fresh
      await storage.set(key, { ...converted, nodes: [node, ...others], reports } as Schema.Json)
      await storage.set(`missions-v3/${token}/_repaired_v2`, stage === "direct"
        ? { version: 3, repairedAt: 300, missionIDs: [] } : { version: 3, repairedAt: 350, missionIDs: [id] })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 500)
      const saved = (await store.get(id))!
      if (["full", "shifted", "stop"].includes(stage)) assert.deepEqual(saved.nodes, fresh.nodes)
      else assert.deepEqual(saved.nodes[0], node)
      assert.deepEqual(saved.reports.map(({ late: _, ...r }) => r), reports)
      assert.equal(saved.reports.length, MISSION_MAX_REPORTS)
      if (stage === "shifted") assert.equal(saved.reports.at(-1)?.late, true)
    })
  }

  it("does not attach a new Mission to a parent that already finished earlier, and preserves distinct worker sessionIDs", async () => {
    const storage = createMemoryStorage()
    const projectID = "proj_finished_parent"
    const projectCanonical = "/workspace/repo"
    const token = projectTokenFor(projectID, projectCanonical)
    const journalPrefix = `codenomad-missions/v2/${token}`
    const t0 = 1_700_000_000_000

    await storage.set(`${journalPrefix}/msn_old_done/evt_001`, {
      version: 1, id: "evt_001", missionID: "msn_old_done", projectID, type: "mission.created",
      createdAt: t0, projectCanonical, title: "Old Finished", objective: "Done long ago", template: "custom",
      coordinator: { sessionID: "ses_shared", title: "Old Finished", location: { directory: projectCanonical } },
    })
    await storage.set(`${journalPrefix}/msn_old_done/evt_002`, {
      version: 1, id: "evt_002", missionID: "msn_old_done", projectID, type: "task.created", createdAt: t0 + 100,
      task: { key: "audit", title: "Audit", brief: "Check" },
    })
    await storage.set(`${journalPrefix}/msn_old_done/evt_003`, {
      version: 1, id: "evt_003", missionID: "msn_old_done", projectID, type: "task.reported", createdAt: t0 + 200,
      report: { id: "rpt_1", taskKey: "audit", sessionId: "ses_worker_distinct", outcome: "completed", summary: "Done", createdAt: t0 + 200 },
    })
    await storage.set(`${journalPrefix}/msn_old_done/evt_004`, {
      version: 1, id: "evt_004", missionID: "msn_old_done", projectID, type: "mission.finished",
      createdAt: t0 + 500, outcome: "completed", summary: "All done",
    })
    await storage.set(`${journalPrefix}/msn_later_new/evt_001`, {
      version: 1, id: "evt_001", missionID: "msn_later_new", projectID, type: "mission.created",
      createdAt: t0 + 10_000, projectCanonical, title: "Later Unrelated", objective: "New work", template: "custom",
      coordinator: { sessionID: "ses_new", title: "Later Unrelated", location: { directory: projectCanonical } },
      preparedBy: { missionID: "msn_old_done", coordinatorSessionID: "ses_shared" },
    })

    const report = await migrateLegacyMissionsV2ToV3(storage, projectID, projectCanonical, () => t0 + 20_000)
    assert.equal(report.migrated, 2)

    const store = new MissionStoreV3(storage, projectID, projectCanonical)
    const oldDone = await store.get("msn_old_done")
    const laterNew = await store.get("msn_later_new")
    assert.ok(oldDone && laterNew)
    assert.equal(laterNew.parentID, null)
    assert.equal(laterNew.rootID, "msn_later_new")
    assert.equal(oldDone.nodes.some(n => n.kind === "mission"), false)
    assert.equal(oldDone.nodes.find(n => n.key === "audit")?.sessionID, "ses_worker_distinct")
  })
})

describe("resuming intact converted calendars", () => {
  const projectID = "prj_demo", projectCanonical = "/repo/demo", id = "msn_saved"
  const token = projectTokenFor(projectID, projectCanonical)
  const key = `missions-v3/${token}/${id}`
  const title = "Daily", sessionID = "ses_saved"
  const trigger = { type: "cron", cron: "0 9 * * *", tz: "UTC" } as const
  const cron = { kind: "cron", expression: trigger.cron, zone: trigger.tz }
  const schedule = {
    id: `sch_${stableToken(`${id}\0${0}\0${JSON.stringify(trigger)}`, 16)}`, name: title, kind: "mission", trigger,
  } as const

  // Persist the launch fields written by the original converter, independently of the current conversion.
  async function restart(kind: "pause" | "active" | "no-session" | "delay" | "unanchored", count = 0, change?: "edited" | "repaired") {
    const storage = createMemoryStorage()
    const paused = kind === "pause" || kind === "active"
    const delayed = kind === "delay"
    const owner: Record<string, string> = kind === "no-session" ? {} : { coordinatorSessionID: sessionID }
    const history = Array.from({ length: count }, (_, i) => ({
      id: `psg_${i}`, createdAt: 10 + i, admittedAt: 10 + i, settledAt: 11 + i, outcome: "completed",
    }))
    await storage.set(`codenomad-missions/documents-v1/project/${token}/missions/${id}`, {
      id, projectID, projectCanonical, createdAt: 1, revision: 6, state: paused ? "paused" : "running",
      firstPlayedAt: kind === "unanchored" ? null : 5, history, launchedCount: count ? 39 : kind === "active" ? 1 : 0,
      pending: kind === "active" ? { admittedAt: 500, coordinatorSessionID: sessionID } : null,
      oneShotAt: delayed ? 10500 : null,
      configuration: { title, objective: title, ...owner, launch: {
        timing: delayed ? { kind: "in", delayMs: 10000 } : cron, condition: null,
        ends: { maxLaunches: count ? 40 : null, at: count ? 4000 : null, afterMs: kind === "unanchored" ? 10000 : null },
      } },
    })
    const old: MissionDocV3 = {
      version: 3, id, projectID, projectCanonical, parentID: null, rootID: id, title, objective: title, template: "custom",
      status: paused ? "paused" : delayed ? "running" : "idle", ...(kind === "no-session" ? {} : { sessionID }),
      autoReport: false, nodes: [], reports: [], schedules: delayed ? [] : [{ ...schedule, enabled: !paused }],
      runs: delayed ? [{ id: `run_${stableToken(`${id}\0active`, 16)}`, trigger: "manual", startedAt: 5, status: "running" }]
        : history.map(h => ({ id: h.id, trigger: "schedule", status: "completed", startedAt: h.createdAt, endedAt: h.settledAt })),
      createdAt: 1, revision: change ? 7 : 6, updatedAt: change ? 1500 : kind === "unanchored" ? 1 : 5,
    }
    if (change === "repaired") {
      await storage.set(key, { ...old, launches: 1, runs: [
        { id: `run_${stableToken(`${id}\0active`, 16)}`, trigger: "schedule", status: "running", startedAt: 500 },
      ] } as Schema.Json)
    } else await storage.set(key, old as Schema.Json)
    await storage.set(missionMigratedKey(token), { version: 3, migratedAt: 1000, missionIDs: [id] })
    await storage.set(`missions-v3/${token}/_repaired_v2`, {
      version: 3, repairedAt: 1501, missionIDs: change === "repaired" ? [id] : [], launches: 2,
    })
    const now = () => 2000
    const store = new MissionStoreV3(storage, projectID, projectCanonical, now)
    const h = await createMockPluginHarness({ storageData: storage.data, now, skipStartupReconcile: true })
    h.sessions.set(sessionID, { id: sessionID, title, projectID })
    await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup()
    return { h, get: () => store.get(id), resume: () => h.callRpc("control", { missionID: id, action: "resume" }) }
  }

  for (const count of [0, 30]) it(`restores a paused admitted pass with ${count} older receipts`, async () => {
    const { h, get, resume } = await restart("active", count)
    try {
      const { mission } = await resume()
      assert.deepEqual([mission.status, mission.runs.at(-1)?.startedAt, h.commands.length], ["running", 500, 1])
      if (count) {
        assert.deepEqual([mission.launches, mission.launchLimit, mission.launchEndsAt], [39, 40, 4000])
        assert.deepEqual([mission.runs.length, mission.runs[0].id], [30, "psg_1"])
      }
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      assert.deepEqual([(await get())?.status, h.automations.size], ["idle", 1])
    } finally { await h.dispose() }
  })

  it("re-enables the rule disabled by conversion between passes", async () => {
    const { h, resume } = await restart("pause")
    try {
      const { mission } = await resume()
      assert.deepEqual([mission.status, h.commands.length, h.automations.size], ["idle", 0, 1])
    } finally { await h.dispose() }
  })

  it("keeps a rule disabled after a later v3 edit", async () => {
    const { h, get } = await restart("pause", 0, "edited")
    try { assert.equal((await get())?.schedules[0].enabled, false) } finally { await h.dispose() }
  })

  it("completes a recorded partial repair without admitting its pass twice", async () => {
    const { h, get, resume } = await restart("active", 0, "repaired")
    try {
      await resume()
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, sessionID)
      const doc = await get()
      assert.deepEqual([doc?.status, doc?.launches, doc?.runs.length, h.automations.size], ["idle", 1, 1, 1])
    } finally { await h.dispose() }
  })

  it("binds an idle converted document with no session to its own coordinator", async () => {
    const { h, get } = await restart("no-session")
    try {
      const doc = await get()
      assert.ok(doc?.sessionID && h.automations.get(doc.schedules[0].automationID!)?.sessionID === doc.sessionID)
    } finally { await h.dispose() }
  })

  it("restores the original due instant instead of waking a synthetic manual pass", async () => {
    const { h, get } = await restart("delay")
    try {
      const doc = await get()
      assert.deepEqual([h.commands.length, doc?.status, doc?.runs.length, h.automations.size], [0, "idle", 0, 1])
      assert.deepEqual(doc?.schedules[0].trigger, { type: "at", at: new Date(10500).toISOString() })
    } finally { await h.dispose() }
  })

  it("suspends the conversion of an unanchored relative deadline", async () => {
    const { h, get } = await restart("unanchored")
    try { assert.deepEqual([(await get())?.status, h.automations.size], ["paused", 0]) } finally { await h.dispose() }
  })
})

describe("legacy launch and task continuity", () => {
  const project = "prj_demo", directory = "/repo/demo", id = "msn_watch"
  const token = projectTokenFor(project, directory)
  const document = `codenomad-missions/documents-v1/project/${token}/missions/${id}`
  const journal = `codenomad-missions/v2/${token}/${id}`
  const cron = { kind: "cron", expression: "0 9 * * *", zone: "UTC" }
  const configuration = { title: "Watch", objective: "Check", template: "custom", coordinatorSessionID: "ses_watch" }

  for (const migrated of [false, true]) it(`resumes an admitted one-time pass in place (migrated=${migrated})`, async () => {
    const storage = createMemoryStorage()
    await storage.set(document, {
      id, state: "paused", firstPlayedAt: 400, launchedCount: 1,
      configuration: { ...configuration, launch: migrated ? { when: [{ kind: "now" }] } : { timing: { kind: "immediate" } } },
      oneTime: { coordinatorSessionID: "ses_watch", firstPlay: { admittedAt: 500 } },
    })
    if (migrated) {
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 1000)
      const key = `missions-v3/${token}/${id}`
      const { launches: _, ...old } = storage.data.get(key) as Record<string, Schema.Json>
      await storage.set(key, { ...old, title: "Edited", runs: [] })
      await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 1000, launches: true })
    }
    const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
    try {
      const { mission } = await h.callRpc("control", { missionID: id, action: "resume" })
      assert.equal(mission.status, "running")
      assert.equal(mission.launches, 1)
      assert.deepEqual(mission.runs.map((r: MissionDocV3["runs"][number]) => [r.trigger, r.startedAt]), [["manual", 500]])
      assert.equal(mission.title, migrated ? "Edited" : configuration.title)
      assert.equal(h.commands.length, 1)
    } finally { await h.dispose() }
  })

  it("does not restore an admitted one-time pass into a different coordinator's conversation", async () => {
    const storage = createMemoryStorage()
    await storage.set(document, {
      id, state: "paused", configuration: { ...configuration, launch: { when: [] } },
      oneTime: { coordinatorSessionID: "ses_watch", firstPlay: { admittedAt: 500 } },
    })
    await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 1000)
    const key = `missions-v3/${token}/${id}`
    const old = { ...storage.data.get(key) as Record<string, Schema.Json>, sessionID: "ses_other", runs: [] }
    await storage.set(key, old)
    forgetRepair(storage)
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    assert.deepEqual(await storage.get(key), old)
  })

  it("resumes a paused document schedule between passes without starting a manual pass", async () => {
    const storage = createMemoryStorage()
    await storage.set(document, { id, state: "paused", configuration: { ...configuration, launch: { when: [cron] } } })
    const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
    try {
      const before = (await h.callRpc("get", { missionID: id })).mission
      assert.equal(before.status, "paused")
      assert.equal(before.runs.length, 0)
      const { mission } = await h.callRpc("control", { missionID: id, action: "resume" })
      assert.deepEqual([mission.status, h.automations.size, h.commands.length], ["idle", 1, 0])
    } finally {
      await h.dispose()
    }
  })

  it("does not turn a schedule with an unsupported condition into an immediate launch", async () => {
    const storage = createMemoryStorage()
    await storage.set(document, {
      id, state: "running",
      configuration: { ...configuration, launch: { when: [cron, { kind: "mission-completed", missionID: "msn_other" }] } },
    })
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    const doc = await new MissionStoreV3(storage, project, directory).get(id)
    assert.ok(doc)
    assert.deepEqual(doc.runs.map(r => [r.trigger, r.status]), [])
    assert.notEqual(doc.status, "running")
  })

  it("keeps only admitted passages when a scheduled document is paused", async () => {
    const storage = createMemoryStorage()
    for (const admittedAt of [null, 1000]) {
      const missionID = `${id}_${admittedAt}`
      const coordinatorSessionID = `ses_${missionID}`
      await storage.set(`${document}_${admittedAt}`, {
        id: missionID, state: "paused", configuration: { ...configuration, coordinatorSessionID, launch: { when: [cron] } },
        pending: { admittedAt, coordinatorSessionID },
      })
    }
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    const store = new MissionStoreV3(storage, project, directory)
    assert.deepEqual((await store.get(`${id}_null`))?.runs, [])
    const active = await store.get(`${id}_1000`)
    assert.equal(active?.status, "paused")
    assert.deepEqual(active.runs.map(r => [r.trigger, r.status, r.startedAt]), [["schedule", "running", 1000]])
  })

  async function calendarFixture(admittedAt: number | null, withSession = true, stopped?: "paused" | "active",
    scenario?: "reopened" | "blocked" | "manual placeholder" | "retired" | "reuse", late = true) {
    const storage = createMemoryStorage()
    const coordinator: Record<string, string> = withSession ? { coordinatorSessionID: "ses_watch" } : {}
    await storage.set(document, {
      id, state: "running", configuration: { title: "Watch", objective: "Check", ...coordinator, launch: { when: [] } },
      oneTime: { ...coordinator, firstPlay: { admittedAt } },
    })
    await storage.set(`codenomad-missions/calendar-v1/${token}/cal_watch`, {
      launched: { at: 1000, missionID: id, automationID: "aut_watch", run: 1,
        ...(scenario === "manual placeholder" ? { placeholder: true } :
          stopped ? { outcome: scenario === "reopened" ? "failed" : "stopped" } : {}) },
    })
    if (stopped) {
      if (scenario === "manual placeholder") {
        await storage.set(`${journal}/prepared`, { type: "mission.created", createdAt: 900, prepared: true,
          title: "Watch", objective: "Check", coordinator: { sessionID: "ses_watch" } })
        await storage.set(`${journal}/start`, { type: "mission.control-requested", action: "start", createdAt: 1050 })
      }
      if (scenario === "reopened") {
        await storage.set(`${journal}/fail`, { type: "mission.finished", outcome: "failed", createdAt: 1020 })
        await storage.set(`${journal}/retry`, { type: "mission.reopened", createdAt: 1050 })
      }
      if (scenario === "reuse") {
        await storage.set(`${journal}/a`, { type: "task.created", createdAt: 1010, task: { key: "first", title: "First" } })
        await storage.set(`${journal}/b`, { type: "task.dispatching", createdAt: 1020, taskKey: "first", actor: { sessionID: "ses_worker" } })
        await storage.set(`${journal}/c`, { type: "task.reported", createdAt: 1030,
          report: { taskKey: "first", sessionId: "ses_worker", outcome: "completed", summary: "Keep" } })
      }
      await storage.set(`${journal}/1`, { type: "task.created", createdAt: 1100, task: { key: "scan", title: "Scan" } })
      await storage.set(`${journal}/2`, { type: scenario === "blocked" ? "task.native-bound" : "task.dispatching",
        createdAt: 1200, taskKey: "scan", actor: { sessionID: "ses_worker" } })
      if (scenario === "retired") {
        await storage.set(`${journal}/sent`, { type: "task.dispatched", taskKey: "scan", createdAt: 1210 })
        await storage.set(`${journal}/revision`, { type: "mission.revised", createdAt: 1250, retiredTasks: [{ taskKey: "scan" }] })
      }
      if (scenario === "blocked") await storage.set(`${journal}/before`, { type: "task.reported", createdAt: 1250,
        report: { taskKey: "scan", sessionId: "ses_watch", delivery: "coordinator-readout", outcome: "blocked", summary: "Before" } })
      await storage.set(`${journal}/3`, { type: "mission.control-requested", action: "stop", createdAt: 1300 })
      if (late) await storage.set(`${journal}/4`, { type: "task.reported", createdAt: 1400,
        report: { taskKey: "scan", sessionId: "ses_worker", outcome: "completed", summary: "Late", late: true } })
    }
    await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 2000, async () => [{
      id: Automation.ID.make("aut_watch"), projectID: ProjectID.make(project), directory,
      sessionID: Session.ID.make(`ses_cn_schedule_calendar_${token}`),
      name: "Watch", status: stopped ?? "paused", tz: "UTC", trigger: { type: "cron", cron: cron.expression },
      action: {
        type: "code", code: "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }",
        args: { calendar: "cal_watch", title: "Watch", prepared: id },
      },
    }])
    return storage
  }

  for (const admittedAt of [1000, null]) it(`resumes a paused calendar only with an admitted pass (${admittedAt})`, async () => {
    const storage = await calendarFixture(admittedAt)
    const doc = await new MissionStoreV3(storage, project, directory).get(id)
    assert.equal(doc?.status, "paused")
    assert.equal(doc.schedules[0]?.id, "cal:cal_watch")
    assert.deepEqual(doc.runs.map(r => [r.trigger, r.status, r.startedAt]), admittedAt ? [["schedule", "running", admittedAt]] : [])
  })

  for (const started of [false, true]) for (const explicit of [false, true]) {
    it(`routes a return after a single stopped dispatch and cancellation (started: ${started}, explicit: ${explicit})`, async () => {
      const storage = await calendarFixture(1000, true, "active", "blocked", false)
      const store = new MissionStoreV3(storage, project, directory)
      const worker = "ses_worker", coordinator = "ses_watch"
      const load = () => createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
      const h = await load()
      try {
        await h.callTool("mission_task", { action: "create", key: "future", sessionID: worker, status: "ready" }, coordinator)
        if (started) await h.callTool("mission_task", { action: "update", key: "future", status: "running" }, coordinator)
        await h.callTool("mission_task", { action: "update", key: "future", status: "cancelled" }, coordinator)
      } finally { await h.dispose() }
      const next = await load()
      try {
        const before = (await store.get(id))!
        const target = started ? "future" : "scan"
        const input = { outcome: "failed", summary: "Return", evidence: ["receipt"] }
        const { report } = await next.callTool("mission_report", { ...input, ...(explicit ? { taskKey: target } : {}) }, worker)
        assert.deepEqual([report.nodeKey, report.late], [target, true])
        await assert.rejects(next.callTool("mission_report", { ...input, taskKey: started ? "scan" : "future" }, worker), /assigned task/)
        const saved = (await store.get(id))!
        assert.deepEqual(saved.reports, [...before.reports, report])
        assert.deepEqual(saved.nodes, before.nodes)
        assert.equal(saved.nodes[0]?.summary, "Before")
        assert.equal(next.prompts.length, 0)
      } finally { await next.dispose() }
    })
  }

  for (const original of ["blocked", "running"]) for (const action of ["report", "stop"]) {
    it(`keeps a current assignment after V2 Stop (${original}, ${action})`, async () => {
      const storage = await calendarFixture(1000, true, action === "report" ? "active" : "paused",
        original === "blocked" ? "blocked" : undefined, false)
      const worker = "ses_worker", coordinator = "ses_watch"
      const store = new MissionStoreV3(storage, project, directory)
      const { workerOrder: _, workerExecution: _execution, ...converted } = (await store.get(id))!
      const node = { ...converted.nodes[0]!, status: "running", summaryStatus: "running", summary: "Reassigned", updatedAt: 2500 }
      await storage.set(`missions-v3/${token}/${id}`, { ...converted, runs: [], nodes: [node], revision: 2, updatedAt: 2500,
        reports: converted.reports.map(({ late: _late, ...r }) => r) } as Schema.Json)
      await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 2000, missionIDs: [] })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 3000)
      const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
      try {
        h.sessions.set(coordinator, { id: coordinator, projectID: project, title: "Watch" })
        h.sessions.set(worker, { id: worker, projectID: project, title: "Scan", parentID: coordinator })
        const before = (await store.get(id))!
        assert.deepEqual(before.nodes, [node])
        assert.equal(before.runs.at(-1)?.status, "stopped")
        if (action === "stop") {
          await h.callRpc("control", { missionID: id, action: "stop", expectedRevision: before.revision })
          assert.deepEqual(h.interruptedSessions.sort(), [coordinator, worker].sort())
          assert.equal((await store.get(id))!.nodes[0]?.status, "cancelled")
        } else {
          const { report } = await h.callTool("mission_report", { outcome: "completed", summary: "After" }, worker)
          assert.deepEqual([report.nodeKey, report.late], ["scan", false])
          const saved = (await store.get(id))!
          assert.deepEqual([saved.nodes[0]?.status, saved.nodes[0]?.summary], ["completed", "After"])
        }
        assert.equal(h.prompts.length, 0)
      } finally { await h.dispose() }
    })
  }

  for (const mode of ["ready", "blocked", "running", "pending", "retained", "cancelled", "coordinator"]) {
    it(`inactive assignment requires an explicit worker on open work (${mode})`, async () => {
      const storage = await calendarFixture(1000, true, "active", "blocked", false)
      const coordinator = "ses_watch", worker = "ses_worker"
      const store = new MissionStoreV3(storage, project, directory)
      const sessions = new Map([coordinator, worker].map(sid => [sid, { id: sid, title: sid, projectID: project }]))
      const load = () => createMockPluginHarness({ storageData: storage.data, sessions, skipStartupReconcile: true })
      let h = await load()
      try {
        await h.callRpc("control", { missionID: id, action: "start" })
        const update = (fields: Record<string, unknown>) =>
          h.callTool("mission_task", { action: "update", key: "scan", ...fields }, coordinator)
        const input = { outcome: "completed", summary: "After" }
        const runtime = new MissionRuntimeV3(h.ctx, store)
        const previous = await runtime.resolveSessionContext(worker)
        assert.equal(previous.taskKey, "scan")
        if (mode === "pending") await h.callTool("mission_task", { action: "create", key: "gate" }, coordinator)
        const status = mode === "retained" || mode === "coordinator" ? "ready" : mode
        await update({ status, ...(mode !== "retained" ? { sessionID: worker } : {}), ...(mode === "pending" ? { blockedBy: ["gate"] } : {}) })
        await h.dispose()
        h = await load()
        if (mode === "cancelled") await assert.rejects(update({ status: "ready", sessionID: worker }), /cancelled/)
        if (mode === "pending") {
          const waiting = await store.get(id)
          await assert.rejects(h.callTool("mission_report", input, worker))
          assert.deepEqual(await store.get(id), waiting)
          await h.callTool("mission_report", { ...input, taskKey: "gate" }, coordinator)
        }
        const before = (await store.get(id))!
        assert.equal(before.nodes[0]?.summary, "Before")
        const evidence = mode === "retained" || mode === "cancelled"
        if (!evidence) {
          // A report admitted by the old context must not complete the new assignment.
          await assert.rejects(new MissionRuntimeV3(h.ctx, store).report({
            missionID: id, callerSessionID: worker, taskKey: previous.taskKey, workerTaskID: previous.taskID,
            workerOrder: previous.workerOrder, outcome: "failed", summary: "Old evidence",
          }), /changed/)
          assert.deepEqual(await store.get(id), before)
        }
        const { report } = mode === "coordinator"
          ? await h.callTool("mission_report", { ...input, taskKey: "scan" }, coordinator)
          : await h.callTool("mission_report", input, worker)
        const saved = (await store.get(id))!
        assert.deepEqual([report.nodeKey, report.late], ["scan", evidence])
        assert.deepEqual(saved.reports, [...before.reports, report])
        if (evidence) assert.deepEqual(saved.nodes, before.nodes)
        else assert.deepEqual([saved.nodes[0]?.status, saved.nodes[0]?.summary], ["completed", "After"])
        assert.deepEqual(h.prompts.map(p => p.sessionID), evidence || mode === "coordinator" ? [] : [coordinator])
      } finally { await h.dispose() }
    })
  }

  for (const keep of ["first", "scan", "both", "chain"]) {
    it(`dependency archive respects the last dispatch of a stopped calendar (${keep})`, async () => {
      const storage = await calendarFixture(1000, true, "active", "reuse")
      const worker = "ses_worker", coordinator = "ses_watch"
      const input = { outcome: "failed", summary: "Evidence" }
      const store = new MissionStoreV3(storage, project, directory)
      for (const reload of [false, true]) {
        const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
        try {
          h.sessions.set(coordinator, { id: coordinator, projectID: project, title: "Watch" })
          h.sessions.set(worker, { id: worker, projectID: project, title: "Worker" })
          if (!reload) {
            if (keep === "chain") {
              await h.callTool("mission_task", { action: "create", key: "middle", status: "completed", blockedBy: ["first"] }, coordinator)
            }
            const blockedBy = keep === "both" ? ["first", "scan"] : [keep === "chain" ? "middle" : keep]
            await h.callTool("mission_task", { action: "create", key: "child", blockedBy }, coordinator)
            assert.equal((await h.callTool("mission_report", input, worker)).report.nodeKey, "scan")
            await h.callRpc("control", { missionID: id, action: "start" })
          }
          const before = (await store.get(id))!
          const sent = h.prompts.length
          if (keep === "first" || keep === "chain") {
            assert.deepEqual(before.nodes.map(n => n.key), keep === "chain" ? ["first", "middle", "child"] : ["first", "child"])
            assert.equal(before.nodes[0]?.summary, "Keep")
            assert.ok(before.reports.some(r => r.nodeKey?.endsWith(":scan") && r.summary === "Evidence" && r.late))
            for (const fields of [{}, { taskKey: "first" }, { taskKey: "scan" }]) {
              await assert.rejects(h.callTool("mission_report", { ...input, ...fields }, worker), /assigned task worker/)
            }
            await assert.rejects(h.callTool("mission_task", { action: "interrupt", key: "first" }, coordinator))
            assert.deepEqual(h.interruptedSessions, [])
            assert.deepEqual(await store.get(id), before)
          } else {
            const { report } = await h.callTool("mission_report", input, worker)
            assert.deepEqual([report.nodeKey, report.late], ["scan", true])
          }
          assert.equal(h.prompts.length, sent)
          if (reload && (keep === "first" || keep === "chain")) {
            await h.callTool("mission_task", { action: "create", key: "scan", status: "running", sessionID: worker }, coordinator)
            const { report } = await h.callTool("mission_report", input, worker)
            assert.deepEqual([report.nodeKey, report.late], ["scan", false])
            assert.equal(h.prompts.at(-1)?.sessionID, coordinator)
          }
        } finally { await h.dispose() }
      }
    })
  }

  for (const scenario of ["retired", "blocked", "manual placeholder"] as const) {
    it(`calendar binding accepts evidence only for a stopped worker (${scenario})`, async () => {
      const storage = await calendarFixture(1000, true, "active", scenario)
      const worker = "ses_worker"
      const read = () => new MissionStoreV3(storage, project, directory).get(id)
      const before = (await read())!
      for (const explicit of [false, true]) {
        const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
        try {
          h.sessions.set(worker, { id: worker, projectID: project, title: "Work" })
          const tools = { mission_manage: {}, mission_task: {}, mission_read: {}, mission_report: {} }
          await Effect.runPromise(h.contextHooks[0]!({ sessionID: worker, tools, system: [] }))
          assert.deepEqual(Object.keys(tools).sort(), ["mission_read", "mission_report"])
          await assert.rejects(h.callTool("mission_manage", { action: "update", missionID: id, title: "Wrong" }, worker), /not allowed/)
          const { report } = await h.callTool("mission_report", { outcome: "failed", summary: "Late evidence",
            ...(explicit ? { missionID: id, taskKey: "scan" } : {}) }, worker)
          assert.deepEqual([report.nodeKey, report.late], ["scan", true])
          const saved = (await read())!
          assert.deepEqual(saved.nodes, before.nodes)
          assert.deepEqual(saved.reports.at(-1), report)
          await assert.rejects(h.callTool("mission_task", { action: "interrupt", key: "scan" }, "ses_watch"))
          assert.deepEqual([h.prompts, h.interruptedSessions], [[], []])
        } finally { await h.dispose() }
      }
    })
  }

  for (const mode of ["active", "tied", "archive", "delete"]) {
    it(`calendar binding cannot fall back to another history (${mode})`, async () => {
      const active = mode === "active"
      const storage = await calendarFixture(1000, true, "active")
      const store = new MissionStoreV3(storage, project, directory)
      const doc = (await store.get(id))!
      const other = "msn_earlier"
      const task = { ...doc.nodes[0]!, id: "tsk_first", key: "first", status: active ? "running" : "completed", summary: "First" }
      await storage.set(`missions-v3/${token}/${other}`, { ...doc, id: other, rootID: other, sessionID: "ses_earlier",
        status: active ? "running" : "completed", nodes: [task], workerOrder: {}, workerExecution: {}, reports: [], schedules: [], runs: [] } as Schema.Json)
      const input = { outcome: "failed", summary: "Late evidence" }
      for (const reload of [false, true]) {
        const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
        try {
          if (!reload && (mode === "archive" || mode === "delete")) {
            h.sessions.set("ses_watch", { id: "ses_watch", projectID: project, title: "Watch" })
            await h.callRpc("control", { missionID: id, action: mode === "archive" ? "start" : "delete", deleteSessions: false })
          }
          const report = h.callTool("mission_report", input, "ses_worker")
          if (active) {
            assert.equal((await report).report.nodeKey, "first")
            await assert.rejects(h.callTool("mission_report", { ...input, missionID: id, taskKey: "scan" }, "ses_worker"), /assigned Mission/)
          } else {
            await assert.rejects(report, /ambiguous/i)
            await assert.rejects(h.callTool("mission_manage", { action: "update", missionID: other, title: "Wrong" }, "ses_worker"), /ambiguous/i)
            assert.equal((await store.get(other))!.nodes[0]!.summary, "First")
          }
          if (active || mode === "tied") assert.deepEqual(await store.get(id), doc)
          else if (reload) {
            const next = await h.callRpc("create", { title: "Next", objective: "Next" })
            await h.callTool("mission_task", { action: "create", key: "next", sessionID: "ses_worker", status: "running" }, next.sessionID)
            assert.equal((await h.callTool("mission_report", input, "ses_worker")).report.nodeKey, "next")
          }
        } finally { await h.dispose() }
      }
    })
  }

  for (const [status, scenario, repair] of [
    ["active"], ["paused"], ["active", "reopened"], ["active", "blocked"], ["paused", "blocked", true],
    ["active", "manual placeholder"], ["paused", "manual placeholder", true],
  ] as const) it(`routes a reassigned worker after calendar Stop (${status}, ${scenario}, repair=${!!repair})`, async () => {
    const storage = await calendarFixture(1000, true, status, scenario)
    if (repair) {
      const key = `missions-v3/${token}/${id}`
      const stored = storage.data.get(key) as unknown as MissionDocV3
      const { workerOrder: _, workerExecution: _execution, uncountedPassTasks: _uncounted, ...old } = stored
      const nodes = [{ ...old.nodes[0]!, status: "completed", summary: "Late", updatedAt: 1400 }]
      await storage.set(key, { ...old, nodes, runs: [], reports: old.reports.map(({ late: _late, ...r }) => r) } as Schema.Json)
      await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 2000, missionIDs: [] })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 3000)
    }
    const doc = (await new MissionStoreV3(storage, project, directory).get(id))!
    assert.equal(doc.status, status === "active" ? "idle" : "paused")
    const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
    try {
      const owner = await h.callRpc("create", { title: "New", objective: "Next" })
      await h.callTool("mission_task", { action: "create", key: "new", status: "running", sessionID: "ses_worker" }, owner.sessionID)
      const { report } = await h.callTool("mission_report", { outcome: "progress", summary: "Next" }, "ses_worker")
      assert.equal(report.nodeKey, "new")
      assert.equal(h.prompts.at(-1)?.sessionID, owner.sessionID)
      if (scenario === "manual placeholder") {
        assert.deepEqual([doc.id, doc.launches, doc.runs], [id, 0, []])
        assert.deepEqual(doc.reports.map(r => [r.summary, r.late]), [["Late", true]])
        h.sessions.set(doc.sessionID!, { id: doc.sessionID!, title: "Watch", projectID: project })
        const { mission: prepared } = await h.callTool("mission_task",
          { action: "create", key: "prepared", status: "completed", summary: "Keep" }, doc.sessionID!)
        assert.ok(!("uncountedPassTasks" in prepared))
        if (status === "paused") await h.callRpc("control", { missionID: id, action: "start" })
        else assert.equal((await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: "cal:cal_watch" }, doc.sessionID!)).outcome, "fired")
        const { mission } = await h.callTool("mission_task", { action: "create", key: "scan" }, doc.sessionID!)
        assert.deepEqual([mission.launches, mission.runs.length], [1, 1])
        assert.equal((await new MissionStoreV3(storage, project, directory).get(id))!.uncountedPassTasks, undefined)
        assert.deepEqual(mission.nodes.map((n: { key: string }) => n.key), ["prepared", "scan"])
        assert.equal(mission.nodes[0].summary, "Keep")
        assert.notEqual(mission.nodes[1].id, doc.nodes[0]!.id)
        assert.equal(mission.nodes[1].summary, undefined)
        assert.deepEqual(mission.reports, [{ ...doc.reports[0], nodeKey: `${doc.nodes[0]!.id}:scan` }])
      } else assert.equal(doc.runs.at(-1)?.status, "stopped")
      assert.equal(doc.nodes[0]?.sessionID, "ses_worker")
      assert.equal(doc.nodes[0]?.status, scenario === "blocked" ? "blocked" : "cancelled")
      assert.equal(doc.nodes[0]?.summary, scenario === "blocked" ? "Before" : undefined)
    } finally { await h.dispose() }
  })

  for (const action of ["pause", "stop"]) for (const launch of ["start", "resume"]) {
    it(`checks the parent before a migrated calendar ${launch} after ${action}`, async () => {
      const storage = launch === "resume" ? await calendarFixture(1000) : await calendarFixture(null, false)
      const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
      try {
        const parent = await h.callRpc("create", { title: "Parent", objective: "Check" })
        await h.callRpc("control", { missionID: parent.id, action })
        const before = await h.callRpc("update", { missionID: id, parentID: parent.id })
        assert.equal(before.sessionID, launch === "resume" ? "ses_watch" : undefined)
        const commands = h.commands.length
        const sessions = [...h.sessions.keys()]
        for (let i = 0; i < 2; i++) {
          await assert.rejects(h.callRpc("control", { missionID: id, action: launch }), { data: { code: "conflict" } })
        }
        const child = (await h.callRpc("document", { missionID: id })).mission
        assert.deepEqual([child.sessionID, child.revision, [...h.sessions.keys()]], [before.sessionID, before.revision, sessions])
        assert.deepEqual([child.status, h.commands.length - commands, h.goals.get(child.sessionID)?.status], ["paused", 0, undefined])
        await h.callRpc("update", { missionID: id, parentID: null })
        const { mission } = await h.callRpc("control", { missionID: id, action: launch })
        assert.equal(h.goals.get(mission.sessionID)?.status, "active")
      } finally { await h.dispose() }
    })
  }

  it("releases a new calendar session when an ancestor move wins during Start", async () => {
    const storage = await calendarFixture(null, false)
    const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Check" })
      await h.callRpc("control", { missionID: parent.id, action: "pause" })
      const draft = await h.callRpc("create", { title: "Draft", objective: "Check", start: false })
      await h.callRpc("update", { missionID: id, parentID: draft.id })
      const sessions = [...h.sessions.keys()]
      const create = h.ctx.session.create
      Object.assign(h.ctx.session, {
        create: (i: Parameters<typeof create>[0]) => create(i).pipe(Effect.tap(() =>
          Effect.promise(() => h.callRpc("update", { missionID: draft.id, parentID: parent.id })))),
      })
      await assert.rejects(h.callRpc("control", { missionID: id, action: "start" }), { data: { code: "conflict" } })
      assert.equal((await h.callRpc("document", { missionID: id })).mission.rootID, parent.id)
      assert.deepEqual([...h.sessions.keys()], sessions)
    } finally { await h.dispose() }
  })

  it("keeps valid profile fields without exporting an obsolete role on first conversion", async () => {
    const storage = createMemoryStorage()
    const coordinator = { agent: "build" }
    await storage.set(document, {
      id, state: "running",
      configuration: { ...configuration, launch: { when: [cron] }, profiles: {
        coordinator, roles: { specialist: { agent: "general" }, worker: { agent: "general" } },
      } },
    })
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    const doc = await new MissionStoreV3(storage, project, directory).get(id)
    assert.ok(doc)
    assert.deepEqual(doc.profiles?.coordinator, coordinator)
    assert.deepEqual(doc.profiles?.roles, { specialist: { agent: "general" } })
    assert.doesNotThrow(() => assertProfilesFit(doc.profiles, doc.template))
  })

  for (const mode of ["repaired", "reloaded", "history", "reassigned", "initial", "withdrawn"]) {
    it(`one-time restart preserves the worker's current assignment (${mode})`, async () => {
      const storage = createMemoryStorage()
      const worker = "ses_worker", coordinator = "ses_watch", other = "ses_other"
      const event = (createdAt: number, fields: Record<string, Schema.Json>) =>
        storage.set(`${journal}/${createdAt}`, { version: 1, missionID: id, projectID: project, createdAt, ...fields })
      await event(10, { type: "mission.created", title: "Work", objective: "Check", coordinator: { sessionID: coordinator } })
      await event(20, { type: "task.created", task: { key: "scan", title: "Scan", executionMode: { kind: "native" } } })
      await event(30, { type: "task.native-bound", taskKey: "scan", actor: { sessionID: worker } })
      await event(40, { type: "task.reported", report: { taskKey: "scan", sessionId: coordinator,
        outcome: "blocked", summary: "Before", delivery: "coordinator-readout" } })
      await event(50, { type: "mission.control-requested", action: "stop" })
      await event(60, { type: "task.reported", report: { taskKey: "scan", sessionId: worker,
        outcome: "completed", summary: "Late", late: true, delivery: "native-return" } })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 100)
      const store = new MissionStoreV3(storage, project, directory)
      const { workerOrder: _, workerExecution: _execution, ...doc } = (await store.get(id))!
      const assigned = mode === "repaired" || mode === "reloaded"
      if (mode !== "initial") {
        const nodes = [{ ...doc.nodes[0], status: "completed", summary: "Late", updatedAt: 60 }]
        const reports = doc.reports.map(({ late: _late, ...r }) => r)
        await storage.set(`missions-v3/${token}/${id}`, { ...doc, nodes, reports } as Schema.Json)
        await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 100, missionIDs: [] })
      }
      if (assigned) {
        const nodes = [{ ...doc.nodes[0], id: "tsk_current", key: "current", status: "running" }]
        await storage.set(`missions-v3/${token}/msn_active`, { ...doc, id: "msn_active", rootID: "msn_active",
          createdAt: 1, sessionID: other, status: "running", nodes, reports: [],
          runs: [{ id: "run_other", trigger: "manual", startedAt: 1, status: "running" }] } as Schema.Json)
      }
      const sessions = new Map([worker, coordinator, other].map(sid => [sid, { id: sid, title: sid, projectID: project }]))
      const load = () => createMockPluginHarness({ storageData: storage.data, sessions, skipStartupReconcile: true })
      let h = await load()
      try {
        const { mission } = await h.callRpc("control", { missionID: id, action: "start" })
        assert.deepEqual([mission.status, mission.runs.at(-1).status, h.goals.get(coordinator)?.status], ["running", "running", "active"])
        if (mode === "reloaded") { await h.dispose(); h = await load() }
        if (mode === "reassigned") await h.callTool("mission_task",
          { action: "update", key: "scan", status: "ready", sessionID: worker }, coordinator)
        if (mode === "withdrawn") {
          await h.callTool("mission_task", { action: "create", key: "future", sessionID: worker, status: "ready" }, coordinator)
          await h.callTool("mission_task", { action: "update", key: "future", status: "cancelled" }, coordinator)
          await h.dispose()
          h = await load()
        }
        const before = (await store.get(id))!
        const sent = h.prompts.length
        const { report } = await h.callTool("mission_report", { outcome: "completed", summary: "After" }, worker)
        const historical = mode === "history" || mode === "initial" || mode === "withdrawn"
        assert.deepEqual([report.nodeKey, report.late], [assigned ? "current" : "scan", historical])
        assert.deepEqual(h.prompts.slice(sent).map(p => p.sessionID), historical ? [] : [assigned ? other : coordinator])
        const saved = (await store.get(id))!
        if (assigned) {
          assert.deepEqual(saved, before)
          assert.equal((await store.get("msn_active"))!.nodes[0]?.summary, "After")
        }
        assert.equal(saved.nodes[0]?.summary, mode === "reassigned" ? "After" : "Before")
      } finally { await h.dispose() }
    })
  }

  for (const mode of ["marked", "unmarked", "edited", "changed readout", "restart", "restart reassigned", "restart same",
    "restart blocked", "restart replaced"]) {
    it(`restores a native readout overwritten by late evidence after Stop (${mode})`, async () => {
      const storage = createMemoryStorage()
      const event = (createdAt: number, fields: Record<string, Schema.Json>) =>
        storage.set(`${journal}/${createdAt}`, { version: 1, missionID: id, projectID: project, createdAt, ...fields })
      await event(10, { type: "mission.created", title: "Work", objective: "Check", coordinator: { sessionID: "ses_watch" } })
      await event(20, { type: "task.created", task: { key: "scan", title: "Scan", executionMode: { kind: "native" } } })
      const binding = { generation: 1, parentSessionID: "ses_watch", toolCallID: "call_1", parentMessageID: "msg_1" }
      await event(30, { type: "task.native-bound", taskKey: "scan", actor: { sessionID: "ses_worker" }, binding })
      await event(40, { type: "task.reported", report: { id: "before", taskKey: "scan", sessionId: "ses_watch",
        outcome: "completed", summary: "Before", delivery: "coordinator-readout" } })
      await event(50, { type: "mission.control-requested", action: "stop" })
      await event(60, { type: "task.reported", report: { id: "late", taskKey: "scan", sessionId: "ses_worker",
        outcome: "failed", summary: "Late", late: true, delivery: "native-return", nativeCall: binding } })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 100)
      const store = new MissionStoreV3(storage, project, directory)
      const { workerOrder: _, workerExecution: _execution, ...fresh } = (await store.get(id))!
      const restart = mode.startsWith("restart")
      const old = { ...fresh.nodes[0]!, status: "failed", summary: mode === "edited" ? "New" : "Late", updatedAt: 60,
        ...(mode === "restart reassigned" ? { sessionID: "ses_other", updatedAt: 150, title: "Reassigned" } : {}),
        ...(mode === "restart blocked" ? { status: "blocked", updatedAt: 150 } : {}),
        ...(mode === "restart same" ? { summaryStatus: "failed", updatedAt: 150 } : {}),
        ...(mode === "restart replaced" ? { id: "tsk_new", createdAt: 120, updatedAt: 150 } : {}) }
      const reports = fresh.reports.map(({ late, ...r }) => mode === "changed readout" && !late ? { ...r, evidence: ["edit"] } : r)
      const runs = [{ id: "run_new", startedAt: 120, status: "running", trigger: "manual" }]
      await storage.set(`missions-v3/${token}/${id}`, { ...fresh, nodes: [old], reports,
        ...(restart ? { status: "running", runs, launches: 1, revision: 3, updatedAt: 150 } : {}) } as Schema.Json)
      await storage.set(`missions-v3/${token}/_repaired_v2`, { version: 3, repairedAt: 100, missionIDs: [] })
      if (mode === "unmarked") forgetRepair(storage)
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 200)
      const saved = (await store.get(id))!
      if (restart) {
        assert.deepEqual([saved.status, saved.runs, saved.launches], ["running", runs, 1])
        assert.equal(saved.workerExecution, undefined)
        assert.equal(saved.workerOrder, undefined)
        const ambiguous = mode === "restart reassigned" || mode === "restart blocked"
        assert.deepEqual(saved.reports, ambiguous ? [fresh.reports[0], reports[1]] : fresh.reports)
        assert.deepEqual(saved.nodes, [mode === "restart" ? { ...old, summary: "Before" } : old])
        return
      }
      if (mode === "edited" || mode === "changed readout") return assert.deepEqual(saved.nodes[0], old)
      assert.deepEqual(saved.nodes, fresh.nodes)
      assert.deepEqual(saved.reports, fresh.reports)
    })
  }

  for (const source of ["initial", "marked", "unmarked", "edited", "reassigned", "same", "changed report", "finished"]) {
    it(`withdraws only proven open work from a stopped v2 journal (${source})`, async () => {
      const storage = createMemoryStorage()
      const event = (createdAt: number, fields: Record<string, Schema.Json>) =>
        storage.set(`${journal}/${createdAt}`, { version: 1, missionID: id, projectID: project, createdAt, ...fields })
      await event(10, { type: "mission.created", title: "Work", objective: "Check", coordinator: { sessionID: "ses_watch" } })
      const keys = ["scan", "ready", "waiting", "completed", "failed", "blocked"]
      for (const [i, key] of keys.entries()) {
        await event(20 + i, { type: "task.created", task: { key, title: key, blockedBy: key === "waiting" ? ["scan"] : [] } })
      }
      await event(30, { type: "task.dispatching", taskKey: "scan", actor: { sessionID: "ses_worker" } })
      for (const [i, outcome] of ["completed", "failed", "blocked"].entries()) {
        await event(40 + i, { type: "task.reported", report: { taskKey: outcome, outcome, summary: outcome } })
      }
      if (source === "finished") await event(49, { type: "mission.finished", outcome: "completed" })
      await event(50, { type: "mission.control-requested", action: "stop" })
      await event(60, { type: "task.reported", report: {
        id: "rpt_late", taskKey: "scan", sessionId: "ses_worker", outcome: "completed", summary: "Late", late: true,
      } })
      await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 100)
      const store = new MissionStoreV3(storage, project, directory)
      const fresh = (await store.get(id))!
      if (source === "finished") {
        assert.equal(fresh.status, "completed")
        return
      }
      const task = fresh.nodes[0]!
      const previous = { ...task, status: "completed", summary: "Late", updatedAt: 60,
        ...(source === "edited" ? { summary: "New", updatedAt: 150 } : {}),
        ...(["reassigned", "same"].includes(source) ? { sessionID: "ses_other", updatedAt: 150 } : {}),
        ...(source === "same" ? { summaryStatus: "completed" } : {}) }
      if (source !== "initial") {
        const reports = fresh.reports.map(({ late, ...r }) => source === "changed report" && late ? { ...r, evidence: ["edit"] } : r)
        const key = `missions-v3/${token}`
        const nodes = [previous, ...fresh.nodes.slice(1, 3).map(n => ({ ...n, status: "ready" })), ...fresh.nodes.slice(3)]
        const { workerOrder: _, workerExecution: _execution, ...old } = fresh
        await storage.set(`${key}/${id}`, { ...old, nodes, reports } as Schema.Json)
        await storage.set(`${key}/_repaired_v2`, { version: 3, repairedAt: 100, missionIDs: [] })
        if (source === "unmarked") forgetRepair(storage)
        await migrateLegacyMissionsV2ToV3(storage, project, directory, () => 200)
      }
      const saved = (await store.get(id))!
      assert.equal(saved.status, "stopped")
      if (source === "reassigned" || source === "same") {
        assert.deepEqual(saved.nodes[0], previous)
        assert.deepEqual(saved.reports.filter(r => r.nodeKey === "scan").map(r => [r.sessionID, r.summary, r.late]),
          [["ses_worker", "Late", source === "same" ? true : undefined]])
        return
      }
      if (["edited", "changed report"].includes(source)) {
        assert.deepEqual(saved.nodes[0], previous)
        return
      }
      assert.deepEqual(saved.nodes.map(n => n.status), ["cancelled", "cancelled", "cancelled", "completed", "failed", "blocked"])
      assert.equal(saved.nodes[0]?.sessionID, "ses_worker")
      assert.equal(saved.nodes[0]?.summary, undefined)
      assert.deepEqual(saved.reports.filter(r => r.nodeKey === "scan").map(r => [r.summary, r.late]), [["Late", true]])
    })
  }

  it("does not make a dispatched worker ready again on a progress report", async () => {
    const storage = createMemoryStorage()
    await storage.set(`${journal}/1`, { type: "mission.created", createdAt: 10, title: "Work", objective: "Check" })
    await storage.set(`${journal}/2`, { type: "task.created", createdAt: 20, task: { key: "scan", title: "Scan" } })
    await storage.set(`${journal}/3`, { type: "task.dispatching", createdAt: 30, taskKey: "scan", actor: { sessionID: "ses_worker" } })
    await storage.set(`${journal}/4`, {
      type: "task.reported", createdAt: 40,
      report: { taskKey: "scan", sessionId: "ses_worker", outcome: "progress", summary: "Half done" },
    })
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    const doc = await new MissionStoreV3(storage, project, directory).get(id)
    assert.equal(doc?.reports[0]?.outcome, "progress")
    assert.equal(doc?.nodes[0]?.sessionID, "ses_worker")
    assert.equal(doc?.nodes[0]?.status, "running")
  })

  it("routes an implicit report to the live schedule when an older Mission used the same conversation", async () => {
    const storage = createMemoryStorage()
    await storage.set(document, {
      id, state: "running", createdAt: 200,
      configuration: { ...configuration, launch: { when: [cron] } },
    })
    await storage.set(`codenomad-missions/documents-v1/project/${token}/missions/msn_old`, {
      id: "msn_old", state: "finished", createdAt: 100, configuration: { ...configuration, title: "Older" },
    })
    const h = await createMockPluginHarness({ storageData: storage.data, skipStartupReconcile: true })
    try {
      const m: MissionDocV3 = (await h.callRpc("get", { missionID: id })).mission
      const tick = await h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: m.schedules[0]!.id }, m.sessionID!)
      assert.equal(tick.outcome, "fired")
      const result = await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, m.sessionID!)
      const current = (await h.callRpc("get", { missionID: id })).mission
      assert.deepEqual([result.mission.id, current.status, current.runs.at(-1)?.status], [id, "idle", "completed"])
    } finally {
      await h.dispose()
    }
  })

  it("does not leave a child attached to a full parent whose plan has no link to it", async () => {
    const storage = createMemoryStorage()
    await storage.set(`${journal}/1`, { type: "mission.created", createdAt: 10, title: "Parent", objective: "Work" })
    for (let i = 0; i < MISSION_MAX_NODES; i++) {
      await storage.set(`${journal}/task_${i}`, {
        type: "task.created", createdAt: 20 + i, task: { key: `task_${i}`, title: `Task ${i}` },
      })
    }
    await storage.set(`codenomad-missions/v2/${token}/msn_child/1`, {
      type: "mission.created", createdAt: 30 + MISSION_MAX_NODES, title: "Child", objective: "Check", preparedBy: { missionID: id },
    })
    await migrateLegacyMissionsV2ToV3(storage, project, directory)
    const store = new MissionStoreV3(storage, project, directory)
    const parent = await store.get(id), child = await store.get("msn_child")
    assert.ok(parent && child)
    assert.equal(parent.nodes.filter(n => n.kind === "task").length, MISSION_MAX_NODES)
    assert.deepEqual([child.parentID, child.rootID, child.autoReport], [null, child.id, false])
  })
})

describe("recoverGlobalProjectMissions (folder that lost the `global` project ID)", () => {
  const canonical = "E:\\Work\\NoGitFolder"
  const projectID = "e5710e90c99a6478297213e4cac227828b602b5f"
  const created = (missionID: string, at: number, title: string) => ({
    version: 1, id: `evt_${missionID}`, missionID, projectID: "global", type: "mission.created", createdAt: at,
    projectCanonical: canonical, title, objective: title, template: "custom",
    coordinator: { sessionID: `ses_${missionID}`, title, location: { directory: canonical } },
  })

  it("converts v2 history kept under `global` after the new ID was already migrated empty, once", async () => {
    const storage = createMemoryStorage()
    const journal = `codenomad-missions/v2/${projectTokenFor("global", canonical)}`
    await storage.set(`${journal}/msn_kept/evt_1`, created("msn_kept", 1000, "Kept"))
    await storage.set(`${journal}/msn_gone/evt_1`, created("msn_gone", 1000, "Gone"))
    await storage.set(`${journal}/msn_gone/evt_2`, {
      version: 1, id: "evt_gone_2", missionID: "msn_gone", projectID: "global", type: "mission.deleted", createdAt: 2000,
    })

    assert.equal((await migrateLegacyMissionsV2ToV3(storage, projectID, canonical, () => 5000)).migrated, 0)
    const report = await recoverGlobalProjectMissions(storage, projectID, canonical, () => 5000)
    assert.deepEqual(report.missionIDs, ["msn_kept"])

    const store = new MissionStoreV3(storage, projectID, canonical)
    assert.deepEqual((await store.list()).map(d => [d.id, d.projectID]), [["msn_kept", projectID]])

    await store.remove("msn_kept")
    assert.equal((await recoverGlobalProjectMissions(storage, projectID, canonical, () => 6000)).skipped, true)
    assert.equal(await store.get("msn_kept"), undefined)
  })

  it("adopts this folder's `global` calendar, never another folder's", async () => {
    const storage = createMemoryStorage()
    const calendar = (id: string, directory: string) => ({
      id: Automation.ID.make(id), projectID: ProjectID.make("global"), directory,
      sessionID: Session.ID.make(`ses_cn_schedule_calendar_${projectTokenFor("global", directory)}`),
      name: id, status: "active" as const, tz: "UTC", trigger: { type: "cron" as const, cron: "0 9 * * *" },
      action: {
        type: "code" as const,
        code: "return { state: { last: await tools.codenomad.mission_calendar_run(args) } }",
        args: { calendar: `cal_${id}`, title: id },
      },
    })
    const automations = [calendar("aut_mine", canonical), calendar("aut_other", "E:\\Work\\OtherFolder")]
    const report = await recoverGlobalProjectMissions(storage, projectID, canonical, () => 5000, async () => automations)
    const docs = await new MissionStoreV3(storage, projectID, canonical).list()
    assert.deepEqual(docs.map(d => d.title), ["aut_mine"])
    assert.deepEqual(report.missionIDs, docs.map(d => d.id))
  })

  it("moves v3 documents migrated under `global` without overwriting current ones", async () => {
    const storage = createMemoryStorage()
    const doc = (id: string, owner: string, title: string, createdAt: number): MissionDocV3 => ({
      version: MISSION_V3_VERSION, id, projectID: owner, projectCanonical: canonical, parentID: null, rootID: id,
      title, objective: title, template: "custom", status: "idle", autoReport: false,
      nodes: [], schedules: [], runs: [], reports: [], revision: 1, createdAt, updatedAt: createdAt,
    })
    await new MissionStoreV3(storage, "global", canonical).create(doc("msn_old", "global", "Old", 1000))
    await new MissionStoreV3(storage, "global", canonical).create(doc("msn_both", "global", "Stale", 1500))
    await storage.set(missionMigratedKey(projectTokenFor("global", canonical)), { version: 3 })
    const store = new MissionStoreV3(storage, projectID, canonical)
    await store.create(doc("msn_both", projectID, "Current", 3000))

    const report = await recoverGlobalProjectMissions(storage, projectID, canonical, () => 4000)
    assert.deepEqual(report.missionIDs, ["msn_old"])
    const docs = await store.list()
    assert.deepEqual(docs.map(d => [d.id, d.title, d.projectID]), [["msn_old", "Old", projectID], ["msn_both", "Current", projectID]])
  })
})
