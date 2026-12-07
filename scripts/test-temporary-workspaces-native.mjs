import assert from "node:assert/strict"
import { mkdir, stat, writeFile } from "node:fs/promises"
import path from "node:path"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { request } from "./fixtures/workspaces-native.mjs"

await withCodenomadRs({ cli: process.argv[2], git: false }, async ({ client, root, fetch, openWorkspace, signal }) => {
  const { isSessionNotFoundError } = await import("@opencode/client")
  const temporary = "/api/workspaces/temporary"
  const allocate = async () => (await request(fetch, temporary, { method: "POST", status: 201 })).path
  const registered = async () => (await request(fetch, temporary)).folders
  const native = { signal }
  const read = sessionID => client.session.get({ sessionID }, native)
  const { pid } = await client.server.info(native)
  const other = path.join(root, "other-project")
  await mkdir(other)
  const foreign = await client.session.create({ location: { directory: other } }, native)

  const discarded = await allocate()
  const workspace = await openWorkspace(discarded)
  const base = `/api/workspaces/${workspace.id}`
  assert.equal(workspace.temporary, true)
  assert.ok((await registered()).includes(discarded))
  assert.equal((await request(fetch, `${base}/worktrees?fresh=true`)).isGitRepo, false)
  await writeFile(path.join(discarded, "scratch.txt"), "fixture\n")
  const parent = await client.session.create({ location: workspace.location }, native)
  const child = await client.session.create({ location: workspace.location, parentID: parent.id }, native)
  assert.equal(child.parentID, parent.id)
  await request(fetch, `${base}/discard`, { method: "POST", status: 204 })
  await assert.rejects(stat(discarded), { code: "ENOENT" })
  for (const id of [parent.id, child.id]) await assert.rejects(read(id), isSessionNotFoundError)
  assert.equal((await read(foreign.id)).id, foreign.id)
  assert.ok(!(await registered()).includes(discarded))
  await request(fetch, `${base}/worktrees`, { status: 404 })

  const kept = await allocate()
  const keptWorkspace = await openWorkspace(kept)
  assert.equal(keptWorkspace.temporary, true)
  const keptBase = `/api/workspaces/${keptWorkspace.id}`
  const keptSession = await client.session.create({ location: keptWorkspace.location }, native)
  await request(fetch, `${keptBase}/keep`, { method: "POST", status: 204 })
  assert.equal((await request(fetch, keptBase)).temporary, undefined)
  assert.ok(!(await registered()).includes(kept))
  assert.notEqual((await openWorkspace(kept)).temporary, true)
  const refusal = await request(fetch, `${keptBase}/discard`, { method: "POST", status: 400 })
  assert.equal(refusal.error, "temporary_not_temporary")
  assert.ok((await stat(kept)).isDirectory())
  assert.equal((await read(keptSession.id)).id, keptSession.id)
  assert.equal((await client.server.info(native)).pid, pid)
})

console.log("PASS temporary workspace family discard and foreign isolation; keep preserves the folder, session and daemon")
