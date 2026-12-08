import assert from "node:assert/strict"
import { readdir, readFile } from "node:fs/promises"
import path from "node:path"
import { until } from "../../packages/rune-app/fixtures/fixture-host.mjs"
import { createAttestedFetch } from "../native-fixture-http.mjs"
import { jsonRequest } from "./native-product-http.mjs"

export async function activePlugins(fixture, location, ids) {
  await until(async () => {
    const inventory = (await fixture.client.plugin.list({ location }, { signal: fixture.signal })).data
    return ids.every(id => inventory.some(entry => entry.id === id && entry.state.status === "active"))
  }, `native plugin readiness: ${ids.join(", ")}`, 60_000, fixture.signal)
}

export async function pluginLeaseDirectory(shim) {
  const source = await readFile(shim, "utf8")
  const match = source.match(/^export default desktopPlugin\((.+)\)$/m)
  assert(match, "expected the provisioned shim's lease directories")
  const paths = JSON.parse(match[1])
  return Array.isArray(paths) ? paths[0] : paths
}

export async function publishedBridge(fixture, backend) {
  const { env, signal } = fixture
  const folder = process.platform === "win32" ? path.join(env.LOCALAPPDATA, "CodeNomad")
    : env.XDG_RUNTIME_DIR ? path.join(env.XDG_RUNTIME_DIR, "codenomad") : path.join(env.HOME, ".config", "codenomad")
  const directory = path.join(folder, "automation-bridges")
  const { file, record } = await until(async () => {
    let files
    try { files = await readdir(directory) } catch (error) {
      if (error.code === "ENOENT") return false
      throw error
    }
    const name = files.find(name => name.split("-")[1] === String(backend.pid) && name.endsWith(".json"))
    if (!name) return false
    const file = path.join(directory, name)
    return { file, record: JSON.parse(await readFile(file, "utf8")) }
  }, "owned Rust automation bridge registration", 15_000, signal)
  const url = new URL(record.url)
  assert.equal(record.pid, backend.pid)
  assert.equal(url.href, `${url.origin}/api/opencode-plugin/automation`)
  assert.equal(url.protocol, "http:")
  assert.equal(url.hostname, "127.0.0.1")
  const attested = createAttestedFetch(url.origin, Number(url.port), backend.pid)
  return {
    file, record,
    send(body) {
      const request = jsonRequest("POST", body)
      request.headers["x-codenomad-automation-token"] = record.token
      return attested(url, { ...request, signal: AbortSignal.any([signal, AbortSignal.timeout(15_000)]) })
    },
    close: attested.close,
  }
}

export function promptFixture(fixture, location) {
  const { client, requests, requestKind, signal } = fixture
  return async (text, session, { postSignal = signal } = {}) => {
    session ??= await client.session.create({ location }, { signal })
    const offset = requests.length
    await client.session.prompt({ sessionID: session.id, text }, { signal: postSignal })
    const request = await until(() => requests.slice(offset).find(body => body.stream && requestKind(body) === "primary" &&
      body.messages.at(-1)?.role === "user" && JSON.stringify(body.messages.at(-1).content).includes(text)),
    `provider request for ${text}`, 10_000, signal)
    await client.session.wait({ sessionID: session.id }, { signal: AbortSignal.any([signal, AbortSignal.timeout(30_000)]) })
    return { session, request, tools: (request.tools ?? []).map(tool => tool.function?.name).filter(Boolean).sort() }
  }
}
