import assert from "node:assert/strict"
import path from "node:path"
import { mkdir, readFile, writeFile } from "node:fs/promises"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { git, initRepository, request } from "./fixtures/workspaces-native.mjs"

let repo, linked, other, inner
const instruction = "Keep the chosen directory."
const nativePrompts = []
await withCodenomadRs({
  cli: process.argv[2], git: false, noGit: true,
  async prepare({ root, env }) {
    repo = path.join(root, "project")
    linked = path.join(root, "linked")
    await initRepository(env, repo)
    git(env, repo, "worktree", "add", "-b", "linked-fixture", linked)
    other = path.join(root, "other")
    inner = path.join(repo, "inner")
    await initRepository(env, other)
    await initRepository(env, inner)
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

  const model = { providerID: "fixture", id: "fixture" }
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

  // Conversations of folders the workspace does not hold. Without Git, a linked worktree or a plain subfolder can be
  // read once the last Git probe is old, so only writing to them is refused at all times.
  const converse = async directory => {
    const marker = `MARKER_${path.basename(directory)}`
    const { id } = await client.session.create({ location: { directory }, model }, { signal })
    await client.session.prompt({ sessionID: id, text: marker }, { signal })
    await client.session.wait({ sessionID: id }, { signal })
    return { id, marker }
  }
  const [linkedOne, nestedOne, otherOne, innerOne, strayOne] =
    await Promise.all([linked, nested, other, inner, stray].map(converse))
  nativePrompts.length = 0
  const json = (method, body) => ({ method, headers: { "content-type": "application/json" }, body: JSON.stringify(body) })
  const refused = async ({ marker }, route, init) => {
    const reply = await fetch(route, init)
    const answer = await reply.text()
    // The history window answers 200 with a `blocked` status instead of a refusal code.
    assert.ok(!reply.ok || JSON.parse(answer).status === "blocked", `${route}: ${reply.status} ${answer}`)
    assert.ok(!answer.includes(marker), `${route} shows the conversation`)
  }
  const record = ({ id }) => `${proxy}/api/session/${id}`
  const rename = one => [one, record(one), json("PATCH", { title: "Renamed" })]
  const send = one => [one, `${record(one)}/prompt`, json("POST", { text: "Reject this out-of-scope prompt." })]
  const writes = [linkedOne, nestedOne].flatMap(one => [rename(one), send(one)])
  // Another repository, outside or inside the opened folder, and a mere marker are refused entirely.
  const at = `/api/workspaces/${workspace.id}`
  const everything = [otherOne, innerOne, strayOne].flatMap(one => [
    [one, record(one)],
    [one, `${record(one)}/message?limit=10`],
    [one, `${at}/session-history/window`, json("POST", { sessionID: one.id, target: { kind: "latest" } })],
    [one, `${at}/session-history/query`, json("POST", { sessionID: one.id, query: one.marker, purpose: "search" })],
    [one, `${at}/sessions/${one.id}/export?sanitize=false`],
    rename(one),
    send(one),
  ])
  for (const check of [...writes, ...everything]) await refused(...check)
  // The server answers differently once its last Git probe is older than 10 s, and any request probes again: each of
  // these is alone after its own quiet period.
  for (const check of [rename(linkedOne), send(linkedOne), [otherOne, record(otherOne)], [innerOne, record(innerOne)],
    [strayOne, record(strayOne)]]) {
    await new Promise(done => setTimeout(done, 11_000))
    await refused(...check)
  }
  assert.deepEqual(nativePrompts, [])
  for (const { id } of [linkedOne, nestedOne, otherOne, innerOne, strayOne]) {
    assert.notEqual((await client.session.get({ sessionID: id }, { signal })).title, "Renamed")
  }
  const listed = await request(fetch, `${proxy}/api/session?limit=100`)
  assert.ok([linkedOne, nestedOne, otherOne, innerOne, strayOne].every(one => listed.data.every(row => row.id !== one.id)))
  await request(fetch, `${proxy}/api/experimental/session/${session.id}/instructions/entries/codenomad.session-placement`, {
    method: "PUT", body: { value: instruction }, status: 204,
  })
  const prompt = await request(fetch, `${proxy}/api/session/${session.id}/prompt`, {
    method: "POST", body: { text: "Reply in the explicitly opened folder.", model },
  })
  assert.equal(prompt.data.sessionID, session.id)
  assert.deepEqual(nativePrompts, [`/api/session/${session.id}/prompt`])
  // The route refused above does rename the workspace's own conversation.
  assert.ok((await fetch(record(session), json("PATCH", { title: "Renamed" }))).ok)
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

console.log("PASS Git-absent writes to the opened folder only, other repositories refused; installed Git permits prompts in owned non-Git descendants")
