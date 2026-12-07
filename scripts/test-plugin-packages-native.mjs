import assert from "node:assert/strict"
import { execFile } from "node:child_process"
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { pathToFileURL } from "node:url"
import { promisify } from "node:util"
import { parse } from "jsonc-parser"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { fixtureEnvironment } from "./native-product-fixture.mjs"
import { startFakeNpmRegistry } from "./fixtures/fake-npm-registry.mjs"
import { jsonRequest, jsonResponse, workspaceApi } from "./fixtures/native-product-http.mjs"
import { publishPackage } from "./fixtures/native-registry-package.mjs"

const exec = promisify(execFile)
const cli = process.argv[2]
const registry = await startFakeNpmRegistry()
const manifest = { name: "fixture-plugin", type: "module", exports: "./index.js" }
const registrySource = 'export default { id: "fixture.package", setup() {} }\n'
const controls = "plugin-controls", sources = "plugin-sources"
let globalFile, repository, gitTarget, gitEnv

function nativePackages(fixture, workspace, location) {
  const query = new URLSearchParams({ "location[directory]": location.directory })
  return (action = "", body) => fixture.fetch(`${workspace.proxyPath}/api/plugin${action}?${query}`,
    body ? { ...jsonRequest("POST", body), signal: AbortSignal.timeout(60_000) } : undefined)
}

async function git(...args) {
  const { stdout } = await exec("git", ["-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", ...args],
    { cwd: repository, env: gitEnv, windowsHide: true, timeout: 10_000 })
  return stdout.trim()
}

async function commitGitPlugin(version) {
  await writeFile(path.join(repository, "package.json"),
    JSON.stringify({ ...manifest, name: "git-fixture-plugin", version }))
  await git("add", ".")
  await git("commit", "-m", version)
  return git("rev-parse", "HEAD")
}

async function containsPackage(directory, name, depth = 0) {
  if (depth > 8) return false
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    if (!entry.isDirectory() || entry.name === "staging") continue
    if (entry.name === name && path.basename(directory) === "node_modules") return true
    if (await containsPackage(path.join(directory, entry.name), name, depth + 1)) return true
  }
  return false
}

