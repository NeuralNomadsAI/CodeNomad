import assert from "node:assert/strict"
import { test } from "node:test"
import { OpenCode } from "@opencode/client"
import { rememberRuntime } from "./runtime"
import { createRuntimeFetch } from "./transport"
import { modernContractFixture } from "./contract-fixture"
import { MINIMUM, RECOMMENDED, newerPatch, NEXT_MINOR, NEXT_MAJOR } from "../runtime-version-fixture"

test("current and future supported releases preserve info, authentication and bounded negotiation", async () => {
  const reviewed = [MINIMUM]
  for (const version of [...reviewed, RECOMMENDED, NEXT_MINOR, newerPatch(99), NEXT_MAJOR, "2.2.0-dev.1", "custom-build"]) {
    const endpoint = { url: "http://127.0.0.1:4321", auth: { type: "basic" as const, username: "opencode", password: "fixture" } }
    rememberRuntime(endpoint, { version, pid: 123, discovery: "info" })
    const seen: string[] = []
    const fetch = createRuntimeFetch(endpoint, async (input, init) => {
      const path = new URL(String(input)).pathname
      seen.push(path)
      assert.equal(init?.redirect, "error")
      assert.equal(new Headers(init?.headers).get("authorization"), `Basic ${Buffer.from("opencode:fixture").toString("base64")}`)
      return Response.json(path === "/openapi.json" ? modernContractFixture : { version, pid: 123, urls: [endpoint.url], paths: { tmp: "/native/tmp" } })
    })
    const client = OpenCode.make({ baseUrl: endpoint.url, fetch })
    assert.equal((await client.server.info()).paths.tmp, "/native/tmp")
    assert.deepEqual(seen, reviewed.includes(version) ? ["/api/info"] : ["/openapi.json", "/api/info"])
  }
})

test("info and status routes are forwarded unchanged and never probe alternate routes on failure", async () => {
  const endpoint = { url: "http://127.0.0.1:4321" }
  rememberRuntime(endpoint, { version: MINIMUM, pid: 123, discovery: "info" })
  const seen: string[] = []
  const fetch = createRuntimeFetch(endpoint, async (input, init) => {
    const path = new URL(String(input)).pathname
    seen.push(`${init?.method ?? "GET"} ${path}`)
    return path === "/openapi.json" ? Response.json(modernContractFixture) : new Response(null, { status: 404 })
  })
  const client = OpenCode.make({ baseUrl: endpoint.url, fetch })
  await assert.rejects(client.server.info())
  await fetch(`${endpoint.url}/api/status`)
  assert.deepEqual(seen, ["GET /api/info", "GET /api/status"])
})

test("retired runtime contracts never dispatch even through the direct transport", async () => {
  for (const version of ["2.0.0", "2.0.7", "2.0.26", "2.0.27", "2.0.32", "2.1.0", "2.1.2", "2.2.2", "0.0.0-beta-19271"]) {
    const endpoint = { url: "http://127.0.0.1:4321" }
    rememberRuntime(endpoint, { version, pid: 1, discovery: "health" })
    const fetch = createRuntimeFetch(endpoint, async () => { assert.fail("unsupported runtime must not receive calls") })
    await assert.rejects(fetch(`${endpoint.url}/api/session/s`, { method: "PATCH", body: '{"title":"fixture"}' }), /opencode_update_required/)
  }
})

test("canonical mutations and inbox timestamps are forwarded unchanged", async () => {
  const endpoint = { url: "http://127.0.0.1:4321" }
  rememberRuntime(endpoint, { version: MINIMUM, pid: 1, discovery: "info" })
  const calls: Array<{ path: string; method: string; body: unknown }> = []
  const client = OpenCode.make({ baseUrl: endpoint.url, fetch: createRuntimeFetch(endpoint, async (input, init) => {
    const request = new Request(input, init)
    calls.push({ path: new URL(request.url).pathname, method: request.method, body: request.body ? await request.json() : undefined })
    if (request.url.endsWith("/prompt")) return Response.json({ data: { time: { created: 123 } } })
    return new Response(null, { status: 204 })
  }) })
  assert.equal((await client.session.prompt({ sessionID: "s", text: "fixture" })).time.created, 123)
  await client.permission.reply({ sessionID: "s", requestID: "p", decision: "once" })
  await client.session.command({ sessionID: "s", name: "test", text: "args", delivery: "queue" })
  await client.session.form.cancel({ sessionID: "s", formID: "f" })
  assert.deepEqual(calls.slice(1), [
    { method: "POST", path: "/api/session/s/permission/p/reply", body: { decision: "once" } },
    { method: "POST", path: "/api/session/s/command", body: { name: "test", text: "args", delivery: "queue" } },
    { method: "DELETE", path: "/api/session/s/form/f", body: undefined },
  ])
})

test("errors never retry mutations; native error envelopes, abort and origin fencing survive", async () => {
  const endpoint = { url: "http://127.0.0.1:4321" }
  rememberRuntime(endpoint, { version: MINIMUM, pid: 2, discovery: "info" })
  let calls = 0
  for (const status of [400, 401, 404, 500]) {
    const envelope = { _tag: "NativeError", message: "fixture" }
    const fetch = createRuntimeFetch(endpoint, async () => { calls++; return Response.json(envelope, { status }) })
    const response = await fetch(`${endpoint.url}/api/session/s`, { method: "PATCH", body: '{"title":"fixture"}' })
    assert.equal(response.status, status)
    assert.deepEqual(await response.json(), envelope)
  }
  assert.equal(calls, 4)
  const controller = new AbortController()
  controller.abort()
  const fetch = createRuntimeFetch(endpoint, async () => { assert.fail("must not dispatch") })
  await assert.rejects(fetch(`${endpoint.url}/api/session/s`, { method: "PATCH", signal: controller.signal }), { name: "AbortError" })
  await assert.rejects(fetch("http://127.0.0.1:4322/api/session"), /origin mismatch/)
})

test("304 Not Modified conditional GET responses pass through without throwing or synthesizing JSON", async () => {
  const endpoint = { url: "http://127.0.0.1:4321" }
  rememberRuntime(endpoint, { version: MINIMUM, pid: 3, discovery: "info" })
  const etag = 'W/"catalog-etag-264"'
  const fetch = createRuntimeFetch(endpoint, async () => new Response(null, { status: 304, headers: { etag } }))
  const response = await fetch(`${endpoint.url}/api/agent`, { headers: { "if-none-match": etag } })
  assert.equal(response.status, 304)
  assert.equal(response.headers.get("etag"), etag)
  assert.equal(response.body, null)
})
