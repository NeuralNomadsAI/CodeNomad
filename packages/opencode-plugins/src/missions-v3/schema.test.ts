import assert from "node:assert/strict"
import path from "node:path"
import { describe, it } from "node:test"
import { ownedByProject } from "./schema"

describe("ownedByProject", () => {
  const root = path.resolve("/work/no-git-folder")
  it("accepts the project's own ID and `global` records inside its folder only", () => {
    assert.equal(ownedByProject("prj_new", undefined, "prj_new", root), true)
    assert.equal(ownedByProject("prj_other", root, "prj_new", root), false)
    assert.equal(ownedByProject("global", root, "prj_new", root), true)
    assert.equal(ownedByProject("global", path.join(root, "sub"), "prj_new", root), true)
    assert.equal(ownedByProject("global", path.resolve("/work/other-folder"), "prj_new", root), false)
    assert.equal(ownedByProject("global", path.resolve("/work/no-git-folder-2"), "prj_new", root), false)
    assert.equal(ownedByProject("global", undefined, "prj_new", root), false)
  })
})
