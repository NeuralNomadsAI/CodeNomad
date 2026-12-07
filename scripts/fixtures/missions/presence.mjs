import assert from "node:assert/strict"
import { missionRpc as CODENOMAD_MISSIONS_RPC } from "../missions-native.mjs"
import { task, withMissionTools } from "../missions-native-tools.mjs"
import path from "node:path"
import { readFile, writeFile } from "node:fs/promises"

const gate = label => console.log(`PASS ${label}`)

export async function presence() {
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
      // Without a CodeNomad bridge the plugin delivers a report through its own session API. It must wake its
      // coordinator once, whatever returns afterwards: the bridge, or the plugin after a reload.
      for (const restart of [false, true]) {
        stage = `report outbox recovery (restart=${restart})`
        const taskKey = restart ? "outbox-restart" : "outbox-live"
        const summary = `Recovered report ${taskKey}`
        await invoke("delegate", { ...task, taskKey, targetSessionID: actorID })
        await client.session.wait({ sessionID: actorID }, { signal: AbortSignal.timeout(20_000) })
        const restoreBridge = await hideBridge()
        let restorePresence
        try {
          const savedReport = await invoke("report", { taskKey, outcome: "completed", summary }, actorID)
          assert.equal(savedReport.disposition, "reported", "A missing bridge does not negate a saved durable report")
          assert.equal(savedReport.mission.reports.find(report => report.taskKey === taskKey)?.notificationStatus, "admitted")
          const delivered = (await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions[0]
          assert.equal(delivered.tasks.find(task => task.key === taskKey).report.summary, summary)
          assert.equal(delivered.tasks.find(task => task.key === taskKey).report.notificationStatus, "admitted")
          await until(() => requests.some(request => request.session === coordinator.id && request.messages.includes(summary)))
          if (restart) {
            restorePresence = await hidePresence()
            assert.equal((await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions[0]
              .reports.find(report => report.taskKey === taskKey)?.notificationStatus, "admitted",
            "Presence loss retains active Mission executors and the delivered report")
            await client.location.reload({ signal: AbortSignal.timeout(20_000) })
            await until(async () => { try { await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location }); return false } catch { return true } })
          }
        } finally {
          await restoreBridge()
          await restorePresence?.()
        }
        await until(() => requests.some(request => request.session === coordinator.id && request.messages.includes(summary)))
        // After a reload Missions registers again with the returning plugin: until then its RPC is unavailable.
        await until(() => client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location }).then(snapshot => snapshot.missions[0]
          .reports.find(report => report.taskKey === taskKey)?.notificationStatus === "admitted", () => false))
        await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
        const count = requests.filter(request => request.session === coordinator.id).length
        assert.equal((await invoke("report", { taskKey, outcome: "completed", summary }, actorID)).disposition, "existing")
        await client.session.wait({ sessionID: coordinator.id }, { signal: AbortSignal.timeout(20_000) })
        assert.equal(requests.filter(request => request.session === coordinator.id).length, count, "Acknowledged report replay does not wake the coordinator again")
        const transcript = await client.message.list({ sessionID: coordinator.id, limit: { order: "asc", limit: 100 } })
        assert.equal(transcript.data.filter(message => message.type === "synthetic"
          && message.metadata?.["codenomad.mission"]?.taskKey === taskKey).length, 1, "One correlated native report survives recovery and replay")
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
  })
}
