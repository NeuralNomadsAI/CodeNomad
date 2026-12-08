import assert from "node:assert/strict"

// Unified documents retain their exact cleanup acknowledgement, even with no actor deletion.
export const assertDocumentDeletion = (result, input, objective) => {
  const cleanup = result.cleanup
  assert.match(cleanup?.deletionID, /^evt_[a-z0-9_]+$/)
  assert.ok(Number.isSafeInteger(cleanup.createdAt) && cleanup.createdAt > 0)
  assert.deepEqual(result, { deleted: true, cleanup: {
    missionID: input.missionID, deletionID: cleanup.deletionID, requestID: input.requestID,
    expectedRevision: input.expectedRevision, deleteManagedSessions: false, objective, createdAt: cleanup.createdAt,
    removed: 0, retained: 0, pending: 0, documentPending: false, reasons: [],
  } })
  return result
}
