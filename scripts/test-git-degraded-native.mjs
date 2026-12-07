import assert from "node:assert/strict"
import path from "node:path"
import { mkdir, readFile, writeFile } from "node:fs/promises"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { git, initRepository, request } from "./fixtures/workspaces-native.mjs"

let repo, linked
const instruction = "Keep the chosen directory."
const nativePrompts = []
await withCodenomadRs({
  cli: process.argv[2], git: false, noGit: true,
  async prepare({ root, env }) {
    repo = path.join(root, "project")
    linked = path.join(root, "linked")
    await initRepository(env, repo)
    git(env, repo, "worktree", "add", "-b", "linked-fixture", linked)
  },
  onNativeRequest(req, _res, url) {
    if (req.method === "POST" && url.pathname.endsWith("/prompt")) nativePrompts.push(url.pathname)
  },
}, async ({ root, client, openWorkspace, fetch, requests, signal }) => {
  const workspace = await openWorkspace(repo)
  const worktrees = `/api/workspaces/${workspace.id}/worktrees`
  const proxy = workspace.proxyPath
  const inventory = await request(fetch, `${worktrees}?fresh=true`)
  assert.equal(inventory.gitAvailable, false)
  assert.equal(inventory.worktrees[0].directoryOnly, true)
  assert.deepEqual(inventory.worktrees.map(entry => entry.kind), ["root"])
  await request(fetch, worktrees)

  const nested = path.join(repo, "child")
  const stray = path.join(root, "stray-marker")
  await mkdir(nested)
  await mkdir(stray)
  await writeFile(path.join(stray, "HEAD"), "ref: refs/heads/main\n")
  const strayWorkspace = await openWorkspace(stray)
  assert.equal((await request(fetch, `/api/workspaces/${strayWorkspace.id}/worktrees?fresh=true`)).worktrees[0].directoryOnly, true)
  // Verify Git is absent from the daemon before testing admission, independently
  // of the backend's Git probe.
  const nativeShell = await client.session.create({ location: workspace.location }, { signal })
  const probe = process.platform === "win32"
    ? `if (!(Get-Command git -ErrorAction SilentlyContinue)) { Set-Content git-unavailable true }`
    : `if ! command -v git; then echo true > git-unavailable; fi`
  await client.session.shell({ sessionID: nativeShell.id, command: probe }, { signal })
  await client.session.wait({ sessionID: nativeShell.id }, { signal })
  assert.equal((await readFile(path.join(repo, "git-unavailable"), "utf8")).trim(), "true")
  const { data: session } = await request(fetch, `${proxy}/api/session`, {
    method: "POST", body: { location: workspace.location },
  })
  assert.equal(path.resolve(session.location.directory), path.resolve(repo))

  for (const directory of [linked, nested, stray]) {
    const foreign = await client.session.create({ location: { directory } }, { signal })
    await request(fetch, `${proxy}/api/session/${foreign.id}`, { status: 403 })
    const refused = await fetch(`${proxy}/api/session/${foreign.id}/prompt`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ text: "Reject this out-of-scope prompt." }),
    })
    assert.ok([403, 502].includes(refused.status), await refused.text())
  }
  await request(fetch, `${proxy}/api/experimental/session/${session.id}/instructions/entries/codenomad.session-placement`, {
    method: "PUT", body: { value: instruction }, status: 204,
  })
  const prompt = await request(fetch, `${proxy}/api/session/${session.id}/prompt`, {
    method: "POST", body: { text: "Reply in the explicitly opened folder.", model: { providerID: "fixture", id: "fixture" } },
  })
  assert.equal(prompt.data.sessionID, session.id)
  assert.deepEqual(nativePrompts, [`/api/session/${session.id}/prompt`])
  await client.session.wait({ sessionID: session.id }, { signal })
  const messages = await request(fetch, `${proxy}/api/session/${session.id}/message?limit=100`)
  assert.match(JSON.stringify(messages), /FIXTURE_ANSWER/)
  assert.ok(requests.some(body => JSON.stringify(body.messages).includes(instruction)))
})

await withCodenomadRs({ cli: process.argv[2], git: false }, async ({ root, client, openWorkspace, fetch, signal }) => {
  const plain = path.join(root, "plain")
  const child = path.join(plain, "nested")
  await mkdir(child, { recursive: true })
  const workspace = await openWorkspace(plain)
  const inventory = await request(fetch, `/api/workspaces/${workspace.id}/worktrees?fresh=true`)
  assert.equal(inventory.isGitRepo, false)
  assert.equal(inventory.worktrees[0].directoryOnly, undefined)
  const native = await client.session.create({ location: { directory: child } }, { signal })
  const prompt = await request(fetch, `${workspace.proxyPath}/api/session/${native.id}/prompt`, {
    method: "POST", body: { text: "Reply in the owned descendant folder." },
  })
  assert.equal(prompt.data.sessionID, native.id)
  await client.session.wait({ sessionID: native.id }, { signal })
})

console.log("PASS Git-absent root-only admission and prompt/reply; installed Git permits prompts in owned non-Git descendants")
