import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { missionDocKey, projectTokenFor, type MissionDocV3, type MissionNodeV3 } from "./schema"
import { createMockPluginHarness, harnessStore } from "./test-harness"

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

          // 1. Read paths project the real terminal conclusion without any storage writes.
          const { set } = h.ctx.storage
          let writes = 0
          Object.assign(h.ctx.storage, {
            set: (...args: Parameters<typeof set>) => {
              writes++
              return set(...args)
            },
          })
          try {
            const treeView = await h.callRpc("get", { missionID: parent.id })
            const treeLink = findLink(treeView.mission, child.id)!
            assert.deepEqual([treeLink.status, treeLink.summary, treeLink.updatedAt],
              ["completed", expectedSummary, terminalEndedAt])

            const listView = await h.callRpc("list")
            const listedParent = listView.missions.find((item: { mission: MissionDocV3 }) => item.mission.id === parent.id)!.mission
            const listLink = findLink(listedParent, child.id)!
            assert.deepEqual([listLink.status, listLink.summary, listLink.updatedAt],
              ["completed", expectedSummary, terminalEndedAt])

            const toolRead = await h.callTool("mission_read", { missionID: parent.id }, parent.sessionID!)
            const toolLink = findLink(toolRead.mission, child.id)!
            assert.deepEqual([toolLink.status, toolLink.summary, toolLink.updatedAt],
              ["completed", expectedSummary, terminalEndedAt])

            const prepTask = findTask(treeView.mission, "prep")!
            assert.deepEqual([prepTask.status, prepTask.summary, prepTask.summaryStatus],
              ["completed", "Prep done", "completed"])
            assert.equal(writes, 0)
            // Storage itself remains untouched by reads.
            assert.equal(findLink(h.storageData.get(parentKey) as unknown as MissionDocV3, child.id)!.status, "running")
          } finally {
            Object.assign(h.ctx.storage, { set })
          }

          // 2. Startup reconciliation durably repairs the drifted parent link from lastAdmittedRun.
          const store = harnessStore(h, parent)
          await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 })
          const repairedDoc: MissionDocV3 = (await h.callRpc("document", { missionID: parent.id })).mission
          const repairedLink = findLink(repairedDoc, child.id)!
          assert.deepEqual([repairedLink.status, repairedLink.summary, repairedLink.updatedAt],
            ["completed", expectedSummary, terminalEndedAt])
          const repairedTask = findTask(repairedDoc, "prep")!
          assert.deepEqual([repairedTask.status, repairedTask.summary, repairedTask.summaryStatus],
            ["completed", "Prep done", "completed"])

          // A second startup pass is a no-op once coherent (does not bump revision).
          const revAfterRepair = repairedDoc.revision
          await new MissionRuntimeV3(h.ctx, store, { now }).reconcileStartup({ retryDelayMs: 0 })
          assert.equal((await h.callRpc("document", { missionID: parent.id })).mission.revision, revAfterRepair)

          // 3. A new out-of-pass progress report from another session neither reopens nor overwrites the link.
          const lateResult = await h.callTool("mission_report", {
            missionID: child.id, outcome: "progress", summary: "Another late progress",
          }, other.sessionID!)
          assert.equal(lateResult.notifiedParent, false)
          const childAfterLate: MissionDocV3 = (await h.callRpc("document", { missionID: child.id })).mission
          const parentAfterLate: MissionDocV3 = (await h.callRpc("document", { missionID: parent.id })).mission
          assert.equal(childAfterLate.status, "completed")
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

      // Complete pass 2 and verify both parent link and parent tasks reflect exact outcomes.
      await h.callTool("mission_report", { outcome: "completed", summary: "Pass 2 done" }, adoptedSid)
      const settledTree = await h.callRpc("get", { missionID: parent.id })
      const finalLink = findLink(settledTree.mission, child.id)!
      assert.deepEqual([finalLink.status, finalLink.summary], ["completed", "Pass 2 done"])
      const workTask = findTask(settledTree.mission, "work")!
      const dropTask = findTask(settledTree.mission, "drop")!
      assert.deepEqual([workTask.status, workTask.summary, workTask.summaryStatus], ["completed", "Work done", "completed"])
      assert.deepEqual([dropTask.status, dropTask.summary], ["cancelled", "Before cancel"])
    } finally {
      await h.dispose()
    }
  })

  it("avoids double inventory on targeted readTree and skips parent reads for coherent terminal children on startup", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", brief)
      const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, ...brief })
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID!)
      const store = harnessStore(h, parent)
      const parentKey = missionDocKey(store.projectToken, parent.id)
      let scans = 0, parentGets = 0
      const { scan, get } = h.ctx.storage
      Object.assign(h.ctx.storage, {
        scan: (input: Parameters<typeof scan>[0]) => {
          scans++
          return scan(input)
        },
        get: (key: string) => {
          if (key === parentKey) parentGets++
          return get(key)
        },
      })
      try {
        await h.callRpc("get", { missionID: parent.id })
        assert.equal(scans, 1)

        parentGets = 0
        await new MissionRuntimeV3(h.ctx, store).reconcileStartup({ retryDelayMs: 0, maxUnavailableRetries: 0 })
        // Only the parent's own reconcileMissionLocked reads parentKey; coherent child skips parent lookup.
        assert.equal(parentGets, 1)
      } finally {
        Object.assign(h.ctx.storage, { scan, get })
      }
    } finally {
      await h.dispose()
    }
  })

  it("ignores terminal repair when storage read transiently fails without aborting other Missions", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", brief)
      const child: MissionDocV3 = await h.callRpc("create", { parentID: parent.id, ...brief })
      await h.callTool("mission_report", { outcome: "completed", summary: "Done" }, child.sessionID!)
      const store = harnessStore(h, parent)
      const { get } = h.ctx.storage
      const parentKey = missionDocKey(store.projectToken, parent.id)
      Object.assign(h.ctx.storage, {
        get: (key: string) => key === parentKey ? Effect.fail(new Error("offline")) : get(key),
      })
      try {
        const count = await new MissionRuntimeV3(h.ctx, store).reconcileStartup({ missionIDs: [child.id], retryDelayMs: 0, maxUnavailableRetries: 0 })
        assert.equal(count, 0)
      } finally {
        Object.assign(h.ctx.storage, { get })
      }
    } finally {
      await h.dispose()
    }
  })
})
