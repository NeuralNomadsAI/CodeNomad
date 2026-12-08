import assert from "node:assert/strict"
import { mkdir, readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { parse } from "jsonc-parser"
import { activePlugin, missionsPlugin, withMissions } from "./fixtures/missions-native.mjs"

const original = '{\n  // unrelated user settings\n  "username": "fixture"\n}\n'
await withMissions({
  prepare: async ({ configDirectory }) => {
    await writeFile(path.join(configDirectory, "opencode.jsonc"), original)
    return {}
  },
}, async ({ root, client, workspace, openWorkspace, location, requests, signal, until, http, proxyPath }) => {
  const secondDirectory = path.join(root, "other")
  await mkdir(secondDirectory)
  const { location: other } = await openWorkspace(secondDirectory)
  const { id: sessionID } = await client.session.create({ location, title: "Activation fixture" }, { signal })
  const config = path.join(root, "config", "opencode.jsonc")
  const url = `/api/workspaces/${workspace.id}/plugin-controls`
  const checkTools = async (text, enabled) => {
    const cursor = requests.length
    const result = await http({ method: "POST", url: `${proxyPath}/api/session/${sessionID}/prompt`, payload: { text } })
    assert.equal(result.statusCode, 200, result.body)
    assert.equal(result.json().data.sessionID, sessionID)
    const request = await until(() => requests.slice(cursor).find(request => request.tools?.length &&
      request.messages?.some(message => message.role === "user" && JSON.stringify(message.content).includes(text))),
    `existing session reaches the provider: ${text}`)
    assert.equal(request.tools.some(tool => /^mission[._]/.test(tool.function?.name)), enabled, text)
    await client.session.wait({ sessionID }, { signal })
  }
  const settle = enabled => until(async () => {
    const [snapshot, otherInventory] = await Promise.all([
      http({ url: `${url}?${new URLSearchParams(location)}` }),
      client.plugin.list({ location: other }, { signal }),
    ])
    assert.equal(snapshot.statusCode, 200, snapshot.body)
    const control = snapshot.json().controls.find(item => item.id === missionsPlugin)
    const otherPlugin = otherInventory.data.find(item => item.id === missionsPlugin)
    return control?.managedBy === "codenomad" && (control.effective !== "disabled") === enabled &&
      (enabled ? control.runtime?.state.status === "active" && otherPlugin?.state.status === "active"
        : !control.runtime && !otherPlugin)
  }, `native Missions activation settles to ${enabled}`)
  const activate = async enabled => {
    const result = await http({ method: "PATCH", url, payload: {
      location, pluginId: missionsPlugin, scope: "global", enabled, managedBy: "codenomad",
    } })
    assert.equal(result.statusCode, 200, result.body)
    assert.equal(result.json().reloadPending, true)
  }
  await until(() => activePlugin(client, other, missionsPlugin, signal), "second Location activates the bundle")
  await settle(true)
  await checkTools("Missions enabled before disable", true)
  await activate(false)
  assert.match(await readFile(config, "utf8"), /"-codenomad\.missions"/)
  await settle(false)
  await checkTools("Missions disabled in the same session", false)
  await activate(true)
  await settle(true)
  await checkTools("Missions enabled again in the same session", true)
  const updated = await readFile(config, "utf8")
  assert.deepEqual(parse(updated).plugins, [missionsPlugin])
  assert.match(updated, /\/\/ unrelated user settings/)
  assert.match(updated, /"username": "fixture"/)
})
console.log("PASS global Missions activation across Locations, existing conversation tools and JSONC preservation")
