import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { constants } from "node:fs"
import { lstat, mkdir, open, readFile, readdir, readlink, rm } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { processIdentityOf, resolveLocalExecutable, verifyExecutableMatches, verifyLoopbackListenerOwner } from "./native-fixture-http.mjs"
import { disposableAccount, removeFixtureServiceFiles, reservePort, serviceFixtureCleanup, serviceInfo, verifyLocalProfilePath, verifyLocalServiceProfile, verifyLoginEnvironment, verifyPristineServiceProfile, withLoginAccountLock, withLoginStartRoutes, writeLoginReceipt } from "./fixtures/opencode-login-start.mjs"

assert.equal(process.platform, "linux")
const [phase, executable] = process.argv.slice(2)
assert.ok(["install", "run", "cleanup"].includes(phase), "Pass install, run (after a full logout/login), or cleanup")
const account = await disposableAccount()
const cli = resolveLocalExecutable(executable, "disposable Linux OpenCode CLI")
const name = "codenomad-opencode-login.service"
const units = path.join(account.home, ".config", "systemd", "user")
const unit = path.join(units, name)
const link = path.join(units, "default.target.wants", name)
const receipt = path.join(account.home, ".codenomad-login-fixture-run.json")
const systemctl = args => account.run("/usr/bin/systemctl", ["--user", ...args])
const runCli = args => account.run(cli, args)
const service = (...args) => runCli(["service", ...args])
const uid = process.getuid()
const manager = () => account.run("/usr/bin/systemctl", ["show", `user@${uid}.service`, "-p", "MainPID", "--value"])
const linger = () => account.run("/usr/bin/loginctl", ["show-user", String(uid), "-p", "Linger", "--value"])
const entries = async () => (await readdir(units, { recursive: true }).catch(error => {
  if (error.code === "ENOENT") return []
  throw error
})).filter(entry => entry !== "default.target.wants").sort()
const properties = text => Object.fromEntries(text.trim().split("\n").filter(line => line.includes("="))
  .map(line => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]))
const show = async () => {
  const args = ["show", name, "-p", [
    "MainPID", "ActiveState", "NRestarts", "UnitFileState", "ExecMainStartTimestampMonotonic", "ExecMainCode",
    "ExecMainStatus", "Result", "LoadState", "FragmentPath", "DropInPaths", "NeedDaemonReload",
  ].join(",")]
  try { return properties(await systemctl(args)) } catch (error) {
    const row = properties(error.stdout ?? "")
    if (row.LoadState === "not-found") return row
    throw error
  }
}
const verifyManagerEnvironment = async () =>
  verifyLoginEnvironment((await systemctl(["show-environment"])).split("\n"), "systemd user manager",
    { home: account.home, runtime: account.env.XDG_RUNTIME_DIR })
