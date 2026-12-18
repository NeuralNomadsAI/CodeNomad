import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { Automation } from "@opencode/schema/automation"
import { ProjectID } from "@opencode/schema/project-id"
import { Session } from "@opencode/schema/session"
import type { Schema } from "effect"
import { migrateLegacyMissionsV2ToV3, recoverGlobalProjectMissions } from "./migrate"
import { MISSION_MAX_REPORTS, MISSION_V3_VERSION, missionMigratedKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMemoryStorage, forgetRepair } from "./test-migrate"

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
