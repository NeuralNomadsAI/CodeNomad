import assert from "node:assert/strict"
import { createReadStream } from "node:fs"
import { access, copyFile, readFile, readdir, stat, unlink } from "node:fs/promises"
import path from "node:path"
import { createHash, randomUUID } from "node:crypto"
import { launchFixture } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { setFixtureToolPath } from "./native-fixture-environment.mjs"
import {
  command, installCliEnvironment, installation, publishOpenCode, recommended, runInstaller,
  terminalVersion, version, windows, withPublishedRegistry,
} from "./fixtures/opencode-installation.mjs"

const legacyVersion = process.env.CODENOMAD_FIXTURE_LEGACY_VERSION ?? "1.18.10"

async function selectedLegacyImage(launcher, platformRoot) {
  const paths = (await readdir(platformRoot)).filter(name => /^opencode-[a-z\d-]+$/.test(name))
    .map(name => path.join(platformRoot, name, "bin", windows ? "opencode.exe" : "opencode"))
  const target = await stat(launcher, { bigint: true })
  for (const candidate of paths) {
    const info = await stat(candidate, { bigint: true })
    if (target.ino !== 0n && target.ino === info.ino && target.dev === info.dev) return candidate
  }
  // The published installer copies the image on filesystems without hard links.
  const digest = async file => {
    const hash = createHash("sha512")
    for await (const chunk of createReadStream(file)) hash.update(chunk)
    return hash.digest("hex")
  }
  const expected = await digest(launcher)
  for (const candidate of paths) {
    if (await digest(candidate) === expected) return candidate
  }
  assert.fail("The legacy launcher must match an image in its installed platform packages")
}

await withPublishedRegistry(async registry => {
  await publishOpenCode(registry, legacyVersion, "opencode-ai")
  await publishOpenCode(registry, recommended)
  let env, legacyRoot, manifest, nativeImage
  await withCodenomadRs({
    cli: process.argv[2], registry: registry.url,
    async prepare({ root }) {
      env = await installCliEnvironment(root, registry)
      const { modules } = installation(root)
      const npm = process.env.CODENOMAD_FIXTURE_NPM_CLI ??
        path.resolve(path.dirname(process.execPath), windows ? "node_modules/npm/bin/npm-cli.js" : "../lib/node_modules/npm/bin/npm-cli.js")
      await command(process.execPath, [npm, "install", "--global", "--ignore-scripts", `opencode-ai@${legacyVersion}`], root, env)
      legacyRoot = path.join(modules, "opencode-ai")
      manifest = JSON.parse(await readFile(path.join(legacyRoot, "package.json"), "utf8"))
      const postinstall = /^node (?:\.\/)?(postinstall\.m?js)$/.exec(manifest.scripts?.postinstall)?.[1]
      assert.ok(postinstall, "The legacy package declares a local Node postinstall")
      // Run only the verified package's postinstall with the fixture registry
      // and the system tools it uses to detect AVX2 and musl.
      const postinstallEnv = { ...env }
      setFixtureToolPath(postinstallEnv)
      if (windows) postinstallEnv.PATH = path.dirname(env.SHELL) + path.delimiter + postinstallEnv.PATH
      await command(process.execPath, [path.join(legacyRoot, postinstall)], legacyRoot, postinstallEnv)
      const launcher = path.join(legacyRoot, manifest.bin.opencode)
      nativeImage = await selectedLegacyImage(launcher, path.join(legacyRoot, "node_modules"))
      if (windows) {
        await unlink(launcher)
        await copyFile(nativeImage, launcher)
      }
      assert.equal(await version(launcher, root, env), legacyVersion)
      return {}
    },
  }, async ({ root, fetch, serverOutput }) => {
    const { prefix, commands, binary } = installation(root)
    const legacyCommand = path.join(commands, windows ? "opencode.cmd" : "opencode")
    const status = async () => {
      const response = await fetch("/api/opencode/update?recheck=1")
      assert.equal(response.status, 200, await response.clone().text())
      return response.json()
    }
    const checked = await status()
    const identity = { path: legacyCommand, version: legacyVersion }
    assert.deepEqual(checked.legacyReplacement, identity)
    const onPath = { ...env, PATH: `${commands}${path.delimiter}${env.PATH}` }
    const plan = await runInstaller(root, onPath, ["status"])
    assert.equal(plan.plan, prefix)
    assert.deepEqual(plan.resolved, { path: legacyCommand, source: "path" })
    assert.deepEqual(plan.legacyReplacement, identity)
    const update = async (payload, expectStatus, expectBody) => {
      const response = await fetch("/api/opencode/update", {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify(payload), signal: AbortSignal.timeout(120_000),
      })
      assert.deepEqual({ status: response.status, body: await response.json() },
        { status: expectStatus, body: expectBody }, serverOutput().slice(-3000))
    }
    const needsConsent = { success: false, error: "legacy_replacement_required" }
    const verifyLegacy = async () => {
      assert.deepEqual((await status()).legacyReplacement, identity)
      assert.equal(await version(path.join(legacyRoot, manifest.bin.opencode), root, env), legacyVersion)
      assert.equal(await version(nativeImage, root, env), legacyVersion)
    }
    await update({}, 409, needsConsent)
    await verifyLegacy()
    await update({ replaceLegacy: { ...identity, version: "1.0.0" } }, 409, needsConsent)
    await verifyLegacy()
    if (windows) {
      // Copying the top-level executable keeps this a check of the nested image preflight.
      const old = launchFixture(nativeImage, ["serve", "--hostname", "127.0.0.1", "--port", "0"], {
        cwd: root, fixtureRoot: root, env: {
          ...env, OPENCODE_CONFIG_DIR: path.join(root, "legacy-config"), OPENCODE_DB: path.join(root, "legacy.db"),
          OPENCODE_SERVER_PASSWORD: randomUUID(), OPENCODE_CONFIG_PROJECT_DISABLE: "1",
          OPENCODE_DISABLE_PROJECT_CONFIG: "1", OPENCODE_DISABLE_MODELS_FETCH: "1", OPENCODE_DISABLE_FFF: "1",
        },
      })
      try {
        await old.ready(stdout => /http:\/\/127\.0\.0\.1:\d+/m.test(stdout), 30_000)
        await update({ replaceLegacy: identity }, 409, { success: false, error: "installation_in_use" })
        assert.equal(old.child.exitCode, null, "preflight leaves the mapped 1.x image alive")
        await verifyLegacy()
      } finally { await old.stop() }
    }
    await update({ replaceLegacy: identity }, 200, { success: true, version: recommended })
    await assert.rejects(access(legacyRoot), { code: "ENOENT" })
    assert.equal((await status()).legacyReplacement, undefined)
    assert.equal(await version(binary, root, env), recommended)
    const installed = await runInstaller(root, onPath, ["status"])
    assert.equal(installed.installed.prefix, prefix)
    assert.equal(installed.resolved.source, "path")
    assert.equal(installed.installed.version, recommended)
    assert.equal(await terminalVersion("opencode", root, onPath), recommended,
      "the terminal command points to the new package")
  })
})

console.log(`PASS published OpenCode ${legacyVersion} consent, replacement and terminal discovery`)
