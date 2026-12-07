import assert from "node:assert/strict"
import { readdir, readFile } from "node:fs/promises"
import { createServer } from "node:http"
import path from "node:path"
import { assertNoSentinels, fakeIntegrationMarker } from "./index.mjs"

export async function startCatalog(ids, { unavailable = false } = {}) {
  const requests = []
  const updated_at = "2026-01-01T00:00:00Z"
  const catalog = { schemaVersion: 1, integrations: ids.map(id => {
    const { displayName, family, plugin, rpc, host } = fakeIntegrationMarker(id)
    return { id, displayName, family, plugin, rpc, package: `@neuralnomads/opencode-${id}`, range: "^0.1",
      summary: { en: "Fixture integration" }, app: { name: id }, host: { protocol: host.protocol, range: host.range },
      docs: `https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/${id}`, status: "preview" }
  }) }
  let url
  const server = createServer((request, response) => {
    if (!["/integration-catalog/releases", "/catalog"].includes(request.url)) {
      response.writeHead(404).end()
      return
    }
    requests.push(request.url)
    if (unavailable) { response.writeHead(503).end(); return }
    response.setHeader("content-type", "application/json")
    response.end(JSON.stringify(request.url === "/integration-catalog/releases"
      ? [{ tag_name: "catalog-v1", draft: false, prerelease: false,
          assets: [{ name: "catalog.json", id: 1, updated_at, url: `${url}/catalog` }] }]
      : catalog))
  })
  await new Promise((resolve, reject) => {
    server.once("error", reject)
    server.listen(0, "127.0.0.1", resolve)
  })
  url = `http://127.0.0.1:${server.address().port}`
  return { url, requests, async close() {
    server.closeAllConnections()
    await new Promise(resolve => server.close(resolve))
  } }
}

export async function catalogReads(backend) {
  const log = await readFile(path.join(backend.data, "logs", "server.log"), "utf8")
  return [...log.matchAll(/ \[TRACE\] \[integration-catalog\] read$/gm)].length
}

export function auditNative() {
  const calls = []
  return {
    calls,
    observe(request, _response, url) {
      const call = { method: request.method, route: url.pathname }
      calls.push(call)
      if (request.method !== "POST" || !url.pathname.startsWith("/api/rpc/")) return
      let raw = ""
      request.setEncoding("utf8").on("data", chunk => { raw += chunk }).on("end", () => { call.body = raw })
    },
  }
}

export function integrationRpc(fixture, location, check) {
  return async (id, method, input = {}) => {
    const rpcID = `neuralnomads.${id}`
    const { output } = await fixture.client.rpc.call({ location, rpcID, method, input }, { signal: fixture.signal })
    check(output, `${rpcID}.${method}`)
    return output
  }
}

export async function scanIntegrationLogs({ root, backendLogs, daemonLog }, host) {
  const check = (value, label) => assertNoSentinels(value, { port: host.port }, label)
  for (const log of backendLogs) check(log, "Rust backend log")
  check(daemonLog, "native daemon log")
  async function scan(directory) {
    for (const entry of await readdir(directory, { withFileTypes: true })) {
      const file = path.join(directory, entry.name)
      if (entry.isDirectory()) await scan(file)
      else if (entry.isFile() && entry.name.endsWith(".log")) check(await readFile(file, "utf8"), "fixture log")
    }
  }
  await scan(root)
  console.log("PASS final Rust and daemon log scans after shutdown")
}

export function assertNativeCallSet(audit, routes) {
  assert.deepEqual([...new Set(audit.calls.filter(call => call.route.startsWith("/api/rpc/")).map(call => call.route))].sort(),
    [...routes].sort())
}
