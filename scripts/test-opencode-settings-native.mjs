import assert from "node:assert/strict"
import { mkdir, readFile, realpath, writeFile } from "node:fs/promises"
import path from "node:path"
import { parse } from "jsonc-parser"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { workspaceApi } from "./fixtures/native-product-http.mjs"

let globalFile, project, foreign
await withCodenomadRs({ cli: process.argv[2], projectConfig: true, async prepare({ root, configDirectory }) {
  globalFile = path.join(configDirectory, "opencode.jsonc")
  project = path.join(root, "project")
  foreign = path.join(root, "foreign")
  await mkdir(project)
  await mkdir(foreign)
  await writeFile(globalFile, '{\n// retain fixture comment\n"websearch":false,\n"experimental":{"subagent_depth":2}\n}\n')
} }, async fixture => {
  const { read, send } = workspaceApi(fixture, await fixture.openWorkspace(project))
  const websearch = "websearch-settings", images = "image-settings"
  const wait = (name, predicate, label) => until(async () => {
    const snapshot = await read(name)
    return predicate(snapshot) && snapshot
  }, label, 30_000, fixture.signal)

  assert.equal((await read(websearch)).effective, false)
  await send(websearch, "PUT", { scope: "global", provider: "random" }, 204)
  await wait(websearch, snapshot => snapshot.effective === "random", "native Global websearch watcher")
  await send(websearch, "PUT", { scope: "project", provider: false }, 204)
  assert.equal((await read(websearch)).scopes.find(item => item.scope === "project").selection, false)
  await send(websearch, "PUT", { scope: "project", provider: null }, 204)
  assert.equal((await read(websearch)).scopes.find(item => item.scope === "project").selection, null)
  await send(websearch, "PUT", { location: { directory: foreign }, scope: "global", provider: false }, 403)
  console.log("PASS native websearch discovery, Global hot reload and project save/reset")

  const initial = await read(images)
  assert.equal(initial.generation.global, true)
  assert.equal(initial.generation.effective, true)
  assert.equal(initial.mediaStorage.effective, false)
  assert.ok(Array.isArray(initial.generation.models), "the native model catalog answers")
  await send(images, "PUT", { generation: "fixture/image-model#hd" }, 204)
  await wait(images, snapshot => snapshot.generation.effective === "fixture/image-model#hd", "native image model variant")
  await send(images, "PUT", { mediaStorage: true }, 204)
  await wait(images, snapshot => snapshot.mediaStorage.effective === true, "native media storage watcher")
  const saved = await readFile(globalFile, "utf8")
  assert.match(saved, /retain fixture comment/)
  assert.equal(parse(saved).websearch.provider, "random")
  assert.deepEqual(parse(saved).experimental, {
    subagent_depth: 2, image_generate: { model: "fixture/image-model#hd" }, media_blob: true,
  })

  await send(images, "PUT", { generation: false }, 204)
  await send(images, "PUT", { mediaStorage: false }, 204)
  await wait(images, snapshot => snapshot.generation.effective === false && snapshot.mediaStorage.effective === false,
    "native watcher applies explicit Off")
  assert.deepEqual(parse(await readFile(globalFile, "utf8")).experimental, {
    subagent_depth: 2, image_generate: false, media_blob: false,
  })
  await send(images, "PUT", { generation: true }, 204)
  await wait(images, snapshot => snapshot.generation.effective === true, "native image generation watcher")
  await send(images, "PUT", { location: { directory: foreign }, mediaStorage: false }, 403)

  const lowerFile = path.join(path.dirname(globalFile), "opencode.json")
  const lower = '{"experimental":{"subagent_depth":7,"todo":true}}\n'
  await writeFile(lowerFile, lower)
  await writeFile(globalFile, "{}\n")
  const blocked = await wait(images, snapshot => snapshot.blockedBy?.path, "native layered Global experimental block")
  assert.equal(await realpath(blocked.blockedBy.path), await realpath(lowerFile))
  for (const change of [{ generation: true }, { mediaStorage: true }]) {
    const refusal = await send(images, "PUT", change, 409)
    assert.match(refusal.error, /hide inherited experimental/)
  }
  assert.equal(await readFile(globalFile, "utf8"), "{}\n")
  assert.equal(await readFile(lowerFile, "utf8"), lower)
  console.log("PASS native image settings, watcher, JSONC preservation and layered Global refusal")
})
