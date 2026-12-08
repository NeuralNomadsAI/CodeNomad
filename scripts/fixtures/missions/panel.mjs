import assert from "node:assert/strict"
import { fixturePaginationGuard } from "../../native-fixture-guards.mjs"
import { missionRpc as CODENOMAD_MISSIONS_RPC } from "../missions-native.mjs"
import { invocation, task, withMissionTools } from "../missions-native-tools.mjs"

const gate = label => console.log(`PASS ${label}`)

export async function panel() {
  await withMissionTools(async fixture => {
    const { client, location, http, missionURL, play, createPrepared, invoke, control, stop } = fixture
    let stage = "setup"
    try {
      stage = "many actors and tasks"
      // A mission of 12 actors and 107 tasks: managed roots, revisions, a paged
      // mission.inspect, Pause/Play/Stop receipts for every actor through the typed
      // RPC outputs, and a cleanup deletion of every managed root.
      const wide = (await createPrepared({ requestID: "native-wide", objective: "Many actors and tasks", template: "custom" })).mission
      const wideCoordinator = wide.coordinatorSessionId
      await play(wide)
      const wideActors = []
      for (let index = 0; index < 11; index++) {
        const delegatedWide = await invoke("delegate", { ...task, missionID: wide.id, taskKey: `wide-actor-${index}` }, wideCoordinator, `wide-actor-${index}`)
        wideActors.push(delegatedWide.mission.tasks.find(value => value.key === `wide-actor-${index}`).actorSessionId)
      }
      for (const sessionID of wideActors) await client.session.wait({ sessionID }, { signal: AbortSignal.timeout(20_000) })
      let wideMap
      for (let added = 0; added < 96; added += 24) {
        wideMap = (await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions.find(mission => mission.id === wide.id)
        await invoke("revise", { missionID: wide.id, expectedRevision: wideMap.revision, requestID: `wide-plan-${added}`, reason: "More declared work",
          addTasks: Array.from({ length: 24 }, (_, offset) => ({ taskKey: `wide-task-${added + offset}`, title: `Wide task ${added + offset}`,
            brief: `Declared work ${added + offset}. ${"Detail ".repeat(200)}`, role: "reviewer", execution: task.execution, blockedBy: [] })) }, wideCoordinator, `wide-plan-${added}`)
      }
      wideMap = (await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).missions.find(mission => mission.id === wide.id)
      assert.deepEqual([wideMap.actors.length, wideMap.tasks.length], [12, 107])
      // The model-facing map pages instead of returning every brief at once.
      const inspectWide = async (input, callID) => {
        const content = await client.rpc(invocation).invoke({ tool: "inspect", input, sessionID: wideCoordinator, callID }, { location })
        assert.ok(content.length <= 100_000, `inspect result of ${content.length} characters`)
        return JSON.parse(content)
      }
      const firstWide = await inspectWide({ missionID: wide.id }, "wide-inspect")
      assert.equal(firstWide.mission.objective, wideMap.objective)
      const wideKeys = firstWide.mission.tasks.map(value => value.key)
      for (let offset = firstWide.taskPage.nextTaskOffset; offset !== undefined;) {
        const page = await inspectWide({ missionID: wide.id, taskOffset: offset }, `wide-inspect-${offset}`)
        wideKeys.push(...page.mission.tasks.map(value => value.key))
        assert(page.taskPage.nextTaskOffset === undefined || page.taskPage.nextTaskOffset > offset)
        offset = page.taskPage.nextTaskOffset
      }
      assert.deepEqual(wideKeys, wideMap.tasks.map(value => value.key), "The pages read every task once, in map order")
      const wideAction = async action => {
        wideMap = await control(wideMap, action, `native-wide-${action}-${wideMap.revision}`)
      }
      await wideAction("pause")
      assert.deepEqual([wideMap.runState, wideMap.control.pending.length, wideMap.control.receipts.length], ["paused", 0, 12])
      await wideAction("start")
      assert.deepEqual([wideMap.runState, wideMap.control.pending.length, wideMap.control.receipts.length], ["running", 0, 12])
      await Promise.all([wideCoordinator, ...wideActors].map(sessionID => client.session.wait({ sessionID }, { signal: AbortSignal.timeout(20_000) })))
      const widePanel = (await http({ method: "GET", url: `${missionURL}?include=${wide.id}` })).json()
      // The panel's map holds a page of the tasks; the task route reads the rest in display order.
      const panelWide = widePanel.missions.find(mission => mission.id === wide.id)
      assert.deepEqual([panelWide.taskPage.total, panelWide.taskPage.end], [107, 50])
      // Opt-in display transport over the real plugin and route: exact compact map in
      // byte-bounded slices, independent of the current UI's list contract.
      const directPanel = await client.rpc(CODENOMAD_MISSIONS_RPC).panelPage({ source: "mission", missionID: wide.id }, { location })
      assert.equal(directPanel.available, true, JSON.stringify(directPanel))
      const directoryInput = { source: "summaries", initial: true, window: { offset: 0 } }
      const directoryWindow = await client.rpc(CODENOMAD_MISSIONS_RPC).panelPage(directoryInput, { location })
      assert.equal(directoryWindow.available, true)
      assert.ok(Number.isSafeInteger(directoryWindow.finishHighWater))
      assert.equal(directoryWindow.page.total, directoryWindow.window.end - directoryWindow.window.offset)
      assert.ok(directoryWindow.page.total <= 50)
      assert.ok(directoryWindow.page.pieces.every(piece => !piece.text.includes('"actorSessionIds"')))
      const directoryHTTP = await http({ method: "POST", url: `${missionURL}/panel-page`, payload: directoryInput })
      assert.equal(directoryHTTP.statusCode, 200, directoryHTTP.body)
      assert.ok(directoryHTTP.bytes <= 65_536)
      assert.deepEqual(directoryHTTP.json(), directoryWindow)
      const selectedHeader = await client.rpc(CODENOMAD_MISSIONS_RPC).panelPage({ source: "mission", missionID: wide.id, header: true }, { location })
      assert.equal(selectedHeader.available, true)
      assert.equal(selectedHeader.header, true)
      const headerValue = JSON.parse(selectedHeader.page.pieces.map(piece => piece.text).join(""))
      assert.deepEqual([headerValue.root.id, headerValue.root.actors, headerValue.root.tasks, headerValue.collections.actors.total], [wide.id, undefined, undefined, 12])
      assert.equal(headerValue.control.pending, 0)
      const actorWindow = await client.rpc(CODENOMAD_MISSIONS_RPC).panelPage({ source: "mission", missionID: wide.id, field: "actors", window: { offset: 1 } }, { location })
      assert.equal(actorWindow.available, true)
      assert.deepEqual([actorWindow.window.offset, actorWindow.window.end, actorWindow.window.total], [1, 12, 12])
      const headerHTTP = await http({ method: "POST", url: `${missionURL}/panel-page`, payload: { source: "mission", missionID: wide.id, header: true } })
      assert.ok(headerHTTP.bytes <= 65536)
      assert.deepEqual(headerHTTP.json(), selectedHeader)
      const rawInput = { source: "mission", missionID: wide.id, field: "actors", text: true, window: { offset: 0 } }
      const rawRPC = await client.rpc(CODENOMAD_MISSIONS_RPC).panelPage(rawInput, { location })
      assert.equal(rawRPC.available, true); assert.equal(rawRPC.text, true)
      assert.deepEqual(JSON.parse(JSON.parse(rawRPC.page.pieces.map(piece => piece.text).join(""))), panelWide.actors)
      const rawHTTP = await http({ method: "POST", url: `${missionURL}/panel-page`, payload: rawInput })
      assert.ok(rawHTTP.bytes <= 65536); assert.deepEqual(rawHTTP.json(), rawRPC)
      assert.deepEqual(headerValue.tasks.page, panelWide.taskPage)
      gate("bounded inventory windows, durable finish baseline and selected header over native RPC plus HTTP")
      const activityContext = await client.rpc(CODENOMAD_MISSIONS_RPC).panelPage({ source: "activity", missionID: wide.id }, { location })
      assert.deepEqual([activityContext.available, activityContext.phase], [true, "context"])
      const livePanel = await http({ method: "POST", url: `${missionURL}/panel-page`, payload: { source: "activity", missionID: wide.id } })
      assert.ok(livePanel.bytes <= 65_536)
      const liveObservation = livePanel.json()
      assert.deepEqual([liveObservation.available, liveObservation.phase, liveObservation.page.next], [true, "observed", undefined])
      const liveActors = JSON.parse(liveObservation.page.pieces[0].text)
      assert.deepEqual([liveActors.context.actorPage.total, liveActors.activity.actors.length], [12, 12])
      const markContext = await client.rpc(CODENOMAD_MISSIONS_RPC).panelPage({ source: "marks" }, { location })
      assert.deepEqual([markContext.available, markContext.phase], [true, "context"])
      assert.deepEqual(await client.rpc(invocation).panelShape({ available: false, reason: "damaged" }, { location }), { available: false, reason: "damaged" })
      for (const invalid of [{ available: true, projectID: wideMap.projectID, source: "summaries" }, { available: false },
        { ...directPanel, page: {} }, { ...directPanel, available: "true" }]) {
        await assert.rejects(client.rpc(invocation).panelShape(invalid, { location }), error => error.type === "rpc.invalid_output", JSON.stringify(invalid))
      }
      let panelCursor
      const advancePanel = fixturePaginationGuard()
      const panelText = []
      do {
        const response = await http({ method: "POST", url: `${missionURL}/panel-page`,
          payload: { source: "mission", missionID: wide.id, ...(panelCursor ? { cursor: panelCursor } : {}) } })
        assert.equal(response.statusCode, 200, response.body)
        assert.ok(response.bytes <= 65_536, `${response.bytes} display bytes`)
        const result = response.json()
        assert.equal(result.available, true, response.body)
        for (const piece of result.page.pieces) {
          assert.equal((panelText[piece.index] ?? "").length, piece.offset)
          panelText[piece.index] = (panelText[piece.index] ?? "") + piece.text
        }
        panelCursor = result.page.next
        advancePanel(panelCursor && JSON.stringify(panelCursor))
      } while (panelCursor)
      assert.deepEqual(JSON.parse(panelText[0]), panelWide)
      const panelKeys = panelWide.tasks.slice(0, panelWide.taskPage.end).map(value => value.key)
      for (let offset = panelWide.taskPage.end; offset < panelWide.taskPage.total;) {
        const page = (await http({ method: "GET", url: `${missionURL}/${wide.id}/tasks?order=${encodeURIComponent(panelWide.taskPage.order)}&offset=${offset}` })).json()
        assert.equal(page.available, true, JSON.stringify(page))
        panelKeys.push(...page.tasks.map(value => value.key))
        assert(page.taskPage.end > offset)
        offset = page.taskPage.end
      }
      assert.deepEqual(panelKeys, wideMap.tasks.map(value => value.key), "The panel's pages read every task once, in display order")
      wideMap = await stop(wideMap, `native-wide-stop-${wideMap.revision}`)
      assert.deepEqual([wideMap.status, wideMap.control.pending.length, wideMap.control.receipts.length], ["stopped", 0, 12])
      const wideDeleted = await http({ method: "DELETE", url: `${missionURL}/${wide.id}`,
        payload: { requestId: "native-wide-delete", expectedRevision: wideMap.revision, deleteManagedSessions: true } })
      assert.equal(wideDeleted.statusCode, 200, wideDeleted.body)
      assert.deepEqual([wideDeleted.json().cleanup.removed, wideDeleted.json().cleanup.pending], [11, 0])
      for (const sessionID of wideActors) await assert.rejects(client.session.get({ sessionID }), "Cleanup removes every managed root")
      assert.equal((await client.session.get({ sessionID: wideCoordinator })).id, wideCoordinator)
      gate("a mission beyond eight actors and 96 tasks: managed roots, revisions, paged inspect, panel task pages, Pause/Play/Stop receipts and cleanup deletion")
    } catch (error) {
      throw new Error(`${stage}: ${error.message}`, { cause: error })
    }
  })
}
