import assert from "node:assert/strict"
import { mkdir, stat, writeFile } from "node:fs/promises"
import path from "node:path"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { request } from "./fixtures/workspaces-native.mjs"

await withCodenomadRs({ cli: process.argv[2], git: false }, async ({ client, root, fetch, openWorkspace, signal }) => {
  const parent = path.join(root, "markerless-parent")
  const folder = path.join(parent, "opened")
  await mkdir(folder, { recursive: true })
  await writeFile(path.join(folder, "notes.txt"), "synthetic fixture\n")
  const workspace = await openWorkspace(folder)
  const base = `/api/workspaces/${workspace.id}`
  const location = workspace.location
  const before = await client.location.get({ location }, { signal })
  assert.equal(path.resolve(before.project.directory), path.resolve(folder))
  const session = await client.session.create({ location }, { signal })
  assert.equal((await request(fetch, `${base}/worktrees`)).isGitRepo, false)

  const initialize = (directory, status) => request(fetch, `${base}/git-init`, {
    method: "POST", body: { directory }, status,
  })
  assert.equal((await initialize(parent, 409)).code, "git_init_directory_mismatch")
  assert.deepEqual(await initialize(folder, 200), { ok: true })
  await assert.rejects(stat(path.join(parent, ".git")), { code: "ENOENT" })

  const after = await client.location.get({ location }, { signal })
  assert.equal(path.resolve(after.project.directory), path.resolve(folder))
  const sameSession = await client.session.get({ sessionID: session.id }, { signal })
  assert.equal(sameSession.projectID, after.project.id)
  assert.ok((await client.session.list({ directory: location.directory }, { signal })).data.some(entry => entry.id === session.id))

  const catalogue = await request(fetch, `${base}/worktrees`)
  assert.equal(catalogue.isGitRepo, true)
  assert.deepEqual(catalogue.worktrees.map(entry => entry.kind), ["root"])
  const status = await request(fetch, `${base}/worktrees/root/git-status`)
  assert.ok(status.some(entry => entry.path === "notes.txt" && entry.unstagedStatus === "untracked"))
  assert.deepEqual((await request(fetch, `${base}/worktrees/root/git-history`)).commits, [])
  assert.equal((await initialize(folder, 409)).code, "git_init_repository_exists")
})

console.log("PASS exact markerless folder Git init, native session continuity, unborn inventory/status/history and repeat refusal")
