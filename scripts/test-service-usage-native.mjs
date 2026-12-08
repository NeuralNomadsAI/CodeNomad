import assert from "node:assert/strict"
import path from "node:path"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { git, initRepository, request } from "./fixtures/workspaces-native.mjs"

let repo, worktree, other, clone
await withCodenomadRs({
  cli: process.argv[2], git: false,
  async prepare({ root, env }) {
    repo = path.join(root, "repo")
    worktree = path.join(root, "worktree")
    other = path.join(root, "other")
    clone = path.join(root, "independent-clone")
    await initRepository(env, repo)
    await initRepository(env, other)
    git(env, repo, "worktree", "add", "-b", "fixture-worktree", worktree)
    git(env, root, "clone", "--local", repo, clone)
  },
}, async ({ client, fetch, openWorkspace, signal }) => {
  const workspace = await openWorkspace(repo)
  const from = Date.now() - 60_000
  const locations = []
  for (const directory of [repo, worktree, other, clone]) {
    const location = { directory }
    locations.push(await client.location.get({ location }, { signal }))
    const session = await client.session.create({ location }, { signal })
    await client.session.prompt({
      sessionID: session.id, text: "Synthetic usage fixture", model: { providerID: "fixture", id: "fixture" },
    }, { signal })
    await client.session.wait({ sessionID: session.id }, { signal })
  }
  assert.equal(locations[0].project.id, locations[3].project.id, "Independent clones share native project identity")
  assert.notEqual(locations[0].project.id, locations[2].project.id)

  const query = new URLSearchParams({ from, to: Date.now() + 1000, timezone: "UTC" })
  const read = () => request(fetch, `/api/workspaces/${workspace.id}/service-usage?${query}`)
  const { scope, stats } = await read()
  assert.equal(scope, "service")
  assert.equal(stats.sessions, 4)
  assert.equal(stats.prompts, 4)
  assert.equal(stats.steps, 4)
  assert.equal(stats.tokens.input, 40)
  assert.equal(stats.tokens.output, 20)
  assert.equal(stats.models.length, 1)
  assert.equal(stats.models[0].model.providerID, "fixture")
  assert.equal(stats.models[0].model.id, "fixture")
  assert.deepEqual(stats.tools, { mode: "none" })
  assert.equal(stats.activity.reduce((sum, row) => sum + row.steps, 0), 4)
  for (let index = 0; index < 3; index++) assert.deepEqual((await read()).stats, stats)
})

console.log("PASS service-wide synthetic usage across separate projects, linked checkout and independent clone")
