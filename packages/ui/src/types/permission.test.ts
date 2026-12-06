import assert from "node:assert/strict"
import { describe, it } from "node:test"

import { canSavePermissionApproval, mergePermissionRequest, type PermissionRequest } from "./permission.ts"

describe("canSavePermissionApproval", () => {
  it("enables persistent approval only when save carries at least one non-empty pattern", () => {
    const base: PermissionRequest = {
      id: "permission-1",
      sessionID: "session-1",
      action: "bash",
      resources: ["echo hi"],
    }
    assert.equal(canSavePermissionApproval(undefined), false)
    assert.equal(canSavePermissionApproval(base), false)
    assert.equal(canSavePermissionApproval({ ...base, save: [] }), false)
    assert.equal(canSavePermissionApproval({ ...base, save: ["   "] }), false)
    assert.equal(canSavePermissionApproval({ ...base, save: ["*"] }), true)
  })
})

describe("mergePermissionRequest", () => {
  it("preserves native source metadata when duplicate payload omits it", () => {
    const previous: PermissionRequest = {
      id: "permission-1",
      sessionID: "session-1",
      action: "edit",
      resources: ["file-a.ts"],
      metadata: {
        path: "file-a.ts",
      },
      source: {
        type: "tool",
        messageID: "tool-message-1",
        id: "call-1",
      },
    }

    const next: PermissionRequest = {
      id: "permission-1",
      sessionID: "session-1",
      action: "edit",
      resources: ["file-b.ts"],
      metadata: {
        diff: "diff --git a/file-b.ts b/file-b.ts",
      },
    }

    const merged = mergePermissionRequest(previous, next)

    assert.equal(merged.sessionID, "session-1")
    assert.deepEqual((merged as any).resources, ["file-b.ts"])
    assert.equal(merged.metadata?.path, "file-a.ts")
    assert.equal(merged.metadata?.diff, "diff --git a/file-b.ts b/file-b.ts")
    assert.equal(merged.source?.id, "call-1")
    assert.equal(merged.source?.messageID, "tool-message-1")
  })
})
