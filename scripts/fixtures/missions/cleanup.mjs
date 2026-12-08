import assert from "node:assert/strict"
import { missionRpc as CODENOMAD_MISSIONS_RPC } from "../missions-native.mjs"
import { task, withMissionTools } from "../missions-native-tools.mjs"
import { isDeepStrictEqual } from "node:util"
import { assertDocumentDeletion } from "./receipts.mjs"

const gate = label => console.log(`PASS ${label}`)

export async function cleanup() {
  await withMissionTools(async fixture => {
    const { client, location, http, missionURL, play, createPrepared, invoke } = fixture
    let stage = "setup"
    try {
      stage = "lifecycle CRUD and transcript preservation"
      const crudInput = { requestID: "native-crud-create", objective: "Keep this conversation", notes: "CRUD fixture", template: "custom", prepared: true }
      const crudCreated = await createPrepared(crudInput)
      const crudReplay = await client.rpc(CODENOMAD_MISSIONS_RPC).create(crudInput, { location })
      assert.equal(crudReplay.mission.id, crudCreated.mission.id)
      assert.equal(crudReplay.mission.coordinatorSessionId, crudCreated.mission.coordinatorSessionId)
      await assert.rejects(client.rpc(CODENOMAD_MISSIONS_RPC).create({ ...crudInput, objective: "Different creation" }, { location }),
        error => error.type === "mission.rejected" && error.data?.code === "request-conflict"
          && isDeepStrictEqual(error.data.noEffect, { requestID: crudInput.requestID, missionID: crudCreated.mission.id }),
        "Native creation rejects a changed contract with an exact pre-effect request-conflict receipt")
      const crudCoordinator = crudCreated.mission.coordinatorSessionId
      await client.session.prompt({ sessionID: crudCoordinator, text: "Conversation retained by tombstone" })
      await client.session.wait({ sessionID: crudCoordinator }, { signal: AbortSignal.timeout(20_000) })
      const messagesBefore = await client.message.list({ sessionID: crudCoordinator, limit: { order: "asc", limit: 50 } })
      const crudUpdated = await client.rpc(CODENOMAD_MISSIONS_RPC).update({
        missionID: crudCreated.mission.id, requestID: "native-crud-update", expectedRevision: crudCreated.mission.revision,
        objective: "Updated but retained", notes: "Updated notes",
      }, { location })
      const updateReplay = await client.rpc(CODENOMAD_MISSIONS_RPC).update({
        missionID: crudCreated.mission.id, requestID: "native-crud-update", expectedRevision: crudCreated.mission.revision,
        objective: "Updated but retained", notes: "Updated notes",
      }, { location })
      assert.equal(updateReplay.mission.revision, crudUpdated.mission.revision)
      assert.equal(updateReplay.mission.notes, "Updated notes")
      stage = "native mutation errors through HTTP routes"
      const rejectedMutation = async (method, suffix, payload, status, code) => {
        const response = await http({ method, url: missionURL + suffix, payload })
        assert.equal(response.statusCode, status, `${method} ${suffix}: ${response.body}`)
        assert.equal(response.json().code, code)
      }
      await rejectedMutation("PATCH", `/${crudCreated.mission.id}`, {
        requestId: "stale-update", expectedRevision: 1, objective: "Stale edit",
      }, 409, "revision-conflict")
      await rejectedMutation("DELETE", `/${crudCreated.mission.id}`, {
        requestId: "stale-delete", expectedRevision: 1,
      }, 409, "revision-conflict")
      const beforeCreationConflict = await client.session.list({ location, limit: 32 })
      const conflictingCreation = { requestId: crudInput.requestID, objective: "Different creation", template: "custom" }
      // POST adds prepared:true. Healthy existing-create evidence certifies this
      // exact pre-effect rejection, so admission drains instead of parking a hold.
      // Ordinary/unknown/post-effect errors still park; real-route regressions cover
      // their exact/changed retries without weakening creation-uncertain/conflict.
      await rejectedMutation("POST", "", conflictingCreation, 409, "request-conflict")
      await rejectedMutation("POST", "", conflictingCreation, 409, "request-conflict")
      // A retry differing from the first HTTP contract of this request is refused by the route itself.
      await rejectedMutation("POST", "", { ...conflictingCreation, objective: "Changed contract" }, 409, "creation-conflict")
      assert.deepEqual(await client.session.list({ location, limit: 32 }), beforeCreationConflict,
        "Native pre-effect conflicts and HTTP retries never create another coordinator")
      await rejectedMutation("PATCH", `/${crudCreated.mission.id}`, {
        requestId: "native-crud-update", expectedRevision: 1, objective: "Different edit",
      }, 409, "request-conflict")
      for (const method of ["PATCH", "DELETE"]) await rejectedMutation(method, "/msn_unknown", {
        requestId: `unknown-${method}`, expectedRevision: 1, ...(method === "PATCH" ? { objective: "Unknown" } : {}),
      }, 404, "mission-not-found")
      assert.equal((await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location }))
        .missions.find(mission => mission.id === crudCreated.mission.id).revision, crudUpdated.mission.revision)
      const deletion = { missionID: crudCreated.mission.id, requestID: "native-crud-delete", expectedRevision: crudUpdated.mission.revision }
      const deleted = assertDocumentDeletion(await client.rpc(CODENOMAD_MISSIONS_RPC).delete(deletion, { location }), deletion, crudUpdated.mission.objective)
      assert.deepEqual(await client.rpc(CODENOMAD_MISSIONS_RPC).delete(deletion, { location }), deleted)
      await rejectedMutation("DELETE", `/${crudCreated.mission.id}`, {
        requestId: deletion.requestID, expectedRevision: 1,
      }, 409, "request-conflict")
      const afterDeleteSnapshot = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
      assert(!afterDeleteSnapshot.missions.some(mission => mission.id === crudCreated.mission.id), "Tombstone hides the mission map")
      assert.equal((await client.session.get({ sessionID: crudCoordinator })).id, crudCoordinator, "Tombstone preserves the coordinator session")
      const messagesAfter = await client.message.list({ sessionID: crudCoordinator, limit: { order: "asc", limit: 50 } })
      assert.deepEqual(messagesAfter, messagesBefore, "Tombstone preserves the native conversation transcript")
      gate("lifecycle CRUD replay, structured HTTP/RPC conflicts, tombstone and exact transcript preservation")
      stage = "optional managed specialist cleanup"
      const cleanup = await createPrepared({
        requestID: "native-cleanup-create", objective: "Clean only owned specialists", template: "custom",
      })
      const cleanupCoordinator = cleanup.mission.coordinatorSessionId
      await play(cleanup.mission)
      const managedTask = await invoke("delegate", { ...task, missionID: cleanup.mission.id, taskKey: "managed-cleanup" }, cleanupCoordinator, "cleanup-managed")
      const managedSession = managedTask.mission.tasks.find(task => task.key === "managed-cleanup").actorSessionId
      await client.session.wait({ sessionID: managedSession }, { signal: AbortSignal.timeout(20_000) })
      const reusedSession = await client.session.create({ location, title: "Pre-existing specialist", agent: "reviewer", model: task.execution.model })
      const reusedTask = await invoke("delegate", { ...task, missionID: cleanup.mission.id, taskKey: "reused-cleanup", targetSessionID: reusedSession.id }, cleanupCoordinator, "cleanup-reused")
      await client.session.wait({ sessionID: reusedSession.id }, { signal: AbortSignal.timeout(20_000) })
      const cleanupRequest = { requestId: "native-cleanup-delete", expectedRevision: reusedTask.revision, deleteManagedSessions: true }
      let cleanupReceipt
      for (let replay = 0; replay < 2; replay++) {
        const response = await http({ method: "DELETE", url: `${missionURL}/${cleanup.mission.id}`, payload: cleanupRequest })
        assert.equal(response.statusCode, 200, response.body)
        const result = response.json()
        assert.equal(result.deleted, true)
        assert.equal(result.cleanup.missionID, cleanup.mission.id)
        assert.equal(result.cleanup.requestID, cleanupRequest.requestId)
        assert.equal(result.cleanup.expectedRevision, cleanupRequest.expectedRevision)
        assert.equal(result.cleanup.deleteManagedSessions, true)
        assert.equal(result.cleanup.removed, 1)
        assert.equal(result.cleanup.pending, 0)
        assert.equal(result.cleanup.retained, 0, "Reused roots are excluded from immutable cleanup targets")
        if (cleanupReceipt) assert.deepEqual(result, cleanupReceipt, "Exact deletion replay retains the same cleanup receipt")
        cleanupReceipt = result
      }
      await assert.rejects(client.session.get({ sessionID: managedSession }), "Opt-in cleanup removes the managed specialist")
      assert.equal((await client.session.get({ sessionID: reusedSession.id })).id, reusedSession.id, "Cleanup preserves reused conversations")
      assert.equal((await client.session.get({ sessionID: cleanupCoordinator })).id, cleanupCoordinator, "Cleanup preserves the coordinator")
      await rejectedMutation("DELETE", `/${cleanup.mission.id}`, { ...cleanupRequest, deleteManagedSessions: false }, 409, "request-conflict")
      gate("opt-in managed specialist deletion preserves coordinator and reused session")
      stage = "settled deletion purge"
      // Twenty newer settled deletions push both earlier ones past the retained cleanup
      // history: native storage.remove clears their entries, their deletion records stay.
      for (let index = 0; index < 20; index++) {
        const extra = await createPrepared({ requestID: `native-purge-${index}`, objective: `Purge fixture ${index}`, template: "custom" })
        const purgeDeletion = {
          missionID: extra.mission.id, requestID: `native-purge-delete-${index}`, expectedRevision: extra.mission.revision,
        }
        assertDocumentDeletion(await client.rpc(CODENOMAD_MISSIONS_RPC).delete(purgeDeletion, { location }), purgeDeletion, extra.mission.objective)
      }
      const purgedSnapshot = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
      assert.equal(purgedSnapshot.discardedEvents, 0)
      assert.equal(purgedSnapshot.cleanupUnavailable, undefined)
      assert.equal(purgedSnapshot.cleanups.length, 20, "The newest settled deletions stay as cleanup history")
      assert(!purgedSnapshot.cleanups.some(item => [crudCreated.mission.id, cleanup.mission.id].includes(item.missionID)), "Purged deletions leave the journal")
      assert.deepEqual(await client.rpc(CODENOMAD_MISSIONS_RPC).delete(deletion, { location }), deleted, "A purged deletion replays its exact document cleanup acknowledgement")
      const purgedReplay = await http({ method: "DELETE", url: `${missionURL}/${cleanup.mission.id}`, payload: cleanupRequest })
      assert.equal(purgedReplay.statusCode, 200, purgedReplay.body)
      assert.deepEqual(purgedReplay.json(), cleanupReceipt, "A purged cleanup replays its exact receipt")
      await rejectedMutation("DELETE", `/${cleanup.mission.id}`, { ...cleanupRequest, deleteManagedSessions: false }, 409, "request-conflict")
      await assert.rejects(client.rpc(CODENOMAD_MISSIONS_RPC).create(crudInput, { location }),
        error => error.type === "mission.rejected" && error.data?.code === "mission-deleted", "A purged mission cannot be recreated")
      // A tombstone answers a changed creation with request-conflict; only its record remains after removal.
      await assert.rejects(client.rpc(CODENOMAD_MISSIONS_RPC).create({ ...crudInput, objective: "Different creation" }, { location }),
        error => error.type === "mission.rejected" && error.data?.code === "mission-deleted", "Native storage.remove cleared the purged creation event")
      assert.equal((await client.session.get({ sessionID: crudCoordinator })).id, crudCoordinator, "Purging preserves conversations")
      gate("settled deletion purge frees journal entries and keeps recreation and replay evidence")
    } catch (error) {
      throw new Error(`${stage}: ${error.message}`, { cause: error })
    }
  })
}
