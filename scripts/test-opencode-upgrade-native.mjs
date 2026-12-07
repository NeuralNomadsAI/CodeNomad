import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import { mkdir, open, readdir, readFile, readlink } from "node:fs/promises"
import path from "node:path"
import { launchFixture, rustOrigin, signInFixture, until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { loginCommand, reservePort, serviceFixtureCleanup } from "./fixtures/opencode-login-start.mjs"
import { createAttestedFetch, pidAlive, processIdentityOf, resolveLoopbackListenerPid, verifyExecutableMatches, verifyLoopbackListenerOwner } from "./native-fixture-http.mjs"
import { assertNoSystemOpenCodeConfig } from "./native-fixture-environment.mjs"
import { fixturePath } from "./native-fixture-location.mjs"
import {
  command, installCliEnvironment, installation, minimumVersion, publishOpenCode, recommended, rustServer,
  runInstaller, seedPublishedNpmPackage, version, windows, withInstallRoot, withPublishedRegistry,
} from "./fixtures/opencode-installation.mjs"

const minimum = await minimumVersion()
const historical = "2.0.15"
assert.notEqual(minimum, recommended, "Select a published release newer than the minimum.")
assertNoSystemOpenCodeConfig()

async function stopDetachedService(root, binary, env) {
  // The host's Windows job terminates all its members, including detached children.
  if (windows) return
  const isLinux = process.platform === "linux"
  const belongsToProfile = async pid => {
    try {
      if (!(await readlink(`/proc/${pid}/exe`)).startsWith(`${root}/`)) return false
      return (await readFile(`/proc/${pid}/environ`, "utf8")).split("\0").includes(`OPENCODE_TEST_HOME=${root}`)
    } catch (error) {
      if (!["ENOENT", "ESRCH", "EACCES", "EPERM"].includes(error.code)) throw error
      return false
    }
  }
  const owned = async () => {
    if (isLinux) {
      // The service retains its private home even when it leaves the launcher's process group.
      const pids = []
      for (const entry of await readdir("/proc")) {
        if (/^[1-9]\d*$/.test(entry) && Number(entry) !== process.pid && await belongsToProfile(entry)) {
          pids.push(Number(entry))
        }
      }
      return pids
    }
    // macOS has no /proc. The unique fixture executable also identifies a daemon
    // that has not opened a socket or written a registration.
    const rows = await loginCommand("/usr/sbin/lsof", ["-t", "-a", "-d", "txt", binary], root, env)
      .catch(error => {
        if (error.code === 1 && !error.stderr?.trim()) return ""
        throw error
      })
    return rows.split(/\s+/).filter(pid => /^[1-9]\d*$/.test(pid)).map(Number)
  }
  const stop = async signal => {
    for (const pid of await owned()) {
      const identity = await processIdentityOf(pid, { refresh: true })
      if (!identity) continue
      if (isLinux) {
        if (!await belongsToProfile(pid)) continue
      } else await verifyExecutableMatches(pid, binary)
      if ((await processIdentityOf(pid, { refresh: true }))?.startId !== identity.startId) continue
      try { process.kill(pid, signal) } catch (error) { if (error.code !== "ESRCH") throw error }
    }
  }
  const wait = () => until(async () => (await owned()).length === 0, "private detached service processes stop", 5_000)
  await stop("SIGTERM")
  try { await wait() } catch {
    await stop("SIGKILL")
    await wait()
  }
}

async function checkUpgrade(registry, previous) {
  await withInstallRoot(async root => {
    const { binary } = installation(root)
    const env = await installCliEnvironment(root, registry)
    if (previous === historical) {
      // Product installation admits the target release; npm seeds the published
      // below-minimum installation as it would already exist for an upgrade.
      await seedPublishedNpmPackage(root, env, "@opencode/cli", previous)
    } else assert.equal((await runInstaller(root, env, ["install", previous])).installed.version, previous)
    const nativePassword = randomUUID()
    Object.assign(env, {
      OPENCODE_CONFIG_PROJECT_DISABLE: "1", OPENCODE_DISABLE_PROJECT_CONFIG: "1",
      OPENCODE_DISABLE_MODELS_FETCH: "1", OPENCODE_DISABLE_FFF: "1",
      OPENCODE_SERVER_PASSWORD: nativePassword,
    })
    // Rust strips XDG_STATE_HOME on service start. Use OpenCode's default state
    // directory under the private home for both generations and verify its scope.
    delete env.XDG_STATE_HOME
    const state = fixturePath(root, await command(binary, ["debug", "paths", "state"], root, env))
    assert.equal(path.basename(state), "opencode")
    env.XDG_STATE_HOME = path.dirname(state)
    await mkdir(state, { recursive: true })
    const cli = (...args) => command(binary, args, root, env)
    assert.equal(await cli("debug", "paths", "state"), state)
    fixturePath(root, await cli("debug", "paths", "config"))
    assert.equal(await cli("service", "status"), "stopped")
    const reservation = await reservePort(0, { registrationDirectory: state })
    const { port } = reservation
    await reservation.close()
    const origin = `http://127.0.0.1:${port}`
    await cli("service", "set", "port", String(port))
    await cli("service", "set", "password", nativePassword)
    assert.ok(await cli("service", "get", "password") === nativePassword, "the private service password was stored")
    const old = launchFixture(binary, ["serve", "--service", "--hostname", "127.0.0.1", "--port", String(port)], {
      cwd: root, env, fixtureRoot: root, redact: [nativePassword],
    })
    const registration = async () => {
      try { return JSON.parse(await readFile(path.join(state, "service.json"), "utf8")) } catch (error) {
        if (error.code !== "ENOENT") throw error
      }
    }
    const openClient = async (pid, image) => {
      await verifyExecutableMatches(pid, image)
      await verifyLoopbackListenerOwner(port, pid)
      const fetch = createAttestedFetch(origin, port, pid)
      return {
        close: () => fetch.close(),
        async info() {
          const response = await fetch(`${origin}/api/info`, {
            headers: { authorization: `Basic ${Buffer.from(`opencode:${nativePassword}`).toString("base64")}` },
            signal: AbortSignal.timeout(10_000),
          })
          assert.equal(response.status, 200)
          const result = await response.json()
          assert.equal(result.pid, pid)
          return result
        },
      }
    }
    let original, replacement, host, http, restartSent, initialPid
    const registeredReplacement = async () => {
      const row = await registration().catch(error => {
        if (!(error instanceof SyntaxError)) throw error
      })
      if (!row || row.pid === initialPid || !pidAlive(row.pid)) return undefined
      assert.equal(row.url, origin, "the replacement registers only on the private endpoint")
      return row.pid
    }
    const listeningReplacement = async () => {
      const pid = await registeredReplacement()
      if (!pid || await resolveLoopbackListenerPid(port).catch(() => undefined) !== pid) return undefined
      await verifyExecutableMatches(pid, binary)
      return pid
    }
    const cleanup = serviceFixtureCleanup(async () => {
      try {
        if (restartSent) {
          try {
            // Losing the HTTP response does not cancel the activation task.
            const pid = await until(listeningReplacement, "the replacement registers and listens", 35_000)
            await loginCommand(binary, ["service", "stop"], root, env)
            await until(() => !pidAlive(pid), "the replacement daemon stops", 15_000)
          } finally {
            // Quiesce the backend even if readiness or native stop fails.
            await host.stop()
          }
        }
      } finally {
        await Promise.allSettled([original?.close(), replacement?.close(), http?.dispose()])
        try { await host?.stop() } finally {
          try { await old.stop() } finally { if (restartSent) await stopDetachedService(root, binary, env) }
        }
      }
    })
    try {
      await old.ready(stdout => stdout.includes(`server listening on ${origin}`), 30_000)
      initialPid = await old.pid()
      await until(async () => {
        const row = await registration()
        return row?.pid === initialPid && row.url === origin
      }, "the owned CLI service registers")
      original = await openClient(initialPid, binary)
      assert.equal((await original.info()).version, previous)
      if (windows) {
        await assert.rejects(async () => {
          const handle = await open(binary, "r+")
          await handle.close()
        }, { code: /^(EACCES|EBUSY|EPERM)$/ }, "the running OpenCode image is write-locked")
      }

      const swapped = await runInstaller(root, env, ["install", recommended])
      assert.equal(swapped.installed.previous, previous)
      assert.equal(await version(binary, root, env), recommended)
      assert.equal((await original.info()).version, previous, "the running service stays on its original image")

      // Run the production CLI lifecycle against the owned service. The swap uses
      // the installer CLI so this host never refreshes the account's login task.
      const hostPassword = randomUUID()
      host = launchFixture(rustServer(), [root, path.join(root, "identity.json"), "0", binary], {
        cwd: root, env: { ...env, CNRS_SERVER_PASSWORD: hostPassword, CNRS_FIXTURE_STDIN_STOP: "1" },
        shutdown: "shutdown\n", redact: [hostPassword, nativePassword],
      })
      http = await signInFixture(await host.ready(rustOrigin), hostPassword, await host.pid())
      const { status, text } = await cleanup.mutate(async () => {
        restartSent = true
        const reply = await http.fetch("/api/opencode/service", {
          method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ restart: true }),
          signal: AbortSignal.timeout(120_000),
        })
        return { status: reply.status, text: await reply.text() }
      })
      assert.equal(status, 200, `${text}\n${host.output()}`)
      assert.equal(JSON.parse(text).daemonVersion, recommended)
      const row = await registration()
      assert.equal(row.url, origin)
      assert.notEqual(row.pid, initialPid)
      replacement = await openClient(row.pid, binary)
      assert.equal((await replacement.info()).version, recommended)
      assert.equal(pidAlive(initialPid), false)
    } finally { await cleanup.cleanup() }
  })
  console.log(`PASS live package upgrade from ${previous} to ${recommended}, followed by explicit restart`)
}

await withPublishedRegistry(async registry => {
  for (const release of [minimum, historical, recommended]) await publishOpenCode(registry, release)
  for (const previous of [minimum, historical]) await checkUpgrade(registry, previous)
})