try {
  await withCodenomadRs({ cli, registry: registry.url, plugins: "session-pruning",
    async prepare({ root, configDirectory }) {
      globalFile = path.join(configDirectory, "opencode.jsonc")
      await writeFile(globalFile, '{\n  // fixture comment\n  "plugins": []\n}\n')
      await publishPackage(registry, root, { ...manifest, version: "1.0.0" }, registrySource)
      return { plugins: ["fixture-plugin@latest"] }
    },
  }, async fixture => {
    const workspace = await fixture.openWorkspace()
    const { read, send, location } = workspaceApi(fixture, workspace)
    const native = nativePackages(fixture, workspace, location)
    const find = (entries, target) => entries.find(entry =>
      entry.source.type === "package" && entry.source.target === target)
    const settle = (test, label) => until(async () => {
      const snapshot = await read(controls)
      return test(snapshot) && snapshot
    }, label, 60_000, fixture.signal)
    const waitNative = (target, version) => until(async () => {
      const entry = find((await jsonResponse(await native())).data, target)
      return entry?.state.status === "active" && !entry.source.updating && entry.source.version === version && entry
    }, `native plugin ${target} at ${version}`, 60_000, fixture.signal)

    const tag = "fixture-plugin@latest"
    await waitNative(tag, "1.0.0")
    await publishPackage(registry, fixture.root, { ...manifest, version: "1.1.0" }, registrySource)
    assert.equal(find((await jsonResponse(await native("/check", { target: tag }))).data, tag).source.outdated, true)
    const rejected = await native("/update", { targets: ["not-in-inventory"] })
    assert.equal(rejected.ok, false, "unknown package target is refused")
    await rejected.text()
    await jsonResponse(await native("/update", { targets: [tag] }), 204)
    await waitNative(tag, "1.1.0")
    console.log("PASS isolated registry package check/update and unknown-target rejection")

    // Use a different package identity from the tag fixture so the add is a real declaration.
    const installName = "fixture-source"
    const target = `${installName}@1.0.0`
    const missing = "missing-plugin@1.0.0"
    await publishPackage(registry, fixture.root, { ...manifest, name: installName, version: "1.0.0" },
      'export default { id: "fixture.source", setup() {} }\n')
    assert.equal((await send(sources, "POST", { scope: "global", spec: target })).reloadPending, true)
    let snapshot = await settle(value => find(value.runtime, target)?.state.status === "active", "registry source loads")
    assert.equal(find(snapshot.runtime, target).source.version, "1.0.0")
    assert.equal(snapshot.configured.sources.find(source => source.target === target)?.pluginId, "fixture.source")
    assert.match(await readFile(globalFile, "utf8"), /fixture comment/)
    assert.equal((await send(sources, "POST", { scope: "project", spec: "Fixture-Source@latest" }, 409)).code, "duplicate")

    await send(sources, "POST", { scope: "global", spec: missing })
    snapshot = await settle(value => find(value.runtime, missing)?.state.status === "failed" &&
      value.targets.find(item => item.scope === "global")?.expectedRevision, "unknown package fails with a confirmed document")
    assert.match(find(snapshot.runtime, missing).state.ref ?? "", /^err_/)
    assert.ok(registry.requested.includes("/missing-plugin"), "the failed install reached the loopback registry")
    const { entryIndex } = snapshot.configured.sources.find(source => source.target === target)
    const { expectedRevision } = snapshot.targets.find(item => item.scope === "global")
    const removal = { scope: "global", target, entryIndex, expectedRevision }
    assert.equal((await send(sources, "DELETE", { ...removal, entryIndex: entryIndex + 1 }, 409)).code, "stale")
    await send(sources, "DELETE", removal)
    await settle(value => !find(value.runtime, target) && !value.runtime.some(entry => entry.id === "fixture.source") &&
      find(value.runtime, missing)?.state.status === "failed", "exact removal unloads only the selected source")
    assert.deepEqual(parse(await readFile(globalFile, "utf8")).plugins, [missing])
    assert.ok(await containsPackage(fixture.root, installName), "the native cache keeps the uninstalled package")
    console.log("PASS plugin source add, duplicate and failed source, stale index, live removal and retained cache")
  })

  let revision
  await withCodenomadRs({ cli, registry: registry.url, plugins: "session-pruning",
    async prepare({ root }) {
      repository = path.join(root, "git-package")
      await mkdir(repository)
      gitEnv = await fixtureEnvironment(root)
      gitEnv.GIT_ALLOW_PROTOCOL = "file"
      await writeFile(path.join(repository, "index.js"), 'export default { id: "fixture.git", setup() {} }\n')
      await git("init", "--template=")
      revision = await commitGitPlugin("1.2.3")
      gitTarget = `git+${pathToFileURL(repository).href}`
      return { plugins: [gitTarget] }
    },
  }, async fixture => {
    const workspace = await fixture.openWorkspace()
    const { read, location } = workspaceApi(fixture, workspace)
    const packages = nativePackages(fixture, workspace, location)
    const native = (action, body) => packages(action, body).then(response => jsonResponse(response, action === "/update" ? 204 : 200))
    const from = entries => entries.find(entry => entry.id === "fixture.git")
    const verify = async version => {
      const expected = { type: "package", target: gitTarget, version, revision }
      const projected = await until(async () => {
        const plugin = from((await read(controls)).runtime)
        return plugin?.source.version === version && plugin.source
      }, `installed manifest version ${version} and Git revision`, 30_000, fixture.signal)
      assert.deepEqual(projected, expected)
      assert.equal(from((await native()).data).source.version, revision)
    }
    await verify("1.2.3")
    revision = await commitGitPlugin("1.2.4")
    assert.equal(from((await native("/check", { target: gitTarget })).data).source.outdated, true)
    await native("/update", { targets: [gitTarget] })
    await verify("1.2.4")
    console.log("PASS Git manifest version, full commit and real native check/update through Rust")
  })
} finally {
  await registry.close()
}
