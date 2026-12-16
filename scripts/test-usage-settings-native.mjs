import assert from "node:assert/strict"
import { writeFile } from "node:fs/promises"
import path from "node:path"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { request } from "./fixtures/workspaces-native.mjs"

const cases = {
  "zai-coding-plan": ["{file:./synthetic-key.txt}", "synthetic-file-key"],
  "zai": ["{env:OPENCODE_DISABLE_MODELS_FETCH}", "1"],
  "z.ai": ["{env:USAGE_SYNTHETIC_UNSET}", ""],
  "zhipuai-coding-plan": ["{file:./absent-synthetic-key.txt}", ""],
}
const tokens = []
const settingsReads = []
await withCodenomadRs({
  cli: process.argv[2],
  loopbackProviders: Object.keys(cases),
  async prepare({ configDirectory }) {
    await writeFile(path.join(configDirectory, "synthetic-key.txt"), "synthetic-file-key\n")
    await writeFile(path.join(configDirectory, "opencode.jsonc"), JSON.stringify({
      providers: Object.fromEntries(Object.entries(cases).map(([id, [apiKey]]) => [id, {
        package: "@opencode/ai/providers/openai-compatible",
        settings: { apiKey }, models: { fixture: {} },
      }])),
    }))
  },
  onNativeRequest(req, res, url) {
    if (req.method !== "GET") return
    const providerID = url.pathname.match(/^\/api\/provider\/([^/]+)$/)?.[1]
    if (cases[providerID]?.[1] !== "") return
    const directory = url.searchParams.get("location[directory]")
    res.once("finish", () => settingsReads.push({ providerID, directory, status: res.statusCode }))
  },
  quota(req, res) {
    assert.equal(req.url, "/api.z.ai/api/monitor/usage/quota/limit")
    tokens.push(req.headers.authorization)
    res.setHeader("content-type", "application/json")
    res.end(JSON.stringify({ data: { limits: [{ type: "TOKENS_LIMIT", unit: 3, number: 5, percentage: 25 }] } }))
  },
}, async ({ client, openWorkspace, waitForFixtureProvider, fetch, signal }) => {
  const { id, location } = await openWorkspace()
  await waitForFixtureProvider(location)
  const session = await client.session.create({ location }, { signal })
  const query = new URLSearchParams({ instanceId: id, sessionId: session.id, modelId: "fixture" })
  for (const [providerID, [, expected]] of Object.entries(cases)) {
    const native = await client.provider.get({ providerID, location }, { signal })
    assert.match(native.data.settings.baseURL, /^http:\/\/127\.0\.0\.1:\d+\/v1$/, providerID)
    assert.equal(native.data.settings?.apiKey?.trim(), expected, providerID)
    const before = tokens.length
    const beforeReads = settingsReads.length
    const usage = await request(fetch, `/api/usage/${providerID}?${query}`)
    assert.equal(usage.supported, true)
    assert.equal(usage.ok, Boolean(expected), providerID)
    if (expected) {
      assert.equal(usage.windows["5h"].usedPercent, 25)
      assert.deepEqual(tokens.slice(before), [`Bearer ${expected}`], providerID)
    } else {
      assert.deepEqual(settingsReads.slice(beforeReads), [{ providerID, directory: session.location.directory, status: 200 }])
      assert.deepEqual(usage.windows, {})
      assert.equal(tokens.length, before, `An empty native key must not reach quota transport (${providerID})`)
    }
  }
})

console.log("PASS native provider file and environment substitutions, including absent values at the quota adapter")
