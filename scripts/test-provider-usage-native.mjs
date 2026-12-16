import assert from "node:assert/strict"
import { mkdir, writeFile } from "node:fs/promises"
import path from "node:path"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { request } from "./fixtures/workspaces-native.mjs"

const access = "synthetic-access"
const refresh = "synthetic-refresh"
let quotaCalls = 0, redirected = 0, redirect = true
const quotaPayload = JSON.stringify({ rate_limit: {
  primary_window: { limit_window_seconds: 18_000, used_percent: 25, reset_at: Math.floor(Date.now() / 1000) + 3600 },
} })
await withCodenomadRs({
  cli: process.argv[2],
  loopbackProviders: ["openai"],
  prepare: () => ({ providers: { openai: { package: "@opencode/ai/providers/openai-compatible", models: { fixture: {} } } } }),
  quota(req, res) {
    if (req.url === "/redirected") {
      redirected++
      res.writeHead(200, { "content-type": "application/json" }).end(quotaPayload)
      return
    }
    assert.equal(req.url, "/chatgpt.com/backend-api/wham/usage")
    assert.equal(req.headers["chatgpt-account-id"], "synthetic-account")
    assert.equal(req.headers.authorization, `Bearer ${access}`)
    quotaCalls++
    if (redirect) {
      res.writeHead(302, { location: "/redirected" }).end()
      return
    }
    res.setHeader("content-type", "application/json")
    res.end(quotaPayload)
  },
}, async ({ client, openWorkspace, waitForFixtureProvider, fetch, env, providerRequests, signal }) => {
  const { id, location } = await openWorkspace()
  await waitForFixtureProvider(location)
  const native = { signal }
  await client.integration.list({ location }, native)
  const addOAuth = label => client.credential.create({
    integrationID: "openai", label, activate: true,
    value: { type: "oauth", methodID: "chatgpt-headless", refresh, access, expires: Date.now() + 3_600_000,
      metadata: { accountID: "synthetic-account" } },
  }, native)
  const oauth = await addOAuth("Synthetic ChatGPT")
  const provider = await client.provider.get({ providerID: "openai", location }, native)
  assert.equal(provider.data.integrationID ?? provider.data.id, "openai")
  assert.match(provider.data.settings.baseURL, /^http:\/\/127\.0\.0\.1:\d+\/v1$/)
  const selected = async () => (await client.integration.get({ integrationID: "openai", location }, native)).data.connections[0].id
  assert.equal(await selected(), oauth.id)
  const session = await client.session.create({ location }, native)
  const query = new URLSearchParams({ instanceId: id, sessionId: session.id, modelId: "fixture" })
  const read = () => request(fetch, `/api/usage/openai?${query}`)
  const failed = await read()
  assert.equal(failed.ok, false)
  assert.equal(redirected, 0)
  assert.equal(quotaCalls, 1)

  const key = await client.credential.create({
    integrationID: "openai", label: "Synthetic key", activate: true, value: { type: "key", key: "synthetic-key" },
  }, native)
  assert.equal(await selected(), key.id)
  assert.equal((await read()).ok, false)
  redirect = false
  await client.credential.activate({ credentialID: oauth.id }, native)
  const fresh = await read()
  assert.equal(fresh.ok, true)
  assert.equal(fresh.windows["5h"].usedPercent, 25)
  assert.ok(!JSON.stringify(fresh).includes(access) && !JSON.stringify(fresh).includes(refresh))
  assert.deepEqual(await read(), fresh)
  assert.equal(quotaCalls, 2)

  await client.credential.activate({ credentialID: key.id }, native)
  assert.equal((await read()).ok, false)
  assert.equal(quotaCalls, 2, "Active API key cannot reuse a warm inactive OAuth quota")

  const stalePath = path.join(env.XDG_DATA_HOME, "opencode", "auth.json")
  await mkdir(path.dirname(stalePath), { recursive: true })
  await writeFile(stalePath, JSON.stringify({
    openai: { type: "oauth", access: "synthetic-stale-file", refresh: "synthetic-stale-refresh", expires: 1 },
  }))
  await client.credential.activate({ credentialID: oauth.id }, native)
  assert.equal((await read()).windows["5h"].usedPercent, 25)
  assert.equal(quotaCalls, 3)
  assert.deepEqual(providerRequests, Array(3).fill({ method: "GET", path: "/chatgpt.com/backend-api/wham/usage" }),
    "Only quota requests reach the provider, with no model calls or OAuth refreshes")
})

console.log("PASS native OpenAI quota, redirect refusal, cache reuse, selection revocation and stale-file isolation")
