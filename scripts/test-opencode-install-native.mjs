import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import { access, readFile, rm } from "node:fs/promises"
import path from "node:path"
import { launchFixture } from "../packages/rune-app/fixtures/fixture-host.mjs"
import {
  command, installCliEnvironment, installation, minimumVersion, publishOpenCode,
  reportedVersion, runInstaller, terminalVersion, version, waitForWritableImage, windows, withInstallRoot, withPublishedRegistry,
} from "./fixtures/opencode-installation.mjs"

const target = await minimumVersion()
await withPublishedRegistry(async registry => {
  await publishOpenCode(registry, target)
  await withInstallRoot(async root => {
    const { prefix, commands, binary } = installation(root)
    const env = await installCliEnvironment(root, registry)
    const install = code => runInstaller(root, env, ["install", target], code)
    const status = () => runInstaller(root, env, ["status"])
    const pathRegistration = path.join(root, "user-path-registration.txt")
    assert.equal((await status()).installed.version, null)
    if (windows) await assert.rejects(access(pathRegistration), { code: "ENOENT" })
    assert.deepEqual(await install(), { ok: true, installed: { prefix, binary, version: target, previous: null } })
    if (windows) assert.equal(await readFile(pathRegistration, "utf8"), commands, "install requests user PATH registration")
    assert.deepEqual((await status()).resolved, { path: binary, source: "user" })
    assert.equal(await version(binary, root, env), target)
    const terminalPath = { ...env, PATH: `${commands}${path.delimiter}${env.PATH}` }
    const commandName = windows ? "opencode2.cmd" : "opencode2"
    const readTerminalVersion = () => terminalVersion("opencode2", root, terminalPath)
    assert.deepEqual((await runInstaller(root, terminalPath, ["status"])).resolved,
      { path: path.join(commands, commandName), source: "path" })
    assert.equal(await readTerminalVersion(), target)
    if (!windows) {
      const profile = path.join(root, ".profile")
      assert.match(await readFile(profile, "utf8"), /export PATH=/)
      assert.equal(reportedVersion(await command("/bin/sh", ["-c",
        '. "$HOME/' + path.basename(profile) + '"; opencode2 --version'], root, env)), target,
      "the private profile makes the terminal command discoverable")
    }

    const removeCommands = () => Promise.all(["opencode", "opencode2"].flatMap(name =>
      (windows ? ["", ".cmd", ".ps1"] : [""]).map(ext => rm(path.join(commands, name + ext)))))
    await removeCommands()
    assert.equal((await install()).installed.version, target)
    assert.equal(await readTerminalVersion(), target)
    if (windows) {
      const mapped = launchFixture(binary, ["serve", "--hostname", "127.0.0.1", "--port", "0"], {
        cwd: root, fixtureRoot: root, env: {
          ...env, OPENCODE_SERVER_PASSWORD: randomUUID(), OPENCODE_CONFIG_PROJECT_DISABLE: "1",
          OPENCODE_DISABLE_PROJECT_CONFIG: "1", OPENCODE_DISABLE_MODELS_FETCH: "1", OPENCODE_DISABLE_FFF: "1",
        },
      })
      try {
        await mapped.ready(stdout => /^server listening on http:\/\/127\.0\.0\.1:\d+/m.test(stdout), 30_000)
        await removeCommands()
        const refused = await install(1)
        assert.equal(refused.code, "installation_in_use")
        await assert.rejects(access(path.join(commands, commandName)), { code: "ENOENT" })
        assert.equal(mapped.child.exitCode, null, "repair leaves the mapped executable alive")
      } finally { await mapped.stop() }
      await waitForWritableImage(binary)
      assert.equal((await install()).installed.version, target)
      assert.equal(await readTerminalVersion(), target)
    }
  })
})

console.log(`PASS published OpenCode ${target}: no system Node, discovery, terminal command and same-version repair`)
