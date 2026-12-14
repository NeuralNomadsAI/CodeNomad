import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { missionDocKey, projectTokenFor, type MissionDocV3, type MissionNodeV3 } from "./schema"
import { createMockPluginHarness, harnessStore, waitUntil } from "./test-harness"

const brief = { title: "Check", objective: "Verify parent link coherence" }

function findLink(doc: MissionDocV3, childID: string) {
  return doc.nodes.find((n): n is Extract<MissionNodeV3, { kind: "mission" }> =>
    n.kind === "mission" && n.childMissionID === childID)
}

function findTask(doc: MissionDocV3, key: string) {
  return doc.nodes.find((n): n is Extract<MissionNodeV3, { kind: "task" }> =>
    n.kind === "task" && n.key === key)
}

describe("parent link coherence with terminal sub-Mission pass", () => {
  for (const parentStatus of ["completed", "running"] as const) {
    for (const autoReport of [true, false]) {
      it(`restores terminal link without read writes and on startup (${parentStatus} parent, autoReport: ${autoReport})`, async () => {
        let clock = 1_760_000_000_000
        const now = () => (clock += 100)
        const h = await createMockPluginHarness({ skipStartupReconcile: true, now })
        try {
          const parent: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Coordinate" })
          const other: MissionDocV3 = await h.callRpc("create", { title: "Other", objective: "Unrelated coordinator" })
          const adoptedSid = "ses_adopted_child"
          h.sessions.set(adoptedSid, { id: adoptedSid, projectID: parent.projectID, title: "Adopted" })

          await h.callTool("mission_task", {
            action: "create", key: "prep", title: "Prep", status: "running", sessionID: "ses_prep",
          }, parent.sessionID!)
          await h.callTool("mission_report", {
            taskKey: "prep", outcome: "completed", summary: "Prep done",
          }, parent.sessionID!)

          const child: MissionDocV3 = await h.callRpc("create", {
            parentID: parent.id, title: "Adopted child", objective: "Finish once",
            sessionID: adoptedSid, start: true, autoReport,
          })
          assert.equal(child.autonomy, undefined)
          assert.deepEqual(child.schedules, [])

          await h.callTool("mission_report", {
            outcome: "completed", summary: "Terminal conclusion",
          }, adoptedSid)
          if (parentStatus === "completed") {
            await h.callTool("mission_report", {
              outcome: "completed", summary: "Parent done",
            }, parent.sessionID!)
          }

          const token = projectTokenFor(parent.projectID, parent.projectCanonical)
          const parentKey = missionDocKey(token, parent.id)
          const childKey = missionDocKey(token, child.id)
          const storedChild = structuredClone(h.storageData.get(childKey)) as MissionDocV3
          const storedParent = structuredClone(h.storageData.get(parentKey)) as MissionDocV3
          const terminalEndedAt = storedChild.runs[0]!.endedAt!
          const lateAt = terminalEndedAt + 5_000

          // Synthetic historical pollution: single completed pass with real run.summary,
          // while child.summary and the parent link carry a late out-of-pass progress report.
          const pollutedChild: MissionDocV3 = {
            ...storedChild,
            summary: "Late progress from another session",
            updatedAt: lateAt,
            reports: [
              ...storedChild.reports,
              {
                id: "rpt_late_historical",
                sessionID: other.sessionID!,
                outcome: "progress",
                summary: "Late progress from another session",
                evidence: [],
                next: [],
                createdAt: lateAt,
              },
            ],
          }
          const pollutedParent: MissionDocV3 = {
            ...storedParent,
            updatedAt: lateAt,
            nodes: storedParent.nodes.map(n =>
              n.kind === "mission" && n.childMissionID === child.id
                ? { ...n, status: "running", summary: "Late progress from another session", updatedAt: lateAt }
                : n),
          }
          h.storageData.set(childKey, pollutedChild as any)
          h.storageData.set(parentKey, pollutedParent as any)

          const expectedSummary = autoReport ? "Terminal conclusion" : undefined
          const otherKey = missionDocKey(token, other.id)

          // 1. Read paths (including panel rpc.document and child.summary) project the real terminal conclusion without any storage writes.
          const { set, get, scan } = h.ctx.storage
          let writes = 0, scans = 0
          const readKeys: string[] = []
          Object.assign(h.ctx.storage, {
            set: (...args: Parameters<typeof set>) => {
              writes++
              return set(...args)
            },
            get: (key: string) => {
              readKeys.push(key)
              return get(key)
            },
            scan: (input: Parameters<typeof scan>[0]) => {
              scans++
              return scan(input)
            },
          })
          try {
            const panelParent: MissionDocV3 = (await h.callRpc("document", { missionID: parent.id, panel: true })).mission
            const panelLink = findLink(panelParent, child.id)!
            assert.deepEqual([panelLink.status, panelLink.summary, panelLink.updatedAt],
              ["completed", expectedSummary, terminalEndedAt])
            assert.equal(scans, 0)
            assert.equal(readKeys.includes(parentKey), true)
            assert.equal(readKeys.includes(childKey), true)
            assert.equal(readKeys.includes(otherKey), false)

            readKeys.length = 0
            const panelChild: MissionDocV3 = (await h.callRpc("document", { missionID: child.id, panel: true })).mission
            assert.equal(panelChild.summary, "Terminal conclusion")
            assert.equal(scans, 0)
            assert.deepEqual(readKeys, [childKey])

            const treeView = await h.callRpc("get", { missionID: parent.id })
            const treeLink = findLink(treeView.mission, child.id)!
            assert.deepEqual([treeLink.status, treeLink.summary, treeLink.updatedAt],
              ["completed", expectedSummary, terminalEndedAt])
            assert.equal(treeView.tree.find((d: MissionDocV3) => d.id === child.id)?.summary, "Terminal conclusion")

            const listView = await h.callRpc("list")
            const listedParent = listView.missions.find((item: { mission: MissionDocV3 }) => item.mission.id === parent.id)!.mission
            const listedChild = listView.missions.find((item: { mission: MissionDocV3 }) => item.mission.id === child.id)!.mission
            const listLink = findLink(listedParent, child.id)!
            assert.deepEqual([listLink.status, listLink.summary, listLink.updatedAt],
              ["completed", expectedSummary, terminalEndedAt])
            assert.equal(listedChild.summary, "Terminal conclusion")

            const toolRead = await h.callTool("mission_read", { missionID: parent.id }, parent.sessionID!)
            const toolLink = findLink(toolRead.mission, child.id)!
            assert.deepEqual([toolLink.status, toolLink.summary, toolLink.updatedAt],
              ["completed", expectedSummary, terminalEndedAt])

            const ctxView = await new MissionRuntimeV3(h.ctx, harnessStore(h, parent), { now }).resolveSessionContext(parent.sessionID!)
            assert.equal(ctxView.snippet?.includes("[mission:completed]"), true)
            assert.equal(ctxView.snippet?.includes("[mission:running]"), false)
            assert.equal(ctxView.snippet?.includes("Late progress from another session"), false)

            const prepTask = findTask(treeView.mission, "prep")!
            assert.deepEqual([prepTask.status, prepTask.summary, prepTask.summaryStatus],
              ["completed", "Prep done", "completed"])
            assert.equal(writes, 0)
            // Storage itself remains untouched by reads.
            assert.equal(findLink(h.storageData.get(parentKey) as unknown as MissionDocV3, child.id)!.status, "running")
            assert.equal((h.storageData.get(childKey) as unknown as MissionDocV3).summary, "Late progress from another session")
          } finally {
            Object.assign(h.ctx.storage, { set, get, scan })
          }

          // 2. Startup reconciliation durably repairs both the drifted parent link and polluted child.summary from lastAdmittedRun.
          const store = harnessStore(h, parent)
          const firstCount = await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 })
          assert.equal(firstCount >= 1, true)
          const rawRepairedParent = h.storageData.get(parentKey) as unknown as MissionDocV3
          const rawRepairedChild = h.storageData.get(childKey) as unknown as MissionDocV3
          const rawRepairedLink = findLink(rawRepairedParent, child.id)!
          assert.deepEqual([rawRepairedLink.status, rawRepairedLink.summary, rawRepairedLink.updatedAt],
            ["completed", expectedSummary, terminalEndedAt])
          assert.equal(rawRepairedChild.summary, "Terminal conclusion")
          const repairedDoc: MissionDocV3 = (await h.callRpc("document", { missionID: parent.id })).mission
          const repairedChild: MissionDocV3 = (await h.callRpc("document", { missionID: child.id })).mission
          assert.equal(repairedChild.summary, "Terminal conclusion")
          const repairedTask = findTask(repairedDoc, "prep")!
          assert.deepEqual([repairedTask.status, repairedTask.summary, repairedTask.summaryStatus],
            ["completed", "Prep done", "completed"])

          // A second startup pass is a no-op once coherent (zero writes, does not bump revision).
          const revAfterRepair = repairedDoc.revision
          const childRevAfterRepair = repairedChild.revision
          writes = 0
          Object.assign(h.ctx.storage, {
            set: (...args: Parameters<typeof set>) => {
              writes++
              return set(...args)
            },
          })
          try {
            const secondCount = await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 })
            assert.equal(secondCount, 0)
            assert.equal(writes, 0)
          } finally {
            Object.assign(h.ctx.storage, { set })
          }
          assert.equal((await h.callRpc("document", { missionID: parent.id })).mission.revision, revAfterRepair)
          assert.equal((await h.callRpc("document", { missionID: child.id })).mission.revision, childRevAfterRepair)

          // 3. A new out-of-pass progress report from another session neither reopens nor overwrites child.summary or the link.
          const lateResult = await h.callTool("mission_report", {
            missionID: child.id, outcome: "progress", summary: "Another late progress",
          }, other.sessionID!)
          assert.equal(lateResult.notifiedParent, false)
          const childAfterLate: MissionDocV3 = (await h.callRpc("document", { missionID: child.id })).mission
          const parentAfterLate: MissionDocV3 = (await h.callRpc("document", { missionID: parent.id })).mission
          assert.equal(childAfterLate.status, "completed")
          assert.equal(childAfterLate.summary, "Terminal conclusion")
          assert.equal(childAfterLate.reports.at(-1)?.summary, "Another late progress")
          assert.equal(parentAfterLate.revision, revAfterRepair)
          const linkAfterLate = findLink(parentAfterLate, child.id)!
          assert.deepEqual([linkAfterLate.status, linkAfterLate.summary, linkAfterLate.updatedAt],
            ["completed", expectedSummary, terminalEndedAt])
        } finally {
          await h.dispose()
        }
      })
    }
  }

  it("preserves legitimate new admissions, pause/resume, and task reports", async () => {
    let clock = 1_760_000_000_000
    const now = () => (clock += 100)
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", { ...brief })
      const adoptedSid = "ses_adopted_relaunch"
      h.sessions.set(adoptedSid, { id: adoptedSid, projectID: parent.projectID, title: "Adopted" })
      const child: MissionDocV3 = await h.callRpc("create", {
        parentID: parent.id, title: "Adopted child", objective: "First pass",
        sessionID: adoptedSid, start: true, autoReport: true,
      })

      // Active task report + late report on a cancelled task stay unaffected.
      h.sessions.set("ses_worker", { id: "ses_worker", projectID: parent.projectID, title: "Worker" })
      await h.callTool("mission_task", {
        action: "create", key: "work", title: "Work", status: "running", sessionID: "ses_worker",
      }, parent.sessionID!)
      await h.callTool("mission_report", { outcome: "progress", summary: "Working" }, "ses_worker")
      await h.callTool("mission_report", { outcome: "completed", summary: "Work done" }, "ses_worker")
      await h.callTool("mission_task", {
        action: "create", key: "drop", title: "Drop", status: "running",
      }, parent.sessionID!)
      await h.callTool("mission_task", {
        action: "update", key: "drop", summary: "Before cancel", status: "cancelled",
      }, parent.sessionID!)
      const lateTask = await h.callTool("mission_report", {
        taskKey: "drop", outcome: "progress", summary: "Late task progress",
      }, parent.sessionID!)
      assert.equal(lateTask.report.late, true)

      // Finish pass 1 of child, then start a legitimate pass 2.
      await h.callTool("mission_report", { outcome: "completed", summary: "Pass 1 done" }, adoptedSid)
      await h.callRpc("control", { missionID: child.id, action: "start" })

      const runningTree = await h.callRpc("get", { missionID: parent.id })
      assert.equal(findLink(runningTree.mission, child.id)?.status, "running")
      assert.equal((await h.callRpc("document", { missionID: child.id })).mission.runs.length, 2)

      // Pause and resume the active pass: child and parent link return to running.
      await h.callRpc("control", { missionID: child.id, action: "pause" })
      assert.equal(findLink((await h.callRpc("get", { missionID: parent.id })).mission, child.id)?.status, "blocked")
      await h.callRpc("control", { missionID: child.id, action: "resume" })
      assert.equal(findLink((await h.callRpc("get", { missionID: parent.id })).mission, child.id)?.status, "running")

      // Complete pass 2 and verify both parent link, child summary and parent tasks reflect exact outcomes.
      await h.callTool("mission_report", { outcome: "completed", summary: "Pass 2 done" }, adoptedSid)
      const settledTree = await h.callRpc("get", { missionID: parent.id })
      const finalLink = findLink(settledTree.mission, child.id)!
      assert.deepEqual([finalLink.status, finalLink.summary], ["completed", "Pass 2 done"])
      const finalChild: MissionDocV3 = (await h.callRpc("document", { missionID: child.id, panel: true })).mission
      assert.deepEqual([finalChild.status, finalChild.summary], ["completed", "Pass 2 done"])
      const store = harnessStore(h, parent)
      const revBefore = settledTree.mission.revision
      assert.equal(await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 }), 0)
      assert.equal((await h.callRpc("document", { missionID: parent.id })).mission.revision, revBefore)
      const workTask = findTask(settledTree.mission, "work")!
      const dropTask = findTask(settledTree.mission, "drop")!
      assert.deepEqual([workTask.status, workTask.summary, workTask.summaryStatus], ["completed", "Work done", "completed"])
      assert.deepEqual([dropTask.status, dropTask.summary], ["cancelled", "Before cancel"])
    } finally {
      await h.dispose()
    }
  })

  it("reads only open direct sub-Mission children by key on rpc.document without scan, recursion, or terminal re-reads", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", brief)
      const other: MissionDocV3 = await h.callRpc("create", { title: "Other", objective: "Unrelated" })
      const doneSibling: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Settled", objective: "Already done" })
      const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Child", objective: "Level 1" })
      const grandchild: MissionDocV3 = await h.callRpc("create", { parentID: child.id, title: "Grandchild", objective: "Level 2" })
      await h.callTool("mission_task", { action: "create", key: "t1", title: "Task 1", status: "completed" }, parent.sessionID!)
      await h.callTool("mission_report", { outcome: "completed", summary: "Settled done" }, doneSibling.sessionID!)
      await h.callTool("mission_report", { outcome: "completed", summary: "Grandchild done" }, grandchild.sessionID!)
      await h.callTool("mission_report", { outcome: "completed", summary: "Child done" }, child.sessionID!)

      const token = projectTokenFor(parent.projectID, parent.projectCanonical)
      const parentKey = missionDocKey(token, parent.id)
      const siblingKey = missionDocKey(token, doneSibling.id)
      const childKey = missionDocKey(token, child.id)
      const grandchildKey = missionDocKey(token, grandchild.id)
      const otherKey = missionDocKey(token, other.id)
      const storedParent = structuredClone(h.storageData.get(parentKey)) as MissionDocV3
      h.storageData.set(parentKey, {
        ...storedParent,
        nodes: storedParent.nodes.map(n =>
          n.kind === "mission" && n.childMissionID === child.id
            ? { ...n, status: "running", summary: "Late progress" }
            : n),
      } as any)

      let scans = 0
      const readKeys: string[] = []
      const { scan, get } = h.ctx.storage
      Object.assign(h.ctx.storage, {
        scan: (input: Parameters<typeof scan>[0]) => { scans++; return scan(input) },
        get: (key: string) => { readKeys.push(key); return get(key) },
      })
      try {
        const panelDoc: MissionDocV3 = (await h.callRpc("document", { missionID: parent.id, panel: true })).mission
        assert.deepEqual([findLink(panelDoc, child.id)?.status, findLink(panelDoc, child.id)?.summary], ["completed", "Child done"])
        assert.deepEqual([findLink(panelDoc, doneSibling.id)?.status, findLink(panelDoc, doneSibling.id)?.summary], ["completed", "Settled done"])
        assert.equal(scans, 0)
        // Reads only the parent and its open (non-terminal) direct sub-Mission; skips already-terminal sibling, grandchild, and unrelated missions.
        assert.deepEqual(readKeys, [parentKey, childKey])
        assert.equal(readKeys.includes(siblingKey), false)
        assert.equal(readKeys.includes(grandchildKey), false)
        assert.equal(readKeys.includes(otherKey), false)

        readKeys.length = 0
        await h.callRpc("document", { missionID: parent.id, compact: true })
        assert.equal(scans, 0)
        assert.deepEqual(readKeys, [parentKey])
      } finally {
        Object.assign(h.ctx.storage, { scan, get })
      }

      // After repair settles all links, rpc.document performs zero child reads.
      await new MissionRuntimeV3(h.ctx, harnessStore(h, parent)).reconcileStartup({ retryDelayMs: 0 })
      readKeys.length = 0
      Object.assign(h.ctx.storage, {
        scan: (input: Parameters<typeof scan>[0]) => { scans++; return scan(input) },
        get: (key: string) => { readKeys.push(key); return get(key) },
      })
      try {
        await h.callRpc("document", { missionID: parent.id, panel: true })
        assert.equal(scans, 0)
        assert.deepEqual(readKeys, [parentKey])
      } finally {
        Object.assign(h.ctx.storage, { scan, get })
      }
    } finally {
      await h.dispose()
    }
  })

  it("avoids double inventory on targeted readTree and skips parent reads for coherent terminal children on startup", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", brief)
      const store = harnessStore(h, parent)
      const parentKey = missionDocKey(store.projectToken, parent.id)
      let scans = 0, parentGets = 0, writes = 0
      const { scan, get, set } = h.ctx.storage
      const measureStartup = async () => {
        parentGets = 0
        writes = 0
        await new MissionRuntimeV3(h.ctx, store).reconcileStartup({ retryDelayMs: 0, maxUnavailableRetries: 0 })
        return { parentGets, writes }
      }
      Object.assign(h.ctx.storage, {
        scan: (input: Parameters<typeof scan>[0]) => {
          scans++
          return scan(input)
        },
        get: (key: string) => {
          if (key === parentKey) parentGets++
          return get(key)
        },
        set: (...args: Parameters<typeof set>) => {
          writes++
          return set(...args)
        },
      })
      try {
        // Baseline: startup with parent alone (startupInventory listUnlocked + parent's own reconcileMissionLocked).
        const baseline = await measureStartup()
        assert.equal(baseline.writes, 0)

        const childA: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "A", objective: "Child A" })
        const childB: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "B", objective: "Child B" })
        await h.callTool("mission_report", { outcome: "completed", summary: "Done A" }, childA.sessionID!)
        await h.callTool("mission_report", { outcome: "completed", summary: "Done B" }, childB.sessionID!)

        scans = 0
        await h.callRpc("get", { missionID: parent.id })
        assert.equal(scans, 1)

        // Adding coherent terminal children adds zero incremental parentKey reads and zero writes on startup.
        const withChildren = await measureStartup()
        assert.equal(withChildren.parentGets, baseline.parentGets)
        assert.equal(withChildren.writes, 0)
      } finally {
        Object.assign(h.ctx.storage, { scan, get, set })
      }
    } finally {
      await h.dispose()
    }
  })

  it("retries terminal repair on transient read unavailability and isolates persistent outages", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", brief)
      const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, ...brief })
      const sibling: MissionDocV3 = await h.callRpc("create", { title: "Root", objective: "Independent" })
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID!)
      await h.callTool("mission_report", { outcome: "completed", summary: "Root done" }, sibling.sessionID!)
      const store = harnessStore(h, parent)
      const parentKey = missionDocKey(store.projectToken, parent.id)
      const childKey = missionDocKey(store.projectToken, child.id)
      const siblingKey = missionDocKey(store.projectToken, sibling.id)

      const storedParent = structuredClone(h.storageData.get(parentKey)) as MissionDocV3
      const storedChild = structuredClone(h.storageData.get(childKey)) as MissionDocV3
      const storedSibling = structuredClone(h.storageData.get(siblingKey)) as MissionDocV3
      const childLateAt = (storedChild.runs[0]!.endedAt ?? storedChild.updatedAt) + 1_000
      const siblingLateAt = (storedSibling.runs[0]!.endedAt ?? storedSibling.updatedAt) + 1_000
      h.storageData.set(childKey, {
        ...storedChild,
        summary: "Stale progress",
        reports: [...storedChild.reports, {
          id: "rpt_stale_child", sessionID: sibling.sessionID!, outcome: "progress",
          summary: "Stale progress", evidence: [], next: [], createdAt: childLateAt,
        }],
      } as any)
      h.storageData.set(parentKey, {
        ...storedParent,
        nodes: storedParent.nodes.map(n =>
          n.kind === "mission" && n.childMissionID === child.id ? { ...n, status: "running", summary: "Stale progress" } : n),
      } as any)
      h.storageData.set(siblingKey, {
        ...storedSibling,
        summary: "Stale root progress",
        reports: [...storedSibling.reports, {
          id: "rpt_stale_root", sessionID: parent.sessionID!, outcome: "progress",
          summary: "Stale root progress", evidence: [], next: [], createdAt: siblingLateAt,
        }],
      } as any)

      const { get } = h.ctx.storage
      // 1. Persistent outage stops after bounded retries without aborting unrelated Missions.
      Object.assign(h.ctx.storage, {
        get: (key: string) => key === parentKey ? Effect.fail(new Error("offline")) : get(key),
      })
      try {
        const isolated = await new MissionRuntimeV3(h.ctx, store).reconcileStartup({
          missionIDs: [child.id, sibling.id], retryDelayMs: 0, maxUnavailableRetries: 0,
        })
        assert.equal(isolated, 1)
        assert.equal((h.storageData.get(siblingKey) as unknown as MissionDocV3).summary, "Root done")
        assert.equal((h.storageData.get(childKey) as unknown as MissionDocV3).summary, "Stale progress")
      } finally {
        Object.assign(h.ctx.storage, { get })
      }

      // 2. Transient outage on pass 0 recovers on pass 1 within maxUnavailableRetries.
      let parentFailures = 2
      Object.assign(h.ctx.storage, {
        get: (key: string) => {
          if (key === parentKey && parentFailures > 0) {
            parentFailures--
            return Effect.fail(new Error("transient"))
          }
          return get(key)
        },
      })
      try {
        const recovered = await new MissionRuntimeV3(h.ctx, store).reconcileStartup({
          missionIDs: [child.id], retryDelayMs: 0, maxUnavailableRetries: 2,
        })
        assert.equal(recovered, 1)
        assert.equal(parentFailures, 0)
        assert.equal((h.storageData.get(childKey) as unknown as MissionDocV3).summary, "Done")
        const repairedLink = findLink(h.storageData.get(parentKey) as unknown as MissionDocV3, child.id)!
        assert.deepEqual([repairedLink.status, repairedLink.summary], ["completed", "Done"])
      } finally {
        Object.assign(h.ctx.storage, { get })
      }
    } finally {
      await h.dispose()
    }
  })

  it("never fabricates or overwrites goal.childResult when repairing a historical child link", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", brief)
      const childA: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "A", objective: "Old child" })
      const childB: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "B", objective: "Current child" })
      await h.callTool("mission_report", { outcome: "completed", summary: "A done" }, childA.sessionID!)

      const store = harnessStore(h, parent)
      const parentKey = missionDocKey(store.projectToken, parent.id)
      for (const existingResult of [undefined, childB.id] as const) {
        const storedParent = structuredClone(h.storageData.get(parentKey)) as MissionDocV3
        h.storageData.set(parentKey, {
          ...storedParent,
          goal: {
            goalID: "goal_parent", status: "paused", restartResumes: 0, updatedAt: storedParent.updatedAt,
            childWait: { sessionID: parent.sessionID!, runID: storedParent.runs[0]!.id, pausedAt: storedParent.updatedAt },
            ...(existingResult ? { childResult: existingResult } : {}),
          },
          nodes: storedParent.nodes.map(n =>
            n.kind === "mission" && n.childMissionID === childA.id
              ? { ...n, status: "running", summary: "Late A progress" }
              : n),
        } as any)

        const count = await new MissionRuntimeV3(h.ctx, store).reconcileStartup({
          missionIDs: [childA.id], retryDelayMs: 0,
        })
        assert.equal(count, 1)
        const after = h.storageData.get(parentKey) as unknown as MissionDocV3
        assert.deepEqual([findLink(after, childA.id)?.status, findLink(after, childA.id)?.summary], ["completed", "A done"])
        assert.equal(after.goal?.childResult, existingResult)
      }
    } finally {
      await h.dispose()
    }
  })

  it("only wakes an autonomous parent when an active link in its current wait becomes terminal", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", brief)
      const childA: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "A", objective: "Child A" })
      const childB: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "B", objective: "Child B" })
      await h.callTool("mission_report", { outcome: "completed", summary: "A done" }, childA.sessionID!)

      const store = harnessStore(h, parent)
      const parentKey = missionDocKey(store.projectToken, parent.id)
      const childAKey = missionDocKey(store.projectToken, childA.id)

      // 1. Parent waiting on B (A not in waiting): repairing A's active link must NOT wake parent.
      const baseParent = structuredClone(h.storageData.get(parentKey)) as MissionDocV3
      const setParent = (waiting: string[], linkAStatus: "running" | "completed") => {
        h.storageData.set(parentKey, {
          ...baseParent,
          status: "running",
          autonomy: { phase: "children", turns: 1, stalls: 0, attempts: 0, since: baseParent.updatedAt, waiting, tokens: 0, cost: 0 },
          nodes: baseParent.nodes.map(n =>
            n.kind === "mission" && n.childMissionID === childA.id
              ? { ...n, status: linkAStatus, summary: linkAStatus === "running" ? "Late A" : "A done" }
              : n),
        } as any)
      }

      setParent([childB.id], "running")
      const revA1 = (h.storageData.get(childAKey) as unknown as MissionDocV3).revision
      const offWait = await store.repairTerminal(childA.id, revA1, true)
      assert.equal(offWait.changed.length, 1)
      assert.equal(offWait.wokeParent, undefined)

      // 2. Link already terminal even when A is listed in waiting: no parent repair and no wake.
      setParent([childA.id], "completed")
      const alreadyDone = await store.repairTerminal(childA.id, revA1, true)
      assert.equal(alreadyDone.changed.length, 0)
      assert.equal(alreadyDone.wokeParent, undefined)

      // 3. Active link in parent's current waiting set transitions to terminal: reports wokeParent.
      setParent([childA.id], "running")
      const onWait = await store.repairTerminal(childA.id, revA1, true)
      assert.equal(onWait.changed.length, 1)
      assert.equal(onWait.wokeParent?.id, parent.id)
      const after = h.storageData.get(parentKey) as unknown as MissionDocV3
      assert.deepEqual([findLink(after, childA.id)?.status, findLink(after, childA.id)?.summary], ["completed", "A done"])
    } finally {
      await h.dispose()
    }
  })

  it("rechecks native childWait without fabricating childResult, respects live siblings, skips summary-only repairs, and wakes once on last child", async () => {
    let clock = 1_760_000_000_000
    const now = () => (clock += 100)
    const h = await createMockPluginHarness({ autonomous: false, skipStartupReconcile: true, now })
    try {
      const parentSid = "ses_native_parent"
      h.sessions.set(parentSid, { id: parentSid, title: "Parent", projectID: "prj_demo" })
      const parent: MissionDocV3 = await h.callRpc("create", { title: "Parent", objective: "Coordinate", sessionID: parentSid })
      const childA: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "A", objective: "Child A" })
      const childB: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "B", objective: "Child B" })
      await h.callTool("mission_report", { outcome: "completed", summary: "A done" }, childA.sessionID!)

      const store = harnessStore(h, parent)
      const parentKey = missionDocKey(store.projectToken, parent.id)
      const childAKey = missionDocKey(store.projectToken, childA.id)
      const resumeCommands = () => h.commands.filter(c => c.sessionID === parentSid && c.name === "goal" && c.text === "resume").length

      const installPausedWait = (linkAStatus: "running" | "completed") => {
        const pausedAt = now()
        const storedParent = structuredClone(h.storageData.get(parentKey)) as MissionDocV3
        h.goals.set(parentSid, {
          id: "goal_parent", objective: "Coordinate", status: "paused", reason: "Paused by the user",
          rounds: 1, maxRounds: 20, boot: "boot_1", updatedAt: pausedAt,
        })
        h.storageData.set(parentKey, {
          ...storedParent,
          goal: {
            goalID: "goal_parent", status: "paused", restartResumes: 0, updatedAt: pausedAt,
            childWait: { sessionID: parentSid, runID: storedParent.runs[0]!.id, pausedAt },
          },
          nodes: storedParent.nodes.map(n =>
            n.kind === "mission" && n.childMissionID === childA.id
              ? { ...n, status: linkAStatus, summary: linkAStatus === "running" ? "Late A progress" : "A done" }
              : n),
        } as any)
      }

      // 1. Sibling B is still active: repairing A's drifted active link must not wake parent or mint childResult.
      installPausedWait("running")
      assert.equal(await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 }), 1)
      await setImmediate()
      await setImmediate()
      const afterWithSibling = h.storageData.get(parentKey) as unknown as MissionDocV3
      assert.deepEqual([findLink(afterWithSibling, childA.id)?.status, findLink(afterWithSibling, childA.id)?.summary], ["completed", "A done"])
      assert.equal(afterWithSibling.goal?.childResult, undefined)
      assert.ok(afterWithSibling.goal?.childWait)
      assert.equal(h.goals.get(parentSid)?.status, "paused")
      assert.equal(resumeCommands(), 0)

      // 2. Summary-only repair on already-terminal child A must not wake parent even with no live siblings.
      // Completing B legitimately wakes the paused parent from phase 1; isolate counters per phase afterwards.
      await h.callTool("mission_report", { outcome: "completed", summary: "B done" }, childB.sessionID!)
      await waitUntil(() => h.goals.get(parentSid)?.status === "active", 600)
      await setImmediate()
      assert.equal(resumeCommands(), 1)

      installPausedWait("completed")
      const settledA = structuredClone(h.storageData.get(childAKey)) as MissionDocV3
      const lateAt = (settledA.runs[0]!.endedAt ?? settledA.updatedAt) + 5_000
      h.storageData.set(childAKey, {
        ...settledA,
        summary: "Late A summary",
        reports: [...settledA.reports, {
          id: "rpt_late_summary_only", sessionID: parentSid, outcome: "progress",
          summary: "Late A summary", evidence: [], next: [], createdAt: lateAt,
        }],
      } as any)
      const parentRevBeforeSummaryOnly = (h.storageData.get(parentKey) as unknown as MissionDocV3).revision
      const resumesBeforeSummaryOnly = resumeCommands()
      assert.equal(await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ missionIDs: [childA.id], retryDelayMs: 0 }), 1)
      await setImmediate()
      await setImmediate()
      assert.equal((h.storageData.get(childAKey) as unknown as MissionDocV3).summary, "A done")
      assert.equal((h.storageData.get(parentKey) as unknown as MissionDocV3).revision, parentRevBeforeSummaryOnly)
      assert.equal(h.goals.get(parentSid)?.status, "paused")
      assert.equal(resumeCommands() - resumesBeforeSummaryOnly, 0)

      // 3. Last active child: active->terminal repair wakes parent once via recheckChildWait without duplicating sends.
      installPausedWait("running")
      const resumesBeforeTargeted = resumeCommands()
      assert.equal(await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ missionIDs: [childA.id], retryDelayMs: 0 }), 1)
      await waitUntil(() => h.goals.get(parentSid)?.status === "active", 600)
      await setImmediate()
      const afterWake = h.storageData.get(parentKey) as unknown as MissionDocV3
      assert.deepEqual([findLink(afterWake, childA.id)?.status, findLink(afterWake, childA.id)?.summary], ["completed", "A done"])
      assert.equal(afterWake.goal?.childResult, undefined)
      assert.equal(afterWake.goal?.childWait, undefined)
      assert.equal(resumeCommands() - resumesBeforeTargeted, 1)

      // Full startup reconciliation across both parent and child also sends no duplicate resume command.
      assert.equal(await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 }), 0)
      await setImmediate()
      assert.equal(resumeCommands() - resumesBeforeTargeted, 1)

      // Re-drift A and run full startup covering both parent and child together: still exactly one new resume command.
      installPausedWait("running")
      const resumesBeforeFull = resumeCommands()
      assert.ok((await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 })) >= 1)
      await waitUntil(() => h.goals.get(parentSid)?.status === "active", 600)
      await setImmediate()
      assert.equal((h.storageData.get(parentKey) as unknown as MissionDocV3).goal?.childResult, undefined)
      assert.equal(resumeCommands() - resumesBeforeFull, 1)
      assert.equal(await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 }), 0)
      assert.equal(resumeCommands() - resumesBeforeFull, 1)
    } finally {
      await h.dispose()
    }
  })

  it("preserves a coordinator's terminal conclusion over a concurrent shell command", async () => {
    let clock = 1_760_000_000_000
    const now = () => (clock += 100)
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", brief)
      const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, title: "Review", objective: "Verify" })
      await h.callTool("mission_report", { outcome: "completed", summary: "Verified" }, child.sessionID!)

      const store = harnessStore(h, parent)
      const parentKey = missionDocKey(store.projectToken, parent.id)
      const childKey = missionDocKey(store.projectToken, child.id)
      const storedChild = structuredClone(h.storageData.get(childKey)) as MissionDocV3
      const coordRun = storedChild.runs[0]!
      // Mirror autonomy.test.ts:5341-5344: a concurrent shell command with startedAt > coordRun.startedAt
      // and endedAt <= coordRun.endedAt (even unmarked after schedules are removed).
      const shellTime = Math.max(coordRun.startedAt + 1, (coordRun.endedAt ?? coordRun.startedAt) - 1)
      const withShell: MissionDocV3 = {
        ...storedChild,
        runs: [
          coordRun,
          {
            id: "run_shell", trigger: "schedule", scheduleID: "sh",
            status: "completed", startedAt: shellTime, endedAt: shellTime, summary: "Unrelated command output",
          },
        ],
      }
      h.storageData.set(childKey, withShell as any)

      // 1. Coherent settled Mission + parent link: neither reads nor startup replace "Verified".
      const docParent: MissionDocV3 = (await h.callRpc("document", { missionID: parent.id, panel: true })).mission
      const docChild: MissionDocV3 = (await h.callRpc("document", { missionID: child.id, panel: true })).mission
      assert.equal(docChild.summary, "Verified")
      assert.deepEqual([findLink(docParent, child.id)?.status, findLink(docParent, child.id)?.summary], ["completed", "Verified"])
      const revBefore = docParent.revision
      const childRevBefore = docChild.revision
      assert.equal(await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 }), 0)
      assert.equal((h.storageData.get(parentKey) as unknown as MissionDocV3).revision, revBefore)
      assert.equal((h.storageData.get(childKey) as unknown as MissionDocV3).revision, childRevBefore)

      // 2. If a historical late progress polluted child.summary and parent link, both restore "Verified", never the shell output.
      const lateAt = (coordRun.endedAt ?? coordRun.startedAt) + 5_000
      h.storageData.set(childKey, {
        ...withShell,
        summary: "Late progress",
        reports: [...withShell.reports, {
          id: "rpt_late_with_shell", sessionID: parent.sessionID!, outcome: "progress",
          summary: "Late progress", evidence: [], next: [], createdAt: lateAt,
        }],
      } as any)
      const storedParent = structuredClone(h.storageData.get(parentKey)) as MissionDocV3
      h.storageData.set(parentKey, {
        ...storedParent,
        nodes: storedParent.nodes.map(n =>
          n.kind === "mission" && n.childMissionID === child.id ? { ...n, status: "running", summary: "Late progress" } : n),
      } as any)

      const projectedParent: MissionDocV3 = (await h.callRpc("document", { missionID: parent.id, panel: true })).mission
      const projectedChild: MissionDocV3 = (await h.callRpc("document", { missionID: child.id, panel: true })).mission
      assert.equal(projectedChild.summary, "Verified")
      assert.deepEqual([findLink(projectedParent, child.id)?.status, findLink(projectedParent, child.id)?.summary], ["completed", "Verified"])

      assert.equal(await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 }), 1)
      assert.equal((h.storageData.get(childKey) as unknown as MissionDocV3).summary, "Verified")
      const repairedLink = findLink(h.storageData.get(parentKey) as unknown as MissionDocV3, child.id)!
      assert.deepEqual([repairedLink.status, repairedLink.summary], ["completed", "Verified"])
    } finally {
      await h.dispose()
    }
  })
})