const verifyAbsentUnit = async detachedPid => {
  await verifyLocalProfilePath(path.dirname(link))
  await assert.rejects(lstat(unit), { code: "ENOENT" })
  await assert.rejects(lstat(link), { code: "ENOENT" })
  const row = await show()
  assert.ok(row.LoadState === "not-found" && !row.FragmentPath && !row.DropInPaths,
    "No unit or drop-in may occupy the login fixture name")
  assert.ok(!row.MainPID || row.MainPID === "0" || row.MainPID === String(detachedPid),
    "An unexpected process still occupies the login fixture unit")
}
const digestOf = bytes => createHash("sha256").update(bytes).digest("hex")
const escapeUnit = value => value.replaceAll("\\", "\\\\").replaceAll('"', '\\"').replaceAll("%", "%%")
const commandLine = [cli, "serve", "--service"].map(value => `"${escapeUnit(value).replaceAll("$", () => "$$")}"`).join(" ")
const plannedUnitDigest = () => digestOf(`[Unit]
Description=CodeNomad: start OpenCode at login
StartLimitIntervalSec=120s
StartLimitBurst=5

[Service]
Type=simple
Environment="PATH=${escapeUnit(account.env.PATH)}"
ExecStart=${commandLine}
Restart=on-abnormal
RestartPreventExitStatus=SIGKILL
RestartSec=5

[Install]
WantedBy=default.target
`)
const verifyWantsLink = async () => {
  await verifyLocalProfilePath(path.dirname(link))
  const info = await lstat(link).catch(error => {
    if (error.code !== "ENOENT") throw error
  })
  if (!info) return
  assert.ok(info.isSymbolicLink() && path.resolve(path.dirname(link), await readlink(link)) === unit,
    "The default target must link to the fixture unit")
}
const fileProof = async () => {
  await verifyLocalProfilePath(units)
  let handle
  try { handle = await open(unit, constants.O_RDONLY | constants.O_NOFOLLOW) } catch (error) {
    if (error.code === "ENOENT") return undefined
    throw error
  }
  try {
    const info = await handle.stat({ bigint: true })
    assert.ok(info.isFile() && info.nlink === 1n && info.size < 65536n)
    const digest = digestOf(await handle.readFile())
    const named = await lstat(unit, { bigint: true })
    assert.ok(named.isFile() && named.dev === info.dev && named.ino === info.ino)
    return { dev: String(info.dev), ino: String(info.ino), digest }
  } finally { await handle.close() }
}
const unitProof = async () => {
  const row = await show()
  assert.ok(row.LoadState === "loaded" && row.FragmentPath === unit &&
    !row.DropInPaths && row.NeedDaemonReload === "no", "systemd must load the fixture unit without overrides")
  return fileProof()
}
await withLoginAccountLock(account, async assertLocked => {
await verifyManagerEnvironment()
await verifyLocalProfilePath(receipt, true)
const profile = await verifyLocalServiceProfile(account.home, phase === "install" ? runCli : undefined, {
  pristine: phase === "install",
})
const registration = async state => {
  assert.equal(state, profile.state)
  const file = path.join(profile.state, "service.json")
  await verifyLocalProfilePath(file, true)
  return readFile(file, "utf8")
}
assert.equal(await linger(), "no")

await withLoginStartRoutes(account, cli, async (route, _http, _root) => {
  let state, removed = false, portEdited = false
  const verifyOwnedUnit = async () => {
    assert.ok(state.proof, "The fixture receipt must identify its unit")
    assert.deepEqual(await unitProof(), state.proof, "The systemd unit has changed since the fixture installed it")
  }
  const verifyPlannedFile = async () => {
    const file = await fileProof()
    if (file) {
      assert.equal(file.digest, state.plannedUnit, "The unit must match the mutation recorded in the receipt")
      if (state.proof) assert.deepEqual(file, state.proof, "The installed unit has changed")
      await verifyWantsLink()
    }
    return file
  }
  const stopAttested = async daemon => {
    assert.equal((await processIdentityOf(daemon.pid, { refresh: true }))?.startId, daemon.startId)
    await verifyExecutableMatches(daemon.pid, cli)
    await verifyLoopbackListenerOwner(state.port, daemon.pid)
    const row = JSON.parse(await registration(profile.state))
    assert.equal(row.url, daemon.origin)
    assert.equal(row.pid, daemon.pid, "CLI stop can only use the attested registration")
    assert.equal((await processIdentityOf(daemon.pid, { refresh: true }))?.startId, daemon.startId)
    await service("stop")
  }
  const unitMutation = async args => {
    await verifyManagerEnvironment()
    await verifyOwnedUnit()
    assertLocked()
    return systemctl(args)
  }
  const removeUnit = async () => {
    await verifyManagerEnvironment()
    await verifyOwnedUnit()
    assert.equal(await route(false), "off")
    removed = true
    await verifyAbsentUnit(state.detached?.pid)
  }
  const armCleanup = () => serviceFixtureCleanup(async () => {
    assertLocked()
    if (!portEdited) {
      await rm(receipt)
      return
    }
    await verifyManagerEnvironment()
    const file = !removed && await verifyPlannedFile()
    if (file) {
      const row = await show()
      if (row.LoadState === "loaded") {
        assert.deepEqual(await unitProof(), file)
        await systemctl(["stop", name])
      } else {
        assert.ok(row.LoadState === "not-found" && !row.FragmentPath && !row.DropInPaths,
          "An incomplete install may leave only its planned unit file")
      }
      assert.ok(await verifyPlannedFile(), "Only remove the unit recorded in the receipt")
      assert.equal(await route(false), "off")
    }
    const cached = await show()
    if (cached.LoadState === "loaded") {
      // The file can be gone even when systemd has not reloaded it yet.
      assert.ok(cached.FragmentPath === unit && !cached.DropInPaths && !await fileProof(),
        "Only stop a cached fixture unit whose file is absent")
      assertLocked()
      await systemctl(["stop", name])
      assertLocked()
      await systemctl(["daemon-reload"])
    }
    await verifyAbsentUnit(state.detached?.pid)
    if (state.detached) {
      const { pid, startId } = state.detached
      const stillOwned = async () => (await processIdentityOf(pid, { refresh: true }))?.startId === startId
      if (await stillOwned()) {
        await verifyExecutableMatches(pid, cli)
        if (await stillOwned()) process.kill(pid, "SIGTERM")
        await until(async () => !await stillOwned(), "the detached fixture daemon stops")
      }
    }
    await removeFixtureServiceFiles(profile)
    assert.deepEqual(await entries(), state.entries)
    assert.equal(await linger(), "no")
    await rm(receipt)
  })
  if (phase === "install") {
    await assert.rejects(lstat(receipt), { code: "ENOENT" }, "Recover the previous login fixture before installing")
    assert.equal(await route(), "off")
    await verifyAbsentUnit()
    assert.equal(await service("status"), "stopped")
    const port = await reservePort()
    await port.close()
    state = { cli, port: port.port, plannedUnit: plannedUnitDigest(), manager: await manager(), entries: await entries() }
    assert.match(state.manager, /^[1-9]\d*$/)
    assertLocked()
    await writeLoginReceipt(receipt, state)
    const cleanup = armCleanup()
    try {
      await cleanup.mutate(async () => {
        await verifyManagerEnvironment()
        await verifyAbsentUnit()
        await verifyPristineServiceProfile(profile)
        portEdited = true
        await service("set", "port", String(state.port))
      })
      await cleanup.mutate(async () => {
        await verifyManagerEnvironment()
        await verifyAbsentUnit()
        assert.equal(await route(true), "on")
        state.proof = await unitProof()
        assert.equal(state.proof?.digest, state.plannedUnit)
        await verifyLocalProfilePath(receipt, true)
        await writeLoginReceipt(receipt, state)
      })
      await cleanup.mutate(async () => {
        await verifyManagerEnvironment()
        await verifyOwnedUnit()
        assert.equal(await route(true), "on")
        await verifyOwnedUnit()
      })
      const task = await show()
      assert.equal(task.UnitFileState, "enabled")
      assert.equal(task.ActiveState, "inactive")
      assert.equal(task.MainPID, "0")
      const contents = await readFile(unit, "utf8")
      assert.match(contents, /^Restart=on-abnormal\nRestartPreventExitStatus=SIGKILL$/m)
      assert.match(contents, /^WantedBy=default.target$/m)
      assert.match(contents, /^StartLimitIntervalSec=120s$/m)
      assert.match(contents, /^StartLimitBurst=5$/m)
    } catch (error) {
      await cleanup.cleanup()
      throw error
    }
    cleanup.disarm() // The receipt owns the unit until the next login phase.
    return
  }

  state = JSON.parse(await readFile(receipt, "utf8"))
  assert.equal(state.cli, cli, "use the CLI recorded by this fixture")
  assert.ok(Number.isInteger(state.port) && state.port > 0 && state.port <= 65535)
  assert.match(state.plannedUnit, /^[0-9a-f]{64}$/, "the receipt includes this fixture's planned unit digest")
  if (state.proof) assert.equal(state.proof.digest, state.plannedUnit, "the installed unit proof matches the planned digest")
  if (state.detached) assert.ok(Number.isSafeInteger(state.detached.pid) && state.detached.pid > 0 &&
    typeof state.detached.startId === "string" && state.detached.startId)
  if (phase === "run") await verifyOwnedUnit()
  portEdited = true
  const cleanup = armCleanup()
  try {
    if (phase === "cleanup") return
    assert.notEqual(await manager(), state.manager, "the last logout ended the systemd user manager")
    const proof = async () => {
      await verifyOwnedUnit()
      const info = await serviceInfo(runCli, registration, state.port)
      const task = await show()
      assert.equal(task.ActiveState, "active")
      assert.equal(Number(task.MainPID), info.pid)
      const cmdline = await readFile(`/proc/${info.pid}/cmdline`, "utf8")
      assert.deepEqual(cmdline.split("\0").filter(Boolean), [cli, "serve", "--service"])
      const env = await readFile(`/proc/${info.pid}/environ`, "utf8")
      assert.ok(env.split("\0").includes(`PATH=${account.env.PATH}`))
      const identity = await processIdentityOf(info.pid, { refresh: true })
      assert.ok(identity?.startId, "the fixture daemon has an observable process identity")
      return { ...info, startId: identity.startId, restarts: Number(task.NRestarts) }
    }
    const stopped = async expected => {
      await until(async () => (await show()).MainPID === "0", "systemd service stops")
      await delay(6_000)
      assert.equal(Number((await show()).NRestarts), expected)
      assert.equal(await service("status"), "stopped")
    }
    let daemon = await proof()
    await verifyManagerEnvironment()
    await verifyOwnedUnit()
    await stopAttested(daemon)
    await stopped(daemon.restarts)

    const occupied = await reservePort(state.port)
    try {
      const before = await show()
      let startError
      try { await cleanup.mutate(() => unitMutation(["start", name])) } catch (error) {
        if (error.code !== 1) throw error
        startError = error
      }
      const attempted = await until(async () => {
        const row = await show()
        return Number(row.ExecMainStartTimestampMonotonic) > Number(before.ExecMainStartTimestampMonotonic) && row
      }, "systemd executes the service with its port occupied", 5_000)
      // systemctl may report a failed job if the executable already exited.
      if (startError && !(attempted.Result === "exit-code" && attempted.ExecMainCode === "1" &&
        Number(attempted.ExecMainStatus) > 0 && Number(attempted.ExecMainStatus) < 200)) throw startError
      const exited = async () => {
        const row = await show()
        return row.MainPID === "0" && ["inactive", "failed"].includes(row.ActiveState)
      }
      // OpenCode retries a failed bind for 15 seconds before exiting.
      await until(exited, "the attempted service exits on the occupied port", 25_000)
      await delay(7_000)
      assert.equal((await show()).NRestarts, before.NRestarts, "the occupied port triggers no restart loop")
      assert.ok(await exited(), "the failed launch stays stopped")
    } finally {
      try { await unitMutation(["stop", name]) } finally { await occupied.close() }
    }

    await cleanup.mutate(() => unitMutation(["start", name]))
    daemon = await proof()
    await cleanup.mutate(() => unitMutation(["kill", "--signal=SEGV", "--kill-whom=main", name]))
    await until(async () => {
      const row = await show()
      return row.MainPID !== "0" && Number(row.MainPID) !== daemon.pid && Number(row.NRestarts) > daemon.restarts
    }, "systemd restarts after SIGSEGV")
    daemon = await proof()
    await unitMutation(["kill", "--signal=KILL", "--kill-whom=main", name])
    await stopped(daemon.restarts)

    // A-1: a dedicated fixture server's acquisition revives the failed unit. SIGKILL left
    // it failed with no daemon running; opening a workspace makes that server acquire,
    // which resets the unit and starts it instead of spawning its own child daemon. The
    // server is stopped before A-3, so no surviving events::bridge respawns the daemon
    // while A-3's SIGKILL settles the unit into its failed state.
    await cleanup.mutate(() => withLoginStartRoutes(account, cli, async (_route, reviveHttp, reviveRoot) => {
      await verifyManagerEnvironment()
      await verifyOwnedUnit()
      assert.equal((await show()).ActiveState, "failed", "SIGKILL leaves the login unit failed")
      const workspace = path.join(reviveRoot, "revive")
      await mkdir(workspace)
      const response = await reviveHttp.fetch("/api/workspaces", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ path: workspace }),
        signal: AbortSignal.timeout(90_000),
      })
      const opened = await response.text()
      assert.equal(response.status, 201, `Workspace opening failed: ${opened}`)
      await until(async () => (await show()).ActiveState === "active",
        "the server acquisition revives the failed login unit", 60_000)
      await proof()
    }))

    // A-3: the toggle starts from a real pending failure: the daemon is SIGKILLed so
    // the unit sits failed with nothing holding the port. Enabling against the real
    // failed state must clear it at install time and leave the unit enabled and
    // inactive — install without start; toggling off removes, re-enabling re-installs
    // (write, daemon-reload, enable, reset-failed) without starting it.
    await cleanup.mutate(async () => {
      await verifyManagerEnvironment()
      await verifyOwnedUnit()
      assert.equal((await show()).ActiveState, "active", "the A-1 revival left the login unit running")
      daemon = await proof()
      await unitMutation(["kill", "--signal=KILL", "--kill-whom=main", name])
      await stopped(daemon.restarts)
      assert.equal((await show()).ActiveState, "failed", "SIGKILL must leave a real failed state before the toggle")
      // Enable first against the real failure: install-time reset-failed must clear it
      // without starting the unit.
      assert.equal(await route(true), "on")
      await verifyOwnedUnit()
      const cleared = await show()
      assert.equal(cleared.UnitFileState, "enabled", "enabling against a failed unit must keep it enabled")
      assert.equal(cleared.ActiveState, "inactive", "install-time reset-failed must clear the failure without starting")
      assert.equal(cleared.MainPID, "0", "no daemon may run after enabling against a failed unit")
      await verifyWantsLink()
      await removeUnit()
      // Reset before the re-install so a failure inside it (a route(true) error after the
      // unit file was written, or a unitProof() error) still lets dispose stop and remove
      // the written unit: !removed selects the planned-file branch and a missing proof
      // skips the inode comparison.
      removed = false // The re-install makes the unit file present again for dispose.
      state.proof = undefined
      assert.equal(await route(true), "on")
      state.proof = await unitProof()
      assert.equal(state.proof?.digest, state.plannedUnit, "the re-installed unit must match the planned digest")
      await verifyLocalProfilePath(receipt, true)
      await writeLoginReceipt(receipt, state)
      await verifyPlannedFile()
      const task = await show()
      assert.equal(task.UnitFileState, "enabled", "re-installing must enable the unit")
      assert.equal(task.ActiveState, "inactive", "re-installing must not start the unit")
      assert.equal(task.MainPID, "0", "no daemon may run under the re-installed unit")
      assert.ok((await lstat(link)).isSymbolicLink(), "the default target must link to the re-installed unit")
      await verifyWantsLink()
    })

    await cleanup.mutate(() => unitMutation(["start", name]))
    daemon = await proof()
    await cleanup.mutate(async () => {
      state.detached = { pid: daemon.pid, startId: daemon.startId }
      await verifyLocalProfilePath(receipt, true)
      await writeLoginReceipt(receipt, state)
      await removeUnit()
    })
    await cleanup.mutate(async () => {
      await verifyManagerEnvironment()
      await verifyAbsentUnit(state.detached.pid)
      assert.equal(await route(false), "off")
      assert.deepEqual(await serviceInfo(runCli, registration, state.port),
        { pid: daemon.pid, version: daemon.version, origin: daemon.origin })
      await stopAttested(daemon)
    })
  } finally { await cleanup.cleanup() }
})

console.log(`PASS Linux login-start ${phase}`)
})
