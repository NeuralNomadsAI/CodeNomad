import assert from "node:assert/strict"
import { readFile } from "node:fs/promises"
import path from "node:path"
import { parse } from "yaml"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { request } from "./fixtures/workspaces-native.mjs"

const quotas = { one: 100, two: 25 }
const calls = [], activations = [], commands = []
await withCodenomadRs({
  cli: process.argv[2],
  loopbackProviders: ["openai"],
  prepare: () => ({ providers: {
    openai: { package: "@opencode/ai/providers/openai-compatible", models: { "gpt-5": {} } },
  } }),
  onNativeRequest(req, res, url) {
    if (req.method === "POST" && /^\/api\/credential\/[^/]+\/activate$/.test(url.pathname)) {
      activations.push(url.pathname.split("/")[3])
    }
    if (req.method === "POST" && /^\/api\/session\/[^/]+\/command$/.test(url.pathname)) {
      // Exercise preflight with real native accounts, then terminate command delivery at the relay.
      // Native OAuth model code never runs in this test, regardless of command behavior.
      commands.push(url.pathname)
      req.resume()
      res.writeHead(204).end()
      return false
    }
  },
  quota(req, res) {
    assert.equal(req.url, "/chatgpt.com/backend-api/wham/usage")
    const account = req.headers["chatgpt-account-id"]
    assert.ok(Object.hasOwn(quotas, account))
    assert.equal(req.headers.authorization, `Bearer fixture-access-${account}`)
    calls.push(account)
    res.setHeader("content-type", "application/json")
    res.end(JSON.stringify({ rate_limit: {
      allowed: quotas[account] < 100, limit_reached: quotas[account] === 100,
      primary_window: { limit_window_seconds: 18_000, used_percent: quotas[account], reset_at: Math.floor(Date.now() / 1000) + 3600 },
    } }))
  },
}, async ({ client, root, openWorkspace, waitForFixtureProvider, fetch, restartServer, requests, signal }) => {
  let workspace = await openWorkspace()
  const location = workspace.location
  await waitForFixtureProvider(location)
  const native = { signal }
  await client.integration.list({ location }, native)
  const addOAuth = (account, label, activate) => client.credential.create({
    integrationID: "openai", label, activate, value: {
      type: "oauth", methodID: "chatgpt-browser", access: `fixture-access-${account}`, refresh: `fixture-refresh-${account}`,
      expires: Date.now() + 3_600_000, metadata: { accountID: account, email: `${account}@example.com` },
    },
  }, native)
  const first = await addOAuth("one", "default", true)
  const second = await addOAuth("two", "Team alias", false)
  const { data: provider } = await client.provider.get({ providerID: "openai", location }, native)
  assert.match(provider.settings.baseURL, /^http:\/\/127\.0\.0\.1:\d+\/v1$/)
  const selected = async () => (await client.integration.get({ integrationID: "openai", location }, native)).data.connections[0]
  const route = () => `/api/workspaces/${workspace.id}/provider-accounts/openai?${new URLSearchParams(location)}`
  const display = () => request(fetch, route())
  const setPolicy = enabled => request(fetch, route().split("?")[0], { method: "PUT", body: { ...location, enabled } })
  const model = { providerID: "openai", id: "gpt-5" }
  const sessions = []
  for (let index = 0; index < 2; index++) sessions.push(await client.session.create({ location, model }, native))

  const send = session => request(fetch, `${workspace.proxyPath}/api/session/${session.id}/command`, {
    method: "POST", body: { name: "goal", text: "pause", delivery: "steer" }, status: 204,
  })

  const snapshot = await display()
  assert.deepEqual(snapshot.logins, { [first.id]: "one@example.com" })
  assert.equal(snapshot.supported, true)
  assert.equal(snapshot.enabled, false)
  assert.doesNotMatch(JSON.stringify(snapshot), /fixture-(access|refresh)/)
  await send(sessions[0])
  assert.equal((await selected()).id, first.id)
  assert.deepEqual(calls, [])

  assert.equal((await setPolicy(true)).enabled, true)
  await Promise.all(sessions.map(send))
  assert.equal((await selected()).id, second.id)
  assert.equal((await selected()).label, "Team alias")
  assert.deepEqual(activations, [second.id])
  assert.ok(calls.includes("one") && calls.includes("two"))

  quotas.two = 100
  const before = calls.length
  await send(sessions[0])
  assert.deepEqual(calls.slice(before), ["two", "one"], "The selected and candidate accounts both report exhausted")
  assert.equal((await selected()).id, second.id, "All exhausted retains native selection")
  assert.deepEqual(activations, [second.id])
  const persistedPolicy = async () => {
    const config = await readFile(path.join(root, "identity.data", "config.yaml"), "utf8")
    assert.doesNotMatch(config, /fixture-(access|refresh)/)
    return parse(config).providerAccounts.autoSelect.openai
  }
  assert.equal(await persistedPolicy(), true)
  await restartServer()
  workspace = await openWorkspace()
  assert.equal((await display()).enabled, true)
  assert.equal((await setPolicy(false)).enabled, false)
  assert.equal((await display()).enabled, false)
  assert.equal(await persistedPolicy(), false)
  assert.equal((await client.credential.list(native)).find(entry => entry.id === first.id).label, "default")
  assert.equal(commands.length, 4)
  assert.equal(requests.length, 0)
})

console.log("PASS native account labels and redaction, concurrent rotation, exhaustion and persisted opt-in")
