import assert from "node:assert/strict"
import { access, readFile, readdir, rm, writeFile } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { resolveLocalExecutable } from "./native-fixture-http.mjs"
import { disposableAccount, reservePort, restoreServicePort, serviceFixtureCleanup, serviceInfo, withLoginStartRoutes } from "./fixtures/opencode-login-start.mjs"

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
const show = async () => Object.fromEntries((await systemctl([
  "show", name, "-p", "MainPID,ActiveState,NRestarts,UnitFileState,ExecMainStartTimestampMonotonic,ExecMainCode,ExecMainStatus,Result",
])).split("\n").map(line => line.split("=")))
const registration = async state => {
  assert.ok(path.isAbsolute(state) && state.startsWith(`${account.home}/`))
  return readFile(path.join(state, "service.json"), "utf8")
}
assert.equal(await linger(), "no")

await withLoginStartRoutes(account, cli, async route => {
  let state
  const armCleanup = () => serviceFixtureCleanup(async () => {
    // The enabled unit belongs to the receipt; systemd tracks its exact process and cgroup.
    try {
      await systemctl(["stop", name]).catch(() => {})
      try { await service("stop").catch(() => {}) } finally { assert.equal(await route(false), "off") }
    } finally { await restoreServicePort(service, state.previousPort) }
    await systemctl(["reset-failed", name]).catch(() => {})
    await assert.rejects(access(unit), { code: "ENOENT" })
    await assert.rejects(access(link), { code: "ENOENT" })
    assert.deepEqual(await entries(), state.entries)
    assert.equal(await linger(), "no")
    assert.equal(await service("status"), "stopped")
    await rm(receipt)
  })
  if (phase === "install") {
    assert.equal(await route(), "off")
    await assert.rejects(access(unit), { code: "ENOENT" })
    await assert.rejects(access(link), { code: "ENOENT" })
    assert.equal(await service("status"), "stopped")
    const port = await reservePort()
    await port.close()
    state = { cli, port: port.port, previousPort: await service("get", "port"), manager: await manager(), entries: await entries() }
    assert.match(state.manager, /^[1-9]\d*$/)
    await writeFile(receipt, JSON.stringify(state), { flag: "wx" })
    const cleanup = armCleanup()
    try {
      await cleanup.mutate(() => service("set", "port", String(state.port)))
      assert.equal(await cleanup.mutate(() => route(true)), "on")
      assert.equal(await cleanup.mutate(() => route(true)), "on")
      const task = await show()
      assert.equal(task.UnitFileState, "enabled")
      assert.equal(task.ActiveState, "inactive")
      assert.equal(task.MainPID, "0")
      const contents = await readFile(unit, "utf8")
      assert.match(contents, /^Restart=on-abnormal\nRestartPreventExitStatus=SIGKILL$/m)
      assert.match(contents, /^WantedBy=default.target$/m)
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
  assert.equal(typeof state.previousPort, "string", "the receipt includes the previous port setting")
  const cleanup = armCleanup()
  try {
    if (phase === "cleanup") return
    assert.notEqual(await manager(), state.manager, "the last logout ended the systemd user manager")
    const proof = async () => {
      const info = await serviceInfo(runCli, registration, state.port)
      const task = await show()
      assert.equal(task.ActiveState, "active")
      assert.equal(Number(task.MainPID), info.pid)
      const cmdline = await readFile(`/proc/${info.pid}/cmdline`, "utf8")
      assert.deepEqual(cmdline.split("\0").filter(Boolean), [cli, "serve", "--service"])
      const env = await readFile(`/proc/${info.pid}/environ`, "utf8")
      assert.ok(env.split("\0").includes(`PATH=${account.env.PATH}`))
      return { ...info, restarts: Number(task.NRestarts) }
    }
    const stopped = async expected => {
      await until(async () => (await show()).MainPID === "0", "systemd service stops")
      await delay(6_000)
      assert.equal(Number((await show()).NRestarts), expected)
      assert.equal(await service("status"), "stopped")
    }
    let daemon = await proof()
    await service("stop")
    await stopped(daemon.restarts)

    const occupied = await reservePort(state.port)
    try {
      const before = await show()
      let startError
      try { await cleanup.mutate(() => systemctl(["start", name])) } catch (error) {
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
      await delay(7_000)
      assert.equal((await show()).NRestarts, before.NRestarts, "the occupied port triggers no restart loop")
    } finally {
      try { await systemctl(["stop", name]) } finally { await occupied.close() }
    }

    await cleanup.mutate(() => systemctl(["start", name]))
    daemon = await proof()
    await cleanup.mutate(() => systemctl(["kill", "--signal=SEGV", "--kill-whom=main", name]))
    await until(async () => {
      const row = await show()
      return row.MainPID !== "0" && Number(row.MainPID) !== daemon.pid && Number(row.NRestarts) > daemon.restarts
    }, "systemd restarts after SIGSEGV")
    daemon = await proof()
    await systemctl(["kill", "--signal=KILL", "--kill-whom=main", name])
    await stopped(daemon.restarts)

    await cleanup.mutate(() => systemctl(["start", name]))
    daemon = await proof()
    assert.equal(await route(false), "off")
    assert.equal(await route(false), "off")
    assert.deepEqual(await serviceInfo(runCli, registration, state.port),
      { pid: daemon.pid, version: daemon.version, origin: daemon.origin })
    await service("stop")
  } finally { await cleanup.cleanup() }
})

console.log(`PASS Linux login-start ${phase}`)
