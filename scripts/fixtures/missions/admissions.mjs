import assert from "node:assert/strict"
import { missionRpc as CODENOMAD_MISSIONS_RPC } from "../missions-native.mjs"
import { task, withMissionTools } from "../missions-native-tools.mjs"
import path from "node:path"
import { readFile, writeFile } from "node:fs/promises"
import { assertDocumentDeletion } from "./receipts.mjs"

const gate = label => console.log(`PASS ${label}`)

export async function admissions() {
  await withMissionTools(async fixture => {
    const { client, root, location, play, requests, until, setConfig, blockNext, heldSessions, release, countRouteTrace } = fixture
    const preferenceReads = () => countRouteTrace("mission-profile-defaults read")
    let readsBeforeReplay
    const coordinator = await client.session.create({ location, title: "Missions fixture coordinator" })
    const invoke = (tool, input, sessionID = coordinator.id, callID) =>
      fixture.invoke(tool, input, sessionID, callID)
    let stage = "setup"
    try {
      stage = "nonempty owning-backend creation preferences"
      {
        const caller = await client.session.create({ location, title: "Private preference preflight", agent: "build",
          model: { providerID: "fixture", id: "fixture" } })
        const profiles = { coordinator: { agent: "build", model: { providerID: "fixture", id: "fixture" } },
          roles: { specialist: { agent: "reviewer", model: { providerID: "fixture", id: "selected", variant: "careful" } } } }
        const preferred = { template: "all", profiles, taskMode: "independent" }
        await setConfig("ui", { settings: { missionProfileDefaults: [{ ...preferred, profiles: { ...profiles, coordinator: { agent: "reviewer" } } }] } })
        const before = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
        let adopted
        {
          // A conversation on another agent than the preferred coordinator takes that agent and coordinates.
          const other = await client.session.create({ location, title: "Private preference adoption", agent: "build",
            model: { providerID: "fixture", id: "fixture" } })
          adopted = await invoke("inspect", { start: { objective: "Adopt the preferred coordinator", template: "custom" } }, other.id, "preferences-mismatch")
          assert.equal(adopted.selection.profiles.coordinator.agent, "reviewer")
          assert.equal((await client.session.get({ sessionID: other.id })).agent, "reviewer", "The conversation takes the coordinator's agent")
        }
        await setConfig("ui", { settings: { missionProfileDefaults: [preferred] } })
        const start = { objective: "Persist owning-backend preferences", template: "custom" }
        const selected = await invoke("inspect", { start }, caller.id, "preferences-create")
        const origins = { coordinator: "preference", roles: { specialist: "preference" }, taskMode: "preference" }
        const selection = { profiles, taskMode: "independent", origins }
        assert.deepEqual(selected.selection, selection)
        assert.equal("creationDefaults" in selected.mission, false)
        await play(selected.mission)
        const prepared = await invoke("prepare", { requestID: "preferences-handoff", objective: "Preferred hand-off", template: "custom" },
          caller.id, "preferences-prepare")
        assert.equal(prepared.outcome, "prepared")
        assert.equal(prepared.acknowledgement, "fresh")
        assert.equal(prepared.target.kind, "one-time")
        assert.deepEqual(prepared.target.mission.selection, selection)
        assert.equal("creationDefaults" in prepared.target.mission, false)
        const saved = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
        for (const result of [selected, prepared]) {
          const mission = saved.missions.find(mission => mission.id === result.mission.id)
          assert.deepEqual(mission.profiles, profiles)
          assert.equal(mission.taskMode, "independent")
          assert.deepEqual(mission.creationDefaults, { request: {}, ...selection })
          assert.deepEqual(mission.creationDefaults.origins, origins)
          assert.equal([mission.creationDefaults.origins.coordinator, ...Object.values(mission.creationDefaults.origins.roles),
            mission.creationDefaults.origins.taskMode].filter(origin => origin === "preference").length, 3)
        }
        await setConfig("ui", { settings: { missionProfileDefaults: [] } })
        await until(() => preferenceReads() >= 3, "the fresh inspect and prepare calls read owner preferences")
        readsBeforeReplay = preferenceReads()
        assert.deepEqual((await invoke("inspect", { start }, caller.id, "preferences-create")).selection, selection)
        const recovered = await invoke("prepare", { requestID: "preferences-handoff", objective: "Preferred hand-off", template: "custom" },
          caller.id, "preferences-prepare")
        assert.equal(recovered.outcome, "prepared")
        assert.equal(recovered.acknowledgement, "recovered")
        assert.equal(recovered.target.kind, "one-time")
        assert.deepEqual(recovered.target.mission.selection, selection)
        assert.equal(preferenceReads(), readsBeforeReplay, "Exact replay does not read current preferences")
        const finished = await invoke("report", { missionID: selected.mission.id, outcome: "completed", summary: "Preferences verified", final: true },
          caller.id, "preferences-finish")
        assert.equal(finished.mission.status, "completed")
        for (const mission of [adopted.mission, prepared.mission, finished.mission]) {
          const deletion = { missionID: mission.id, requestID: `preferences-delete-${mission.id}`, expectedRevision: mission.revision }
          assertDocumentDeletion(await client.rpc(CODENOMAD_MISSIONS_RPC).delete(deletion, { location }), deletion, mission.objective)
        }
        assert.equal((await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions.length, before.missions.length)
        gate("nonempty owner preferences: a conversation on another agent takes the coordinator's, both creation paths persist profiles/policy/provenance and replay frozen choices")
      }
      const inspected = await invoke("inspect", { catalog: true, start: { objective: "Native integration", template: "custom" } })
      // This fresh read follows both retries in the same trace stream.
      await until(() => preferenceReads() > readsBeforeReplay, "the fresh inspect reads owner preferences")
      assert.equal(preferenceReads(), readsBeforeReplay + 1, "Only the fresh inspect reads the updated preferences")
      assert.equal(inspected.selection.preferences, undefined, "The owning fixture backend supplied readable preferences")
      assert.equal(inspected.selection.origins.coordinator, "opencode-default")
      assert(inspected.catalog.agents.some(agent => agent.id === "reviewer"))
      assert(inspected.catalog.models.some(model => model.id === "selected" && model.variants.includes("careful")))
      gate("native catalog and configured variant discovery")
      assert.equal(inspected.mission.coordinatorSessionId, coordinator.id)
      await play(inspected.mission)
      gate("authenticated first Play of the attached conversation admits one native turn and replays its exact receipt")
      await setConfig("server", { environmentVariables: { MISSION_FIXTURE: "first" } })
      stage = "explicit independent root assignment"
      const existingActor = await client.session.create({ location, title: "Existing durable fixture actor", ...task.execution })
      const delegated = await invoke("delegate", { ...task, targetSessionID: existingActor.id })
      const actorID = delegated.mission.tasks[0].actorSessionId
      assert.equal(actorID, existingActor.id)
      const actor = await client.session.get({ sessionID: actorID })
      assert.equal(actor.parentID, undefined)
      assert.equal(actor.agent, "reviewer")
      assert.deepEqual(actor.model, task.execution.model)
      await client.session.wait({ sessionID: actorID }, { signal: AbortSignal.timeout(20_000) })
      assert(requests.some(request => request.session === actorID && request.model === "selected"))
      assert.deepEqual(delegated.mission.tasks.find(value => value.key === task.taskKey).executionMode, task.executionMode)
      gate("explicit independent root selection and variant persistence")
      const probe = async (sessionID, expected) => {
        const file = path.join(root, "environment.json")
        await writeFile(path.join(root, "probe.cjs"), `require('node:fs').writeFileSync(${JSON.stringify(file)}, JSON.stringify(process.env.MISSION_FIXTURE))`)
        await client.session.shell({ sessionID, command: "node probe.cjs" })
        assert.equal(JSON.parse(await readFile(file, "utf8")), expected)
      }
      await probe(actorID, "first")
      await setConfig("server", { environmentVariables: { MISSION_FIXTURE: "changed" } })
      stage = "busy independent root queue and environment"
      blockNext()
      await client.session.prompt({ sessionID: actorID, text: "Busy actor" })
      await until(() => heldSessions.size > 0)
      const queued = { ...task, taskKey: "queued-review", targetSessionID: actorID }
      const queueResult = await invoke("delegate", queued)
      const inbox = await client.session.inbox.list({ sessionID: actorID })
      assert(inbox.some(item => item.id === queueResult.mission.tasks.find(task => task.key === queued.taskKey).admissionId),
        "Busy actor retains the new durable assignment")
      const before = await client.session.get({ sessionID: actorID })
      await assert.rejects(invoke("delegate", { ...queued, taskKey: "conflict", execution: { agent: "build" } }))
      assert.deepEqual((await client.session.get({ sessionID: actorID })).model, before.model)
      for (const id of heldSessions.keys()) release(id)
      await client.session.wait({ sessionID: actorID }, { signal: AbortSignal.timeout(20_000) })
      await probe(actorID, "changed")
      await invoke("report", { taskKey: task.taskKey, outcome: "completed", summary: "Native verified" }, actorID)
      await until(() => requests.some(request => request.session === coordinator.id && request.messages.includes("Native verified")))
      await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
      await probe(coordinator.id, "changed")
      gate("busy root queue, selection conflict, fresh actor/coordinator environment and idle coordinator report consumption")
      stage = "default native task declaration"
      const nativeTask = { taskKey: "native-declaration", title: "Native declaration", brief: "Return ordinary native evidence to the coordinator.",
        role: "reviewer", execution: task.execution, blockedBy: [] }
      const sessionsBeforeDeclaration = await client.session.list({ location, limit: 32 })
      const requestsBeforeDeclaration = requests.length
      const declared = await invoke("delegate", nativeTask)
      const declaration = declared.mission.tasks.find(value => value.key === nativeTask.taskKey)
      assert.equal(declared.disposition, "declared")
      assert.deepEqual(declaration.executionMode, { kind: "native", parentTaskKey: null })
      assert.equal(declaration.actorSessionId, undefined)
      assert.equal(declaration.admissionId, undefined)
      assert.equal(declaration.status, "ready")
      assert.match(declared.assignmentPrompt, /ordinary native subagent result/)
      assert.equal(declared.revision, declared.mission.revision, "The compact readout names the resulting revision")
      assert.equal(declared.task.status, "ready")
      assert.equal((await invoke("inspect", { taskKey: nativeTask.taskKey })).assignmentPrompt, declared.assignmentPrompt,
        "The exact canonical prompt is rereadable without the declaration response")
      assert.equal((await invoke("delegate", nativeTask)).disposition, "existing")
      assert.deepEqual(await client.session.list({ location, limit: 32 }), sessionsBeforeDeclaration)
      assert.equal(requests.length, requestsBeforeDeclaration, "Declarations and replay never create a provider turn")
      gate("default native declaration and canonical prompt replay without actor creation or execution")
      stage = "coordinator project briefing"
      const beforeBriefing = (await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions[0]
      const briefingInput = { missionID: beforeBriefing.id, requestID: "fixture-briefing", basedOnRevision: beforeBriefing.revision,
        summary: "The review is verified; the native follow-up is planned, not executed.",
        achieved: [{ text: "Selected review returned its evidence.", taskKeys: [task.taskKey] }],
        ongoing: [], obstacles: [], next: [{ text: "Carry out the declared follow-up after this readout.", taskKeys: [nativeTask.taskKey] }] }
      const briefed = await invoke("briefing", briefingInput)
      assert.equal(briefed.mission.briefing.requestID, briefingInput.requestID)
      assert.equal(briefed.mission.briefing.basedOnRevision, beforeBriefing.revision)
      assert.deepEqual(briefed.mission.tasks, beforeBriefing.tasks)
      assert.deepEqual(briefed.mission.reports, beforeBriefing.reports)
      assert.equal(briefed.mission.status, beforeBriefing.status)
      assert.equal(requests.length, requestsBeforeDeclaration, "Publishing a briefing never creates a provider turn")
      assert.deepEqual(await invoke("briefing", briefingInput), briefed)
      const nativeBriefingSnapshot = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
      assert.deepEqual(nativeBriefingSnapshot.missions[0].briefing, briefed.mission.briefing,
        "Native RPC output decoding must retain the briefing for the actual UI read path")
      await assert.rejects(invoke("briefing", { ...briefingInput, requestID: "foreign-briefing" }, actorID))
      await assert.rejects(invoke("briefing", { ...briefingInput, requestID: "stale-briefing" }))
      gate("native coordinator briefing, bounded sources, exact replay and no task/execution mutation")
      // Exercise the native plan-revision tool and prove that a late report is history, not a reactivation.
      stage = "mission.revise and late report"
      const beforeRevision = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
      const current = beforeRevision.missions[0]
      const revised = await invoke("revise", {
        missionID: current.id, expectedRevision: current.revision, requestID: "native-revise-1",
        reason: "Replace the queued review with a focused follow-up",
        retireTasks: [{ taskKey: queued.taskKey, replacementTaskKey: "native-revision-replacement" }],
        addTasks: [{ taskKey: "native-revision-replacement", title: "Focused follow-up", brief: "Recheck the selected behavior.",
          role: "reviewer", blockedBy: [], replacesTaskKey: queued.taskKey }],
        dependencyUpdates: [],
      })
      const withdrawn = revised.mission.tasks.find(task => task.key === queued.taskKey)
      assert.equal(withdrawn.status, "withdrawn")
      assert.equal(withdrawn.replacedByTaskKey, "native-revision-replacement")
      assert.equal(revised.mission.tasks.find(task => task.key === "native-revision-replacement").replacesTaskKey, queued.taskKey)
      assert.equal(revised.mission.history.at(-1).reason, "Replace the queued review with a focused follow-up")
      blockNext()
      await client.session.prompt({ sessionID: coordinator.id, text: "Busy coordinator before review result" })
      await until(() => heldSessions.size > 0)
      const lateReport = await invoke("report", { taskKey: queued.taskKey, outcome: "completed", summary: "Late native result" }, actorID)
      assert((await client.session.inbox.list({ sessionID: coordinator.id })).some(item =>
        item.type === "synthetic" && item.payload.text.includes("Late native result")), "Busy coordinator retains the report")
      for (const id of heldSessions.keys()) release(id)
      await until(() => requests.some(request => request.session === coordinator.id && request.messages.includes("Late native result")))
      await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
      assert.equal(lateReport.mission.tasks.find(task => task.key === queued.taskKey).status, "withdrawn")
      assert.equal(lateReport.mission.tasks.find(task => task.key === queued.taskKey).lateReports.at(-1).late, true)
      assert(lateReport.mission.reports.some(report => report.taskKey === queued.taskKey && report.late === true))
      assert((await client.session.get({ sessionID: actorID })).id === actorID, "Revision keeps the original actor conversation")
      gate("revision lineage, withdrawn late evidence and busy coordinator report consumption")
      stage = "explicit targeted coordinator recovery"
      await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
      const beforeRecovery = (await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions[0]
      const coordinatorRecoveryMark = requests.length
      const recoveryRequest = { missionID: beforeRecovery.id, expectedRevision: beforeRecovery.revision, target: "coordinator" }
      const recovery = await client.rpc(CODENOMAD_MISSIONS_RPC).recover(recoveryRequest, { location })
      assert.equal(recovery.admitted, true)
      assert.equal(recovery.mission.revision, beforeRecovery.revision, "targeted recovery does not revise or redispatch work")
      await until(() => requests.some(request => request.session === coordinator.id
        && request.messages.includes(`Recover coordination of existing mission ${beforeRecovery.id}.`)))
      await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
      const recoveredTurns = requests.filter(request => request.session === coordinator.id).length
      await client.rpc(CODENOMAD_MISSIONS_RPC).recover(recoveryRequest, { location })
      await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
      assert.equal(requests.filter(request => request.session === coordinator.id).length, recoveredTurns,
        "an exact recovery retry never admits a second model turn")
      assert.deepEqual(requests.slice(coordinatorRecoveryMark).map(request => request.session), [coordinator.id])
      const recoveredMessages = await client.message.list({ sessionID: coordinator.id, limit: { order: "asc", limit: 100 } })
      assert.equal(recoveredMessages.data.filter(message => message.type === "synthetic"
        && message.metadata?.["codenomad.mission"]?.kind === "recovery").length, 1)
      gate("targeted coordinator recovery without plan changes or duplicate model turn")
      stage = "explicit targeted missing-report recovery"
      const missingReportTask = "targeted-report"
      await invoke("delegate", { ...task, taskKey: missingReportTask, targetSessionID: actorID })
      await client.session.wait({ sessionID: actorID }, { signal: AbortSignal.timeout(20_000) })
      const missingReportMap = (await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions[0]
      const missingReportRequest = { missionID: missingReportMap.id, expectedRevision: missingReportMap.revision,
        target: "report", taskKey: missingReportTask }
      const actorRecoveryMark = requests.length
      await client.rpc(CODENOMAD_MISSIONS_RPC).recover(missingReportRequest, { location })
      await until(() => requests.some(request => request.session === actorID
        && request.messages.includes(`Recover the missing report for task ${missingReportTask}`)))
      await client.session.wait({ sessionID: actorID }, { signal: AbortSignal.timeout(20_000) })
      const actorRecoveryTurns = requests.filter(request => request.session === actorID).length
      await client.rpc(CODENOMAD_MISSIONS_RPC).recover(missingReportRequest, { location })
      await client.session.wait({ sessionID: actorID }, { signal: AbortSignal.timeout(20_000) })
      assert.equal(requests.filter(request => request.session === actorID).length, actorRecoveryTurns)
      assert.deepEqual(requests.slice(actorRecoveryMark).map(request => request.session), [actorID])
      const preservedMap = (await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions[0]
      assert.equal(preservedMap.revision, missingReportMap.revision)
      assert.deepEqual(preservedMap.tasks.find(candidate => candidate.key === missingReportTask),
        missingReportMap.tasks.find(candidate => candidate.key === missingReportTask), "recovery does not replay or complete the task")
      await invoke("report", { taskKey: missingReportTask, outcome: "completed", summary: "Existing result recovered" }, actorID)
      await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
      // Native lifecycle RPC is the same typed capability brokered by the authenticated UI routes.
      gate("targeted missing-report recovery without task replay or duplicate model turn")
    } catch (error) {
      throw new Error(`${stage}: ${error.message}`, { cause: error })
    }
  }, { routeTrace: true })
}
