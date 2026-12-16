import assert from "node:assert/strict"
import { stat, writeFile } from "node:fs/promises"
import path from "node:path"
import { isWorktreeError } from "@opencode/client"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { git, initRepository, request } from "./fixtures/workspaces-native.mjs"

let repo, linked, beforeNativeDelete, nativeDelete
let deleteAttempts = 0
await withCodenomadRs({
  cli: process.argv[2], git: false,
  async prepare({ root, env }) {
    repo = path.join(root, "project")
    linked = path.join(root, "linked")
    await initRepository(env, repo)
    git(env, repo, "worktree", "add", "-b", "linked-fixture", linked)
  },
  async onNativeRequest(req, _res, url) {
    if (req.method !== "DELETE" || url.pathname !== "/api/worktree") return
    deleteAttempts++
    await beforeNativeDelete()
    return (status, body) => { nativeDelete = { status, body } }
  },
}, async ({ client, openWorkspace, fetch, signal }) => {
  const workspace = await openWorkspace(repo)
  const native = { signal }
  const parent = await client.session.create({ location: workspace.location, title: "Synthetic family root" }, native)
  const seed = await client.session.create({ location: workspace.location, title: "Synthetic family child" }, native)
  const exported = await client.session.export({ sessionID: seed.id }, native)
  await client.session.remove({ sessionID: seed.id }, native)
  const child = await client.session.import({
    ...exported, location: workspace.location, info: { ...exported.info, parentID: parent.id },
  }, native)
  assert.equal(child.parentID, parent.id)

  const base = `/api/workspaces/${workspace.id}`
  const { worktrees } = await request(fetch, `${base}/worktrees?fresh=true`)
  const target = worktrees.find(entry => entry.branch === "linked-fixture")
  assert.ok(target)
  const move = await request(fetch, `${base}/sessions/${child.id}/worktree`, {
    method: "POST", body: { worktreeSlug: target.slug },
  })
  assert.equal(move.rootSessionId, parent.id)
  assert.equal(move.worktreeSlug, target.slug)
  assert.deepEqual(new Set(move.sessionIds), new Set([parent.id, child.id]))
  const assertLocation = async directory => {
    for (const { id } of [parent, child]) {
      assert.equal(path.resolve((await client.session.get({ sessionID: id }, native)).location.directory), path.resolve(directory))
    }
  }
  await assertLocation(linked)

  // The actual Git remove sees a dirty checkout only after both sessions have been evacuated.
  beforeNativeDelete = async () => {
    await assertLocation(repo)
    await writeFile(path.join(linked, "dirty-after-preflight.txt"), "preserve this file\n")
  }
  const refused = await fetch(`${base}/worktrees/${target.slug}?force=false`, {
    method: "DELETE", signal: AbortSignal.timeout(60_000),
  })
  const details = await refused.text()
  assert.equal(deleteAttempts, 1, details)
  assert.equal(refused.status, 502, details)
  assert.equal(nativeDelete?.status, 400, "OpenCode refused the removal")
  const error = JSON.parse(nativeDelete.body)
  assert.ok(isWorktreeError(error), JSON.stringify(error))
  assert.equal(error.data.forceRequired, true, error.data.message)
  assert.match(error.data.message, /modified or untracked files|is dirty/i)
  assert.ok((await stat(linked)).isDirectory())
  await assertLocation(linked)
})

console.log("PASS child-initiated placement and family rollback after a confirmed native removal refusal")
