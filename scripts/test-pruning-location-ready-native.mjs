import assert from "node:assert/strict"
import { mkdir } from "node:fs/promises"
import path from "node:path"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { request } from "./fixtures/workspaces-native.mjs"

const calls = []
await withCodenomadRs({
  cli: process.argv[2], plugins: "session-pruning",
  prepare: () => ({ experimental: { media_blob: true, part_rows: process.argv.includes("--part-rows") } }),
  onNativeRequest(req, _res, url) {
    const prefix = "/api/rpc/codenomad.session-pruning/"
    if (req.method === "POST" && url.pathname.startsWith(prefix)) {
      calls.push({ method: url.pathname.slice(prefix.length), directory: url.searchParams.get("location[directory]") })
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
  const again = await send("session-pruning/preview", input)
  assert.equal(again.status, "preview", JSON.stringify(again))
  assert.deepEqual(calls.filter(call => call.method === "preview"), Array(2).fill({ method: "preview", directory: session.location.directory }))
  assert.equal(calls.filter(call => call.method === "prune").length, 1)
  assert.ok(requests.length > 0)
})

console.log("PASS cold Location preview/prune/history, one native prune and a fresh backend lease on the same daemon")
