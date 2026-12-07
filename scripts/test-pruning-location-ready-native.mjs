import assert from "node:assert/strict"
import { mkdir, readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { git, request } from "./fixtures/workspaces-native.mjs"

const calls = []
const imagesRequests = []
let imagesDirectory
await withCodenomadRs({
  cli: process.argv[2], plugins: "session-pruning",
  async prepare({ root, env }) {
    const panel = path.join(root, "fixture-panel")
    await mkdir(panel)
    git(env, panel, "init", "--quiet", "--template=")
    await writeFile(path.join(panel, "init.js"), "module.exports = {};")
    await writeFile(path.join(panel, "manifest.json"), JSON.stringify({
      id: "fixture.images", name: "Fixture Images", version: "1.0.0", apiVersion: 1,
      author: "Fixture", license: "MIT", repository: "https://github.com/fixture/fixture-images",
      permissions: ["session.context", "images.conversation"],
    }))
    git(env, panel, "add", "init.js", "manifest.json")
    git(env, panel, "commit", "-m", "Images conversation permission")
    git(env, panel, "archive", "--format=zip", "--output", path.join(root, "fixture-panel.zip"), "HEAD")
    return { experimental: { media_blob: true, part_rows: process.argv.includes("--part-rows") } }
  },
  onNativeRequest(req, _res, url) {
    const prefix = "/api/rpc/codenomad.session-pruning/"
    const directory = url.searchParams.get("location[directory]")
    const header = req.headers["x-opencode-directory"]
    const scope = directory ?? (typeof header === "string" ? decodeURIComponent(header) : undefined)
    if (imagesDirectory && scope === imagesDirectory) imagesRequests.push(`${req.method} ${url.pathname}`)
    if (req.method === "POST" && url.pathname.startsWith(prefix)) {
      calls.push({ method: url.pathname.slice(prefix.length), directory })
    }
  },
}, async ({ root, client, fetch, openWorkspace, restartServer, signal, requests }) => {
  let workspace = await openWorkspace()
  const native = { signal }
  const { pid } = await client.server.info(native)
  const seed = await client.session.create({ location: workspace.location }, native)
  await client.session.prompt({ sessionID: seed.id, text: "Return the synthetic fixture answer." }, native)
  await client.session.wait({ sessionID: seed.id }, native)
  const exported = await client.session.export({ sessionID: seed.id }, native)
  await client.session.remove({ sessionID: seed.id }, native)
  const template = exported.messages.find(entry => entry.type === "assistant")
  assert.ok(template)
  const cold = path.join(root, "cold-project")
  await mkdir(cold)
  const messageID = "msg_cold_pruning_fixture"
  const session = await client.session.import({
    ...exported, location: { directory: cold }, messages: [{
      ...template, id: messageID, content: [
        { type: "reasoning", text: "REMOVE_ONLY_THIS", time: { created: 1, completed: 2 } },
        { type: "text", text: "Keep this conclusion" },
      ],
    }],
  }, native)
  assert.equal(path.resolve(session.location.directory), path.resolve(cold))
  const send = (suffix, body) => request(fetch, `/api/workspaces/${workspace.id}/${suffix}`, { method: "POST", body })
  const input = { sessionID: session.id, messageID }
  const preview = await send("session-pruning/preview", input)
  assert.equal(preview.status, "preview", JSON.stringify(preview))
  assert.deepEqual(calls, [{ method: "preview", directory: session.location.directory }])
  const result = await send("session-pruning/prune", { ...input, revision: preview.revision, indexes: [0] })
  assert.equal(result.status, "pruned", JSON.stringify(result))
  assert.deepEqual(calls.filter(call => call.method === "prune"), [{ method: "prune", directory: session.location.directory }])
  const stored = await client.session.message.get(input, native)
  assert.deepEqual(stored.content, [{ type: "text", text: "Keep this conclusion" }])

  const history = await send("session-history/query", { sessionID: session.id, purpose: "search", query: "conclusion", includeTechnical: false })
  assert.equal(history.status, "page", JSON.stringify(history))
  assert.equal(history.hits.length, 1, JSON.stringify(history))

  await restartServer()
  assert.equal((await client.server.info(native)).pid, pid)
  workspace = await openWorkspace()
  const images = path.join(root, "cold-images")
  await mkdir(images)
  imagesDirectory = images
  const imagesWorkspace = await openWorkspace(images)
  imagesDirectory = imagesWorkspace.location.directory
  const again = await send("session-pruning/preview", input)
  assert.equal(again.status, "preview", JSON.stringify(again))
  assert.deepEqual(calls.filter(call => call.method === "preview"), Array(2).fill({ method: "preview", directory: session.location.directory }))
  assert.equal(calls.filter(call => call.method === "prune").length, 1)
  assert.ok(requests.length > 0)

  const archiveBase64 = (await readFile(path.join(root, "fixture-panel.zip"))).toString("base64")
  const { manifest, digest } = await request(fetch, "/api/panel-scripts/inspect", {
    method: "POST", body: { archiveBase64 },
  })
  await request(fetch, "/api/panel-scripts", {
    method: "POST", body: { archiveBase64, digest, acknowledged: true },
  })
  const panel = `/api/panel-scripts/${manifest.id}`
  await request(fetch, panel, { method: "PATCH", body: { digest, enabled: true } })
  // Keep the admitted workspace and unload only its fixture daemon Location
  // after the workspace-open recovery has had time to settle.
  await client.debug.location.evict(undefined, {
    ...native, headers: { "x-opencode-directory": encodeURIComponent(imagesDirectory) },
  })
  const coldStart = imagesRequests.length
  await until(async () => !(await client.debug.location.list(native)).some(entry => entry.directory === imagesDirectory),
    "native Images Location is evicted", 10_000, signal).catch(error => {
    throw new Error(`${error.message}; scoped backend requests: ${imagesRequests.join(", ")}`, { cause: error })
  })
  const response = await fetch(`${panel}/call`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ instanceId: imagesWorkspace.id, digest, method: "conversation.status" }),
  })
  assert.equal(imagesRequests[coldStart], "POST /api/rpc/codenomad.session-pruning/imagesConversation")
  assert.deepEqual(calls.filter(call => call.method === "imagesConversation"),
    [{ method: "imagesConversation", directory: imagesWorkspace.location.directory }])
  const resultBody = await response.text()
  assert.equal(response.status, 200, `Cold Images lookup: ${resultBody}`)
  assert.deepEqual(JSON.parse(resultBody), {
    lookup: "absent", imageCount: null, lastUsed: null, displayedIsImages: false, gitExclusion: null,
  })
})

console.log("PASS cold Location preview/prune/history and absent Images lookup, one native prune and a fresh backend lease")
