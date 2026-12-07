import assert from "node:assert/strict"
import { missionRpc as CODENOMAD_MISSIONS_RPC } from "../missions-native.mjs"
import { task, withMissionTools } from "../missions-native-tools.mjs"

const gate = label => console.log(`PASS ${label}`)

export async function presence() {
  let blockedSyntheticPath
  let refusedAdmissions = 0
  let actorPromptPath
  let actorAdmissions = 0
  await withMissionTools(async fixture => {
    const { client, location, play, requests, until, setConfig, probeEnvironment, activation, reload, observedPresence,
      blockNext, hideBridge, hidePresence, heldSessions, release } = fixture
    const coordinator = await client.session.create({ location, title: "Missions fixture coordinator" })
    const invoke = (tool, input, sessionID = coordinator.id, callID) =>
      fixture.invoke(tool, input, sessionID, callID)
    let stage = "setup"
    try {
      const info = await client.server.info()
      await setConfig("server", { environmentVariables: { CN_MIGRATION_TEST: "changed" } })
      const started = await invoke("inspect", { start: { objective: "Check durable reports", template: "custom" } })
      await play(started.mission)
      const existingActor = await client.session.create({ location, title: "Existing durable fixture actor", ...task.execution })
      const actorID = existingActor.id
      actorPromptPath = `/api/session/${actorID}/prompt`
      const assignment = { ...task, targetSessionID: actorID }
      const assigned = await invoke("delegate", assignment)
      assert.equal(assigned.disposition, "dispatched")
      const assignmentID = assigned.mission.tasks.find(item => item.key === task.taskKey).admissionId
      assert(assignmentID)
      assert.equal(actorAdmissions, 1, "The relay observes the original assignment admission")
      await client.session.wait({ sessionID: actorID })
      const coordinatorTurns = () => requests.filter(request => request.session === coordinator.id)
      const readSnapshot = () => client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
      const selectedModel = task.execution.model
      const reloadWithoutPresence = async assertRetained => {
        const previous = await activation()
        await until(async () => await observedPresence() === "present", "the activation acknowledges the lease")
        const restorePresence = await hidePresence()
        let reloaded
        try {
          await until(async () => await observedPresence() === "absent", "the activation reconciles without a lease")
          assert.equal(await activation(), previous, "The same activation observes lease loss")
          await assertRetained()
          reloaded = await reload(previous)
        } finally { await restorePresence() }
        await until(async () => {
          const { catalog } = await invoke("inspect", { catalog: true })
          return catalog.models.some(model => model.providerID === selectedModel.providerID
            && model.id === selectedModel.id && model.variants.includes(selectedModel.variant))
        }, "the fixture model and variant reappear in the native catalog after reload")
        return reloaded
      }
      const missionReport = (snapshot, taskKey) =>
        snapshot.missions.find(mission => mission.id === started.mission.id).tasks.find(task => task.key === taskKey).report
      const savedReport = async taskKey => missionReport(await readSnapshot(), taskKey)
      const prepareReport = async taskKey => {
        await invoke("delegate", { ...task, taskKey, targetSessionID: actorID })
        await client.session.wait({ sessionID: actorID }, { signal: AbortSignal.timeout(20_000) })
        return { taskKey, outcome: "completed", summary: `Recovered report ${taskKey}` }
      }
      const parkReport = async (input, turnMark) => {
        const refusalMark = refusedAdmissions
        blockedSyntheticPath = `/api/session/${coordinator.id}/synthetic`
        assert.equal((await invoke("report", input, actorID)).disposition, "reported")
        assert.ok(refusedAdmissions > refusalMark, "The relay refused native admission")
        const pending = await savedReport(input.taskKey)
        assert.equal(pending.summary, input.summary)
        assert.equal(pending.notificationStatus, "pending")
        assert.equal(coordinatorTurns().length, turnMark, "A pending report does not wake the coordinator")
        return pending
      }
      const correlatedMessage = async taskKey => {
        const transcript = await client.message.list({ sessionID: coordinator.id, limit: { order: "asc", limit: 100 } })
        const messages = transcript.data.filter(message => message.type === "synthetic"
          && message.metadata?.["codenomad.mission"]?.taskKey === taskKey)
        assert.equal(messages.length, 1, `${taskKey} has exactly one correlated native message`)
        return messages[0].id
      }
      const awaitDelivery = async (input, turnMark) => {
        await until(() => coordinatorTurns().slice(turnMark).find(request => request.messages.includes(input.summary)),
          `a new coordinator turn consumes ${input.taskKey}`)
        await until(() => savedReport(input.taskKey).then(report => report.notificationStatus === "admitted", () => false),
          `the journal acknowledges ${input.taskKey}`)
        await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
        assert.equal(coordinatorTurns().length, turnMark + 1, "The report wakes the coordinator exactly once")
        return correlatedMessage(input.taskKey)
      }
      const assertReplay = async (input, turnMark, messageID) => {
        assert.equal((await savedReport(input.taskKey)).notificationStatus, "admitted")
        assert.equal(await correlatedMessage(input.taskKey), messageID)
        assert.equal((await invoke("report", input, actorID)).disposition, "existing")
        await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
        assert.equal(coordinatorTurns().length, turnMark + 1, "Exact replay does not wake the coordinator again")
        assert.equal(await correlatedMessage(input.taskKey), messageID)
      }

      const originalReport = { taskKey: task.taskKey, outcome: "completed", summary: "Completed before reloading" }
      const reportMark = coordinatorTurns().length
      assert.equal((await invoke("report", originalReport, actorID)).disposition, "reported")
      await awaitDelivery(originalReport, reportMark)

      for (const restart of [false, true]) {
        stage = `native report fallback and bridge return (plugin reload=${restart})`
        const fallback = await prepareReport(restart ? "outbox-fallback-reload" : "outbox-fallback-live")
        const turnMark = coordinatorTurns().length
        const restoreBridge = await hideBridge()
        let messageID
        try {
          assert.equal((await invoke("report", fallback, actorID)).disposition, "reported")
          assert.equal((await savedReport(fallback.taskKey)).notificationStatus, "admitted")
          messageID = await awaitDelivery(fallback, turnMark)
          if (restart) {
            const saved = await savedReport(fallback.taskKey)
            const reloaded = await reloadWithoutPresence(async () => assert.deepEqual(await savedReport(fallback.taskKey), saved))
            assert.deepEqual(missionReport(reloaded, fallback.taskKey), saved)
          }
        } finally { await restoreBridge() }
        await assertReplay(fallback, turnMark, messageID)

        // A newly parked report can only reach the coordinator through a
        // background pass. Its no-effect replay waits behind that pass's lock.
        const witness = await prepareReport(`${fallback.taskKey}-witness`)
        const witnessMark = coordinatorTurns().length
        await parkReport(witness, witnessMark)
        blockedSyntheticPath = undefined
        const witnessMessage = await awaitDelivery(witness, witnessMark)
        await assertReplay(witness, witnessMark, witnessMessage)
        assert.equal(coordinatorTurns().length, turnMark + 2, "Only the fallback and the witness wake the coordinator")
        assert.equal(await correlatedMessage(fallback.taskKey), messageID)
        gate(`native fallback retains one correlated message after bridge return (plugin reload=${restart})`)
      }

      // The owning bridge answers normally, but its relay refuses the exact
      // coordinator synthetic route before forwarding it to the native daemon.
      for (const restart of [false, true]) {
        stage = `report outbox recovery (restart=${restart})`
        const taskKey = restart ? "outbox-restart" : "outbox-live"
        const input = await prepareReport(taskKey)
        const turnMark = coordinatorTurns().length
        const pending = await parkReport(input, turnMark)
        if (restart) {
          const reloaded = await reloadWithoutPresence(async () => {
            assert.deepEqual(await savedReport(taskKey), pending, "Presence loss retains the pending report")
          })
          assert.deepEqual(missionReport(reloaded, taskKey), pending)
        }
        assert.equal(coordinatorTurns().length, turnMark, "The coordinator stays idle until admission is restored")
        blockedSyntheticPath = undefined
        const messageID = await awaitDelivery(input, turnMark)
        await assertReplay(input, turnMark, messageID)
        gate(`durable report outbox recovery and one-message replay (plugin restart=${restart})`)
      }
      stage = "presence restart and durable replay"
      const beforeRestart = await readSnapshot()
      const original = beforeRestart.missions.find(mission => mission.id === started.mission.id).tasks.find(item => item.key === task.taskKey)
      assert.deepEqual([original.status, original.admissionId, original.report?.outcome],
        ["completed", assignmentID, "completed"])
      const reloaded = await reloadWithoutPresence(async () => {
        assert.deepEqual((await readSnapshot()).missions, beforeRestart.missions,
          "Presence loss alone retains active Mission executors without changing the journal")
      })
      assert.deepEqual(reloaded.missions, beforeRestart.missions)
      const admissionsBeforeReplay = actorAdmissions
      const mark = requests.length
      const replayed = await invoke("delegate", assignment)
      assert.equal(replayed.disposition, "existing")
      assert.deepEqual(replayed.mission.tasks.find(item => item.key === task.taskKey), original,
        "Replay returns the completed task with its original report and admission")
      await client.session.wait({ sessionID: actorID })
      assert.equal(actorAdmissions, admissionsBeforeReplay, "Replay never dispatches another native prompt")
      assert(!requests.slice(mark).some(request => request.session === actorID), "Replay never wakes the actor")
      const afterRestart = await readSnapshot()
      assert.deepEqual(afterRestart.missions, beforeRestart.missions)
      assert.equal((await client.server.info()).pid, info.pid)
      gate("presence retention, fresh activation, and completed assignment replay without redispatch")
      stage = "managed root busy reuse retains its original creation ownership"
      const managedReuse = await invoke("delegate", { ...task, taskKey: "managed-reuse-source" })
      const managedReuseSession = managedReuse.mission.tasks.find(value => value.key === "managed-reuse-source").actorSessionId
      const managedReuseActor = await client.session.get({ sessionID: managedReuseSession })
      assert.equal(managedReuseActor.parentID, undefined)
      assert.equal(managedReuseActor.agent, task.execution.agent)
      assert.deepEqual(managedReuseActor.model, task.execution.model)
      await client.session.wait({ sessionID: managedReuseSession }, { signal: AbortSignal.timeout(20_000) })
      await probeEnvironment(managedReuseSession, "changed")
      blockNext()
      await client.session.prompt({ sessionID: managedReuseSession, text: "Busy managed actor before reused assignment" })
      await until(() => heldSessions.size > 0)
      const beforeManagedReuse = await client.session.list({ location, limit: 32 })
      await setConfig("server", { environmentVariables: { CN_MIGRATION_TEST: "managed-reuse-fresh" } })
      const reusedManagedInput = { ...task, taskKey: "managed-reuse-queued", targetSessionID: managedReuseSession,
        executionMode: { kind: "independent", reason: "existing-root", explanation: "Reuse the same managed actor's durable native context without creating another root or changing its profile." } }
      const reusedManaged = await invoke("delegate", reusedManagedInput)
      assert.equal(reusedManaged.mission.tasks.find(value => value.key === reusedManagedInput.taskKey).actorSessionId, managedReuseSession)
      assert.equal(reusedManaged.mission.actors.find(value => value.sessionId === managedReuseSession).managed, true,
        "Reuse retains the original immutable managed cleanup provenance")
      assert.deepEqual((await client.session.list({ location, limit: 32 })).data.map(value => value.id).sort(),
        beforeManagedReuse.data.map(value => value.id).sort(), "Explicit managed reuse never creates another root")
      const managedInbox = await client.session.inbox.list({ sessionID: managedReuseSession })
      assert(managedInbox.some(item => item.id === reusedManaged.mission.tasks.find(value => value.key === reusedManagedInput.taskKey).admissionId),
        "Busy managed root retains the second durable assignment without a new creation identity")
      for (const id of heldSessions.keys()) release(id)
      await client.session.wait({ sessionID: managedReuseSession }, { signal: AbortSignal.timeout(20_000) })
      assert.deepEqual((await client.session.get({ sessionID: managedReuseSession })).model, managedReuseActor.model)
      await probeEnvironment(managedReuseSession, "managed-reuse-fresh")
      gate("managed root creation, environment and busy reuse preserve original ownership and durable queue")
    } catch (error) {
      throw new Error(`${stage}: ${error.message}`, { cause: error })
    }
  }, {
    observeNativeRequest(method, pathname) {
      if (method === "POST" && pathname === actorPromptPath) actorAdmissions++
    },
    rejectNativeRequest(method, pathname) {
      if (method !== "POST" || pathname !== blockedSyntheticPath) return false
      refusedAdmissions++
      return true
    },
  })
}
