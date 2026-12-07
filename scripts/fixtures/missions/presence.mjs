import assert from "node:assert/strict"
import { missionRpc as CODENOMAD_MISSIONS_RPC } from "../missions-native.mjs"
import { task, withMissionTools } from "../missions-native-tools.mjs"
import path from "node:path"
import { readFile, writeFile } from "node:fs/promises"

const gate = label => console.log(`PASS ${label}`)

export async function presence() {
  let blockedSyntheticPath
  let refusedAdmissions = 0
  await withMissionTools(async fixture => {
    const { client, root, location, play, requests, until, setConfig,
      blockNext, hideBridge, hidePresence, heldSessions, release } = fixture
    const coordinator = await client.session.create({ location, title: "Missions fixture coordinator" })
    const invoke = (tool, input, sessionID = coordinator.id, callID) =>
      fixture.invoke(tool, input, sessionID, callID)
    let stage = "setup"
    try {
      const info = await client.server.info()
      await setConfig("server", { environmentVariables: { MISSION_FIXTURE: "changed" } })
      const started = await invoke("inspect", { start: { objective: "Check durable reports", template: "custom" } })
      await play(started.mission)
      const existingActor = await client.session.create({ location, title: "Existing durable fixture actor", ...task.execution })
      const actorID = existingActor.id
      await invoke("delegate", { ...task, targetSessionID: actorID })
      await client.session.wait({ sessionID: actorID })
      const probe = async (sessionID, expected) => {
        const file = path.join(root, "environment.json")
        await writeFile(path.join(root, "probe.cjs"), `require('node:fs').writeFileSync(${JSON.stringify(file)}, JSON.stringify(process.env.MISSION_FIXTURE))`)
        await client.session.shell({ sessionID, command: "node probe.cjs" })
        assert.equal(JSON.parse(await readFile(file, "utf8")), expected)
      }
      const coordinatorTurns = () => requests.filter(request => request.session === coordinator.id)
      const savedReport = async taskKey => {
        const { missions } = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
        return missions.find(mission => mission.id === started.mission.id).tasks.find(task => task.key === taskKey).report
      }
      const prepareReport = async taskKey => {
        await invoke("delegate", { ...task, taskKey, targetSessionID: actorID })
        await client.session.wait({ sessionID: actorID }, { signal: AbortSignal.timeout(20_000) })
        return { taskKey, outcome: "completed", summary: `Recovered report ${taskKey}` }
      }
      const assertDeliveredOnce = async (input, turnMark) => {
        await until(() => coordinatorTurns().slice(turnMark).find(request => request.messages.includes(input.summary)),
          `a new coordinator turn consumes ${input.taskKey}`)
        await until(() => savedReport(input.taskKey).then(report => report.notificationStatus === "admitted", () => false),
          `the journal acknowledges ${input.taskKey}`)
        await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
        assert.equal(coordinatorTurns().length, turnMark + 1, "The report wakes the coordinator exactly once")
        assert.equal((await invoke("report", input, actorID)).disposition, "existing")
        await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
        assert.equal(coordinatorTurns().length, turnMark + 1, "Exact replay does not wake the coordinator again")
        const transcript = await client.message.list({ sessionID: coordinator.id, limit: { order: "asc", limit: 100 } })
        assert.equal(transcript.data.filter(message => message.type === "synthetic"
          && message.metadata?.["codenomad.mission"]?.taskKey === input.taskKey).length, 1)
      }

      stage = "native report fallback without a bridge"
      const fallback = await prepareReport("outbox-fallback")
      const fallbackMark = coordinatorTurns().length
      const restoreBridge = await hideBridge()
      try {
        assert.equal((await invoke("report", fallback, actorID)).disposition, "reported")
        assert.equal((await savedReport(fallback.taskKey)).notificationStatus, "admitted")
        await assertDeliveredOnce(fallback, fallbackMark)
      } finally { await restoreBridge() }
      gate("native synthetic report fallback delivers once without a backend bridge")

      // The owning bridge answers normally, but its relay refuses the exact
      // coordinator synthetic route before forwarding it to the native daemon.
      for (const restart of [false, true]) {
        stage = `report outbox recovery (restart=${restart})`
        const taskKey = restart ? "outbox-restart" : "outbox-live"
        const input = await prepareReport(taskKey)
        const turnMark = coordinatorTurns().length
        const refusalMark = refusedAdmissions
        blockedSyntheticPath = `/api/session/${coordinator.id}/synthetic`
        let restorePresence
        try {
          assert.equal((await invoke("report", input, actorID)).disposition, "reported")
          assert.ok(refusedAdmissions > refusalMark, "The backend attempted native admission and the relay refused it")
          const pending = await savedReport(taskKey)
          assert.equal(pending.summary, input.summary)
          assert.equal(pending.notificationStatus, "pending")
          assert.equal(coordinatorTurns().length, turnMark, "A pending report does not wake the coordinator")
          if (restart) {
            restorePresence = await hidePresence()
            assert.deepEqual(await savedReport(taskKey), pending, "Presence loss retains the pending report")
            await client.location.reload({ signal: AbortSignal.timeout(20_000) })
            await until(async () => { try { await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location }); return false } catch { return true } })
          }
        } finally {
          await restorePresence?.()
        }
        assert.equal(coordinatorTurns().length, turnMark, "The coordinator stays idle until admission is restored")
        blockedSyntheticPath = undefined
        await assertDeliveredOnce(input, turnMark)
        gate(`durable report outbox recovery and one-message replay (plugin restart=${restart})`)
      }
      stage = "presence restart and durable replay"
      const beforeRestart = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
      const restorePresence = await hidePresence()
      try {
        assert.deepEqual((await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions, beforeRestart.missions,
          "Presence loss alone retains active Mission executors without changing the journal")
        await client.location.reload({ signal: AbortSignal.timeout(20_000) })
        await until(async () => { try { await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location }); return false } catch { return true } })
      } finally { await restorePresence() }
      await until(async () => { try { return Boolean(await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })) } catch { return false } })
      assert.equal((await invoke("delegate", { ...task, targetSessionID: actorID })).disposition, "existing")
      const afterRestart = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
      assert.deepEqual(afterRestart.missions, beforeRestart.missions)
      assert.equal((await client.server.info()).pid, info.pid)
      gate("presence retention, explicit private reload/re-registration, durable journal and idempotent root admission on the same daemon")
      stage = "managed root busy reuse retains its original creation ownership"
      const managedReuse = await invoke("delegate", { ...task, taskKey: "managed-reuse-source" })
      const managedReuseSession = managedReuse.mission.tasks.find(value => value.key === "managed-reuse-source").actorSessionId
      const managedReuseActor = await client.session.get({ sessionID: managedReuseSession })
      assert.equal(managedReuseActor.parentID, undefined)
      assert.equal(managedReuseActor.agent, task.execution.agent)
      assert.deepEqual(managedReuseActor.model, task.execution.model)
      await client.session.wait({ sessionID: managedReuseSession }, { signal: AbortSignal.timeout(20_000) })
      await probe(managedReuseSession, "changed")
      blockNext()
      await client.session.prompt({ sessionID: managedReuseSession, text: "Busy managed actor before reused assignment" })
      await until(() => heldSessions.size > 0)
      const beforeManagedReuse = await client.session.list({ location, limit: 32 })
      await setConfig("server", { environmentVariables: { MISSION_FIXTURE: "managed-reuse-fresh" } })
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
      await probe(managedReuseSession, "managed-reuse-fresh")
      gate("managed root creation, environment and busy reuse preserve original ownership and durable queue")
    } catch (error) {
      throw new Error(`${stage}: ${error.message}`, { cause: error })
    }
  }, {
    rejectNativeRequest(method, pathname) {
      if (method !== "POST" || pathname !== blockedSyntheticPath) return false
      refusedAdmissions++
      return true
    },
  })
}
