import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { Schema } from "effect"
import { CODENOMAD_MISSIONS_V3_RPC } from "./rpc"
import { MISSION_MAX_NODES, missionDocKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness } from "./test-harness"

describe("MissionRuntimeV3 & missionsV3Plugin", () => {
  it("adopts an existing project root session as a sub-Mission via mission_manage(create) and rejects invalid or owned sessions", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parent: MissionDocV3 = await h.callRpc("create", {
        title: "Parent Mission",
        objective: "Coordinate sub-missions",
      })
      const otherRoot: MissionDocV3 = await h.callRpc("create", {
        title: "Other Root",
        objective: "Owns its own session",
        start: false,
      })
      h.sessions.set("ses_existing_root", { id: "ses_existing_root", title: "Existing Root Chat", projectID: "prj_demo" })
      h.sessions.set("ses_subagent", {
        id: "ses_subagent", title: "Subagent", parentID: parent.sessionID!, projectID: "prj_demo",
      })
      h.sessions.set("ses_foreign", { id: "ses_foreign", title: "Foreign", projectID: "prj_other" })
      h.sessions.set("ses_task_root", { id: "ses_task_root", title: "Root Task Session", projectID: "prj_demo" })
      await h.callTool(
        "mission_task",
        { action: "create", key: "t_root_sess", title: "Root Task", status: "running", sessionID: "ses_task_root" },
        parent.sessionID!,
      )

      const sessionsBefore = h.sessions.size
      const adopted: MissionDocV3 = await h.callTool(
        "mission_manage",
        {
          action: "create",
          parentID: parent.id,
          sessionID: "ses_existing_root",
          title: "Adopted Sub-Mission",
          objective: "Continue existing conversation under parent",
        },
        parent.sessionID!,
      )
      assert.equal(h.sessions.size, sessionsBefore)
      assert.equal(adopted.parentID, parent.id)
      assert.equal(adopted.rootID, parent.id)
      assert.equal(adopted.sessionID, "ses_existing_root")
      assert.equal(adopted.autoReport, true)
      assert.equal(adopted.status, "running")
      assert.equal(h.commands.some(c => c.sessionID === "ses_existing_root" && c.name === "goal"), true)
      assert.equal(h.prompts.some(p => p.sessionID === "ses_existing_root" && p.text.includes("Adopted Sub-Mission")), true)

      const parentAfterAdopt: MissionDocV3 = (await h.callRpc("get", { missionID: parent.id })).mission
      const childNode = parentAfterAdopt.nodes.find(n => n.kind === "mission" && n.childMissionID === adopted.id)
      assert.ok(childNode)
      assert.equal(childNode.sessionID, "ses_existing_root")
      assert.equal(childNode.status, "running")

      const reportRes = await h.callTool(
        "mission_report",
        { outcome: "completed", summary: "Adopted work finished", evidence: ["bun test passed"] },
        "ses_existing_root",
      )
      assert.equal(reportRes.notifiedParent, true)
      assert.equal(
        h.prompts.some(p => p.sessionID === parent.sessionID && p.text.includes("[Sub-mission · Adopted Sub-Mission]")),
        true,
      )
      const parentAfterReport: MissionDocV3 = (await h.callRpc("get", { missionID: parent.id })).mission
      const reportedNode = parentAfterReport.nodes.find(n => n.kind === "mission" && n.childMissionID === adopted.id)
      assert.equal(reportedNode?.status, "completed")
      assert.equal(reportedNode?.summary, "Adopted work finished")

      const parentRevBeforeRejects = parentAfterReport.revision
      const nodeCountBeforeRejects = parentAfterReport.nodes.length
      const missionCountBeforeRejects = (await h.callRpc("list")).missions.length

      // Rejects subagent session, foreign project session, already-owned Mission sessions (including caller's own), and task-owned sessions.
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "create", parentID: parent.id, sessionID: "ses_subagent", title: "Bad", objective: "Bad" },
          parent.sessionID!,
        ),
        /subagent conversation/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "create", parentID: parent.id, sessionID: "ses_foreign", title: "Bad", objective: "Bad" },
          parent.sessionID!,
        ),
        /not a conversation of this project/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "create", parentID: parent.id, sessionID: otherRoot.sessionID!, title: "Dup", objective: "Dup" },
          parent.sessionID!,
        ),
        /already owned by mission/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "create", parentID: parent.id, sessionID: parent.sessionID!, title: "Self", objective: "Self" },
          parent.sessionID!,
        ),
        /already owned by mission/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "create", parentID: parent.id, sessionID: "ses_task_root", title: "TaskOwned", objective: "TaskOwned" },
          parent.sessionID!,
        ),
        /already owned by task/,
      )
      await assert.rejects(
        h.callRpc("create", {
          parentID: parent.id,
          sessionID: otherRoot.sessionID!,
          title: "RpcDup",
          objective: "RpcDup",
        }),
        (err: any) => err?.data?.code === "conflict",
      )

      const parentAfterRejects: MissionDocV3 = (await h.callRpc("get", { missionID: parent.id })).mission
      assert.equal(parentAfterRejects.revision, parentRevBeforeRejects)
      assert.equal(parentAfterRejects.nodes.length, nodeCountBeforeRejects)
      assert.equal((await h.callRpc("list")).missions.length, missionCountBeforeRejects)
    } finally {
      await h.dispose()
    }
  })

  it("attaches, reparents, and detaches existing Missions via mission_manage(update) and RPC update with parent sync, descendant rootID propagation, and cycle rejection", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parentA: MissionDocV3 = await h.callRpc("create", { title: "Parent A", objective: "Program A" })
      const parentB: MissionDocV3 = await h.callRpc("create", { title: "Parent B", objective: "Program B" })
      const standalone: MissionDocV3 = await h.callRpc("create", {
        title: "Standalone Workstream",
        objective: "Independent mission before attachment",
      })
      const grandchild: MissionDocV3 = await h.callRpc("create", {
        parentID: standalone.id,
        title: "Grandchild Workstream",
        objective: "Nested beneath standalone",
        start: false,
      })
      assert.equal(standalone.parentID, null)
      assert.equal(standalone.autoReport, false)
      assert.equal(grandchild.rootID, standalone.id)

      // 1. Attach standalone root Mission under parentA via tools.mission.manage(update).
      const eventsBeforeAttach = h.rpcEvents.length
      const attached: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "update", missionID: standalone.id, parentID: parentA.id },
        parentA.sessionID!,
      )
      assert.equal(attached.parentID, parentA.id)
      assert.equal(attached.rootID, parentA.id)
      assert.equal(attached.autoReport, true)

      const grandAfterAttach: MissionDocV3 = (await h.callRpc("get", { missionID: grandchild.id })).mission
      assert.equal(grandAfterAttach.rootID, parentA.id)

      const parentAAfterAttach: MissionDocV3 = (await h.callRpc("get", { missionID: parentA.id })).mission
      const attachedNode = parentAAfterAttach.nodes.find(n => n.kind === "mission" && n.childMissionID === standalone.id)
      assert.ok(attachedNode)
      assert.equal(attachedNode.key, `sub_${standalone.id.slice(-8)}`)
      assert.equal(attachedNode.title, standalone.title)
      assert.equal(attachedNode.brief, standalone.objective)
      assert.equal(attachedNode.status, "running")
      assert.equal(attachedNode.sessionID, standalone.sessionID)
      assert.deepEqual(attachedNode.blockedBy, [])

      const attachEvents = h.rpcEvents.slice(eventsBeforeAttach).map(e => e.data as { missionID: string; rootID: string })
      assert.equal(attachEvents.some(e => e.missionID === parentA.id), true)
      assert.equal(attachEvents.some(e => e.missionID === standalone.id && e.rootID === parentA.id), true)
      assert.equal(attachEvents.some(e => e.missionID === grandchild.id && e.rootID === parentA.id), true)

      // Updating unrelated fields without parentID must preserve parentID (never default it).
      const renamed: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "update", missionID: standalone.id, title: "Attached Workstream" },
        parentB.sessionID!,
      )
      assert.equal(renamed.parentID, parentA.id)
      assert.equal(renamed.rootID, parentA.id)
      assert.equal(renamed.autoReport, true)

      // Child report notifies new parentA.
      const attachReport = await h.callTool(
        "mission_report",
        { outcome: "progress", summary: "Milestone 1 reached" },
        standalone.sessionID!,
      )
      assert.equal(attachReport.notifiedParent, true)
      assert.equal(
        h.prompts.some(p => p.sessionID === parentA.sessionID && p.text.includes("[Sub-mission · Attached Workstream]")),
        true,
      )

      // 2. Reparent from parentA to parentB via tools.mission.manage(update).
      const eventsBeforeReparent = h.rpcEvents.length
      const reparented: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "update", missionID: standalone.id, parentID: parentB.id },
        parentB.sessionID!,
      )
      assert.equal(reparented.parentID, parentB.id)
      assert.equal(reparented.rootID, parentB.id)
      assert.equal(reparented.autoReport, true)

      const parentAAfterReparent: MissionDocV3 = (await h.callRpc("get", { missionID: parentA.id })).mission
      assert.equal(parentAAfterReparent.nodes.some(n => n.kind === "mission" && n.childMissionID === standalone.id), false)
      const parentBAfterReparent: MissionDocV3 = (await h.callRpc("get", { missionID: parentB.id })).mission
      const nodeOnB = parentBAfterReparent.nodes.find(n => n.kind === "mission" && n.childMissionID === standalone.id)
      assert.ok(nodeOnB)
      assert.equal(nodeOnB.sessionID, standalone.sessionID)
      assert.equal((await h.callRpc("get", { missionID: grandchild.id })).mission.rootID, parentB.id)

      const reparentEvents = h.rpcEvents.slice(eventsBeforeReparent).map(e => e.data as { missionID: string; rootID: string })
      assert.equal(reparentEvents.some(e => e.missionID === parentA.id), true)
      assert.equal(reparentEvents.some(e => e.missionID === parentB.id), true)
      assert.equal(reparentEvents.some(e => e.missionID === grandchild.id && e.rootID === parentB.id), true)

      // 3. Reject cycles (self and ancestor under descendant) and missing parent without mutating parents.
      const parentBRevBeforeCycle = parentBAfterReparent.revision
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "update", missionID: standalone.id, parentID: standalone.id },
          parentB.sessionID!,
        ),
        /cycle/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "update", missionID: parentB.id, parentID: grandchild.id },
          parentB.sessionID!,
        ),
        /cycle/,
      )
      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "update", missionID: standalone.id, parentID: "msn_missing" },
          parentB.sessionID!,
        ),
        /not found/,
      )
      const parentBAfterCycle: MissionDocV3 = (await h.callRpc("get", { missionID: parentB.id })).mission
      assert.equal(parentBAfterCycle.revision, parentBRevBeforeCycle)
      assert.equal(parentBAfterCycle.parentID, null)
      assert.equal(parentBAfterCycle.nodes.some(n => n.kind === "mission" && n.childMissionID === standalone.id), true)

      // 4. Detach back to root (parentID: null) via tools.mission.manage(update).
      const detached: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "update", missionID: standalone.id, parentID: null },
        standalone.sessionID!,
      )
      assert.equal(detached.parentID, null)
      assert.equal(detached.rootID, standalone.id)
      assert.equal(detached.autoReport, false)
      assert.equal((await h.callRpc("get", { missionID: grandchild.id })).mission.rootID, standalone.id)
      const parentBAfterDetach: MissionDocV3 = (await h.callRpc("get", { missionID: parentB.id })).mission
      assert.equal(parentBAfterDetach.nodes.some(n => n.kind === "mission" && n.childMissionID === standalone.id), false)

      const detachedReport = await h.callTool(
        "mission_report",
        { outcome: "progress", summary: "Standalone update" },
        standalone.sessionID!,
      )
      assert.equal(detachedReport.notifiedParent, false)

      // 5. RPC update with parentID (schema + handler) works identically.
      const rpcAttachInput = Schema.decodeUnknownSync(CODENOMAD_MISSIONS_V3_RPC.methods.update.input)({
        missionID: standalone.id,
        parentID: parentA.id,
      })
      const rpcAttached: MissionDocV3 = await h.callRpc("update", rpcAttachInput)
      assert.equal(rpcAttached.parentID, parentA.id)
      assert.equal(rpcAttached.rootID, parentA.id)
      assert.equal(rpcAttached.autoReport, true)
      assert.equal((await h.callRpc("get", { missionID: grandchild.id })).mission.rootID, parentA.id)
      const parentAAfterRpc: MissionDocV3 = (await h.callRpc("get", { missionID: parentA.id })).mission
      assert.equal(parentAAfterRpc.nodes.some(n => n.kind === "mission" && n.childMissionID === standalone.id), true)

      await assert.rejects(
        h.callRpc("update", { missionID: parentA.id, parentID: grandchild.id }),
        (err: any) => err?.data?.code === "cycle",
      )

      const rpcDetachInput = Schema.decodeUnknownSync(CODENOMAD_MISSIONS_V3_RPC.methods.update.input)({
        missionID: standalone.id,
        parentID: null,
      })
      const rpcDetached: MissionDocV3 = await h.callRpc("update", rpcDetachInput)
      assert.equal(rpcDetached.parentID, null)
      assert.equal(rpcDetached.rootID, standalone.id)
      assert.equal(rpcDetached.autoReport, false)
      const parentAAfterRpcDetach: MissionDocV3 = (await h.callRpc("get", { missionID: parentA.id })).mission
      assert.equal(parentAAfterRpcDetach.nodes.some(n => n.kind === "mission" && n.childMissionID === standalone.id), false)
    } finally {
      await h.dispose()
    }
  })

  it("disambiguates colliding sub_* keys, fails atomically at MISSION_MAX_NODES, ignores stale mission nodes on session adoption, and preserves autoReport across parent moves", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parentA: MissionDocV3 = await h.callRpc("create", { title: "Parent A", objective: "A" })
      const parentB: MissionDocV3 = await h.callRpc("create", { title: "Parent B", objective: "B" })
      const quietChild: MissionDocV3 = await h.callRpc("create", {
        parentID: parentA.id,
        title: "Quiet Child",
        objective: "Explicit autoReport false",
        autoReport: false,
      })
      const grand: MissionDocV3 = await h.callRpc("create", {
        parentID: quietChild.id,
        title: "Quiet Grandchild",
        objective: "Nested under quiet child",
        start: false,
      })
      assert.equal(quietChild.autoReport, false)

      // 1. Pre-populate parentB with a task holding the default sub_<last8> key for quietChild.
      const collidingKey = `sub_${quietChild.id.slice(-8)}`
      await h.callTool(
        "mission_task",
        { action: "create", key: collidingKey, title: "Existing Task With Colliding Key" },
        parentB.sessionID!,
      )

      // 2. Reparent quietChild from parentA -> parentB: disambiguates key and preserves autoReport: false.
      const moved: MissionDocV3 = await h.callTool(
        "mission_manage",
        { action: "update", missionID: quietChild.id, parentID: parentB.id },
        parentB.sessionID!,
      )
      assert.equal(moved.parentID, parentB.id)
      assert.equal(moved.rootID, parentB.id)
      assert.equal(moved.autoReport, false)
      assert.equal((await h.callRpc("get", { missionID: grand.id })).mission.rootID, parentB.id)

      const parentBAfterMove: MissionDocV3 = (await h.callRpc("get", { missionID: parentB.id })).mission
      assert.equal(parentBAfterMove.nodes.some(n => n.kind === "task" && n.key === collidingKey), true)
      const disambiguatedNode = parentBAfterMove.nodes.find(n => n.kind === "mission" && n.childMissionID === quietChild.id)
      assert.ok(disambiguatedNode)
      assert.notEqual(disambiguatedNode.key, collidingKey)
      assert.equal(disambiguatedNode.sessionID, quietChild.sessionID)

      // 3. Reparenting onto a full parent at MISSION_MAX_NODES fails atomically without mutating any doc.
      const fullParent: MissionDocV3 = await h.callRpc("create", {
        title: "Full Parent",
        objective: "At node capacity",
        start: false,
      })
      const fullParentDoc: MissionDocV3 = {
        ...fullParent,
        nodes: Array.from({ length: MISSION_MAX_NODES }, (_, idx) => ({
          id: `nod_full_${idx}`,
          key: `k_${idx}`,
          kind: "task" as const,
          title: `Task ${idx}`,
          brief: "",
          role: "specialist",
          status: "ready" as const,
          blockedBy: [],
          createdAt: 1,
          updatedAt: 1,
        })),
      }
      const token = projectTokenFor("prj_demo", "/repo/demo")
      h.storageData.set(missionDocKey(token, fullParent.id), fullParentDoc as any)

      const childBeforeFull = (await h.callRpc("get", { missionID: quietChild.id })).mission
      const grandBeforeFull = (await h.callRpc("get", { missionID: grand.id })).mission
      const parentBBeforeFull = (await h.callRpc("get", { missionID: parentB.id })).mission
      const fullBefore = (await h.callRpc("get", { missionID: fullParent.id })).mission

      await assert.rejects(
        h.callTool(
          "mission_manage",
          { action: "update", missionID: quietChild.id, parentID: fullParent.id },
          parentB.sessionID!,
        ),
        /exceeds/,
      )
      assert.deepEqual((await h.callRpc("get", { missionID: quietChild.id })).mission, childBeforeFull)
      assert.deepEqual((await h.callRpc("get", { missionID: grand.id })).mission, grandBeforeFull)
      assert.deepEqual((await h.callRpc("get", { missionID: parentB.id })).mission, parentBBeforeFull)
      assert.deepEqual((await h.callRpc("get", { missionID: fullParent.id })).mission, fullBefore)

      // 4. Stale kind:"mission" node carrying an unowned root sessionID must NOT block adoption via mission_manage(create).
      h.sessions.set("ses_stale_orphan", { id: "ses_stale_orphan", title: "Orphan Root", projectID: "prj_demo" })
      const parentAWithStale: MissionDocV3 = {
        ...(await h.callRpc("get", { missionID: parentA.id })).mission,
        nodes: [
          {
            id: "nod_stale_mission",
            key: "sub_gone0001",
            kind: "mission",
            title: "Gone Child",
            brief: "Already removed",
            status: "completed",
            blockedBy: [],
            childMissionID: "msn_gone0001",
            sessionID: "ses_stale_orphan",
            createdAt: 1,
            updatedAt: 1,
          },
        ],
      }
      h.storageData.set(missionDocKey(token, parentA.id), parentAWithStale as any)

      const adoptedStale: MissionDocV3 = await h.callTool(
        "mission_manage",
        {
          action: "create",
          parentID: parentA.id,
          sessionID: "ses_stale_orphan",
          title: "Fresh Sub-Mission",
          objective: "Adopt unowned session despite stale node",
          start: false,
        },
        parentA.sessionID!,
      )
      assert.equal(adoptedStale.sessionID, "ses_stale_orphan")
      assert.equal(adoptedStale.parentID, parentA.id)
    } finally {
      await h.dispose()
    }
  })
})
