import assert from "node:assert/strict"
import { setTimeout as delay } from "node:timers/promises"
import { missionRpc as CODENOMAD_MISSIONS_RPC } from "../missions-native.mjs"
import { task, withMissionTools } from "../missions-native-tools.mjs"


const gate = label => console.log(`PASS ${label}`)

export async function lifecycle() {
  const trace = process.env.CN_MISSION_STOP_TRACE === "1"
  let blockedInterrupt
  const retryInterrupts = []
  let pendingInterrupts
  await withMissionTools(async fixture => {
    const { client, location, http, missionURL, requests, until, invoke, heldSessions, blockSessions, stop, serverOutput } = fixture
    let stage = "setup"
    try {
      stage = "Play Pause Resume and terminal Stop"
      const preparedResponse = await http({ method: "POST", url: missionURL, payload: { requestId: "native-run-create", objective: "Controlled mission", template: "custom" } })
      assert.equal(preparedResponse.statusCode, 200, preparedResponse.body)
      let controlled = preparedResponse.json().mission
      assert.equal(controlled.runState, "prepared")
      const runCoordinator = controlled.coordinatorSessionId
      const requestFor = action => ({
        requestId: `native-${action}-${controlled.revision}`, expectedRevision: controlled.revision, action,
      })
      const sendControl = payload => http({ method: "POST", url: `${missionURL}/${controlled.id}/control`, payload })
      const runAction = async action => {
        const request = requestFor(action)
        const response = await sendControl(request)
        assert.equal(response.statusCode, 200, response.body)
        controlled = response.json().mission
        return request
      }
      const startRequest = await runAction("start")
      await until(() => requests.some(request => request.session === runCoordinator && request.messages.includes(`Start or resume existing mission ${controlled.id}`)))
      await client.session.wait({ sessionID: runCoordinator }, { signal: AbortSignal.timeout(20_000) })
      controlled = (await invoke("delegate", { ...task, missionID: controlled.id, taskKey: "running-worker" }, runCoordinator, "running-worker")).mission
      const runWorker = controlled.tasks.find(task => task.key === "running-worker").actorSessionId
      await client.session.wait({ sessionID: runWorker }, { signal: AbortSignal.timeout(20_000) })
      controlled = (await invoke("delegate", { ...task, missionID: controlled.id, taskKey: "reporting-worker" }, runCoordinator, "reporting-worker")).mission
      const reportWorker = controlled.tasks.find(task => task.key === "reporting-worker").actorSessionId
      await client.session.wait({ sessionID: reportWorker }, { signal: AbortSignal.timeout(20_000) })
      for (const sessionID of [runCoordinator, runWorker]) {
        blockSessions.add(sessionID)
        await client.session.prompt({ sessionID, text: "Hold execution until the mission control is applied" })
      }
      await until(() => heldSessions.has(runCoordinator) && heldSessions.has(runWorker))
      await runAction("pause")
      assert.equal(controlled.runState, "paused")
      await Promise.all([runCoordinator, runWorker].map(sessionID => client.session.wait({ sessionID }, { signal: AbortSignal.timeout(20_000) })))
      for (const sessionID of [runCoordinator, runWorker]) assert.equal((await client.session.get({ sessionID })).outcome, "interrupted")
      for (const release of heldSessions.values()) release()
      heldSessions.clear()
      const pausedRequests = requests.length
      controlled = (await invoke("report", { missionID: controlled.id, taskKey: "reporting-worker", outcome: "completed", summary: "Saved while paused", evidence: [], next: [] }, reportWorker, "paused-report")).mission
      const pausedReport = controlled.reports.find(report => report.taskKey === "reporting-worker")
      assert.equal(pausedReport?.notificationStatus, "pending")
      await delay(300)
      assert.equal(requests.length, pausedRequests, "Paused reports must not wake the coordinator")
      await runAction("start")
      await until(() => requests.slice(pausedRequests).some(request => request.session === runWorker && request.messages.includes("Resume your interrupted assignments")))
      await until(() => requests.slice(pausedRequests).some(request => request.session === runCoordinator && request.messages.includes("Start or resume existing mission")))
      await Promise.all([runCoordinator, runWorker].map(sessionID => client.session.wait({ sessionID }, { signal: AbortSignal.timeout(20_000) })))
      await until(async () => {
        controlled = (await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions.find(mission => mission.id === controlled.id)
        return controlled.reports.find(report => report.id === pausedReport.id)?.notificationStatus === "admitted"
      }, "the exact parked report remains recorded and is admitted after Resume")
      const parked = await client.session.synthetic({ sessionID: runWorker, text: "Pending mission input", resume: false,
        metadata: { "codenomad.mission": { missionID: controlled.id, kind: "assignment" } } })
      assert((await client.session.inbox.list({ sessionID: runWorker })).some(item => item.id === parked.id),
        "The synthetic input is queued on the worker before Stop")
      // Refuse the worker's interrupt before its queued input can be cancelled.
      const workerInterrupt = `/api/session/${runWorker}/interrupt`
      blockedInterrupt = workerInterrupt
      let sawInjectedPartial = false
      let sawWorkerRetry = false
      const assertRetryTargets = () => {
        assert.deepEqual(retryInterrupts.filter(path => !pendingInterrupts.includes(path)), [],
          "Stop retries interrupt only actors still pending in the saved receipt")
        sawWorkerRetry ||= sawInjectedPartial && retryInterrupts.includes(workerInterrupt)
        retryInterrupts.length = 0
      }
      controlled = await stop(controlled, requestFor("stop").requestId, async saved => {
        assertRetryTargets()
        if (!blockedInterrupt && !sawInjectedPartial) {
          assert.ok(saved.pending.includes(runWorker), "The refused worker stays pending")
          assert.ok((await client.session.inbox.list({ sessionID: runWorker })).some(item => item.id === parked.id),
            "The pending worker still has its queued input")
          sawInjectedPartial = true
        }
        pendingInterrupts = saved.pending.map(sessionID => `/api/session/${sessionID}/interrupt`)
      })
      assertRetryTargets()
      assert.ok(sawInjectedPartial, "The injected refusal produced a saved partial Stop")
      assert.ok(sawWorkerRetry, "Stop retries the refused worker's native interrupt")
      const acknowledgement = controlled.control.receipts.find(receipt => receipt.sessionID === runWorker)?.nativeAcknowledgement
      assert.equal(acknowledgement?.action, "stop")
      assert.equal(acknowledgement.descendants?.complete, true, "The retried Stop verifies the worker's native family is quiet")
      assert.deepEqual(acknowledgement.cancellations.find(item => item.inboxID === parked.id),
        { inboxID: parked.id, disposition: "native-acknowledged" }, "The worker's Stop receipt confirms cancellation")
      assert.ok(!(await client.session.inbox.list({ sessionID: runWorker })).some(item => item.id === parked.id))
      const restarted = await http({ method: "POST", url: `${missionURL}/${controlled.id}/control`, payload: { requestId: "restart-stopped", expectedRevision: controlled.revision, action: "start" } })
      assert.equal(restarted.statusCode, 409, restarted.body)
      assert.equal(restarted.json().code, "mission-finished")
      const staleStart = await http({ method: "POST", url: `${missionURL}/${controlled.id}/control`, payload: startRequest })
      assert.equal(staleStart.json().mission.status, "stopped", "Replaying an old Play cannot restart a stopped mission")
      assert.equal((await client.session.get({ sessionID: runWorker })).id, runWorker)
      gate("prepared Play, root Pause/Resume, parked report notification and irreversible Stop with exact partial replay")
      stage = "native outcome and queued idle boundary"
      const outcomeSession = await client.session.create({ location, title: "Private outcome boundary" })
      await client.session.prompt({ sessionID: outcomeSession.id, text: "Finish normally before detachment" })
      await client.session.wait({ sessionID: outcomeSession.id }, { signal: AbortSignal.timeout(20_000) })
      const previousOutcome = await client.session.get({ sessionID: outcomeSession.id })
      assert.equal(previousOutcome.outcome, "succeeded")
      const parkedOutcome = await client.session.synthetic({ sessionID: outcomeSession.id, text: "Already admitted work, not yet executed",
        delivery: "queue", resume: false })
      assert.ok((await client.session.inbox.list({ sessionID: outcomeSession.id })).some(item => item.id === parkedOutcome.id))
      await client.session.synthetic({ sessionID: outcomeSession.id, text: "Explicitly resume the existing private inbox", resume: true })
      await client.session.wait({ sessionID: outcomeSession.id }, { signal: AbortSignal.timeout(20_000) })
      const completedOutcome = await client.session.get({ sessionID: outcomeSession.id })
      assert.ok(completedOutcome.time.idle > previousOutcome.time.idle, "real queued execution publishes a newer idle boundary")
      gate("normal native outcome and distinct queued-but-unexecuted idle boundary")
    } catch (error) {
      throw new Error(`${stage}: ${error.message}`, { cause: error })
    } finally {
      if (trace) console.error(serverOutput())
    }
  }, {
    routeTrace: trace,
    observeNativeRequest(method, pathname) {
      if (pendingInterrupts && method === "POST" && pathname.endsWith("/interrupt")) retryInterrupts.push(pathname)
    },
    rejectNativeRequest(method, pathname) {
      if (method !== "POST" || pathname !== blockedInterrupt) return false
      blockedInterrupt = undefined
      return true
    },
  })
}
