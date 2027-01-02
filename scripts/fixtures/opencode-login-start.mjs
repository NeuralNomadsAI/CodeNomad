import assert from "node:assert/strict"
import { execFile, spawn } from "node:child_process"
import { randomInt, randomUUID } from "node:crypto"
import { mkdtempSync } from "node:fs"
import { lstat, readFile, readdir, realpath, rename, rm, writeFile } from "node:fs/promises"
import { createServer } from "node:net"
import os from "node:os"
import path from "node:path"
import { promisify } from "node:util"
import { launchFixture, onFixtureSignal, rustOrigin, signInFixture, until } from "../../packages/rune-app/fixtures/fixture-host.mjs"
import { createAttestedFetch, fixtureFetch, verifyLoopbackListenerOwner } from "../native-fixture-http.mjs"
import { assertNoSystemOpenCodeConfig, setFixtureToolPath } from "../native-fixture-environment.mjs"
import { fixtureSystemEnvironment } from "../native-fixture-root.mjs"
import { rustServer, windows, withOwnedFixtureDirectory } from "./opencode-installation.mjs"

const exec = promisify(execFile)
export async function loginCommand(exe, args, cwd, env) {
  const { stdout } = await exec(exe, args, { cwd, env, windowsHide: true, timeout: 15_000 })
  return stdout.trim()
}

export async function withLoginAccountLock(account, run) {
  const file = path.join(account.home, ".codenomad-login-fixture.lock")
  await verifyLocalProfilePath(file, true)
  // Use an OS handle, so a forced runner exit closes the pipe and releases the
  // lock without making the next recovery run steal a stale PID-based lock.
  const script = `
    $ErrorActionPreference='Stop'
    $lock=[IO.File]::Open($env:CODENOMAD_LOGIN_LOCK, 'OpenOrCreate', 'ReadWrite', 'None')
    try { [Console]::WriteLine('owned'); $null=[Console]::In.ReadLine() }
    finally { $lock.Dispose() }
  `
  const [executable, args] = windows
    ? [path.join(account.env.SystemRoot, "System32/WindowsPowerShell/v1.0/powershell.exe"),
      ["-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(script, "utf16le").toString("base64")]]
    : ["/usr/bin/flock", ["-n", "-F", "--", file, "/bin/sh", "-c", "printf 'owned\\n'; IFS= read -r line || :"]]
  // On Linux, terminal Ctrl+C must leave the helper alive until cleanup closes stdin.
  const child = spawn(executable, args,
    { cwd: account.home, env: { ...account.env, CODENOMAD_LOGIN_LOCK: file }, detached: !windows, windowsHide: true })
  child.stdin.on("error", () => {})
  let exited = false
  const closed = new Promise(resolve => {
    const finish = () => { exited = true; resolve() }
    child.once("close", finish)
    child.once("error", finish)
  })
  let output = "", work, release, interrupted = false
  child.stdout.on("data", chunk => { output += chunk })
  child.stderr.resume()
  const unlock = () => release ??= (async () => { child.stdin.end(); await closed })()
  const untrack = onFixtureSignal(async () => {
    await work?.catch(() => {})
    await unlock()
  }, () => { interrupted = true }, { untilSettled: true })
  try {
    const assertHeld = () => assert.ok(!exited && child.exitCode === null && child.signalCode === null,
      "Another login fixture holds this account's lock, or the lock process exited")
    await until(() => { assertHeld(); return output.trim() === "owned" }, "acquire the login fixture lock", 5_000)
    assert(!interrupted, "Login fixture is shutting down")
    work = Promise.resolve().then(() => run(assertHeld))
    return await work
  } finally { try { await unlock() } finally { untrack() } }
}

export async function writeLoginReceipt(file, value) {
  const temporary = `${file}.${randomUUID()}.tmp`
  try {
    await writeFile(temporary, JSON.stringify(value), { flag: "wx", flush: true })
    await rename(temporary, file)
  } finally { await rm(temporary, { force: true }) }
}

export function serviceFixtureCleanup(dispose) {
  let pending, closing
  const cleanup = () => closing ??= (async () => {
    await pending?.catch(() => {})
    await dispose()
  })()
  // Start before the backend stops; also join the same cleanup if signal teardown times out.
  const unregisterEarly = onFixtureSignal(cleanup, undefined, { beforeChildren: true })
  const unregisterLate = onFixtureSignal(cleanup, undefined, { untilSettled: true })
  const disarm = () => { unregisterEarly(); unregisterLate() }
  return {
    mutate(action) {
      assert(!closing, "Login fixture is shutting down")
      pending = Promise.resolve(pending).catch(() => {}).then(action)
      return pending
    },
    disarm,
    async cleanup() { try { await cleanup() } finally { disarm() } },
  }
}

export async function verifyRunningWslFixture(distro, cli, runWsl, read = readFile) {
  assert.match(distro, /^CodeNomad-Native-Fixture(?:-[a-z\d]+)?$/i)
  const user = /^\/home\/(cn-native-fixture(?:-[a-z\d]+)?)\/[a-zA-Z0-9._/-]+$/.exec(cli)?.[1]
  assert.ok(user && !cli.split("/").includes(".."), "The CLI must be inside the disposable Linux home")
  const listed = (await runWsl(["--list", "--running", "--quiet"])).replaceAll("\0", "")
    .split(/\r?\n/).map(name => name.trim()).find(name => name.toLowerCase() === distro.toLowerCase())
  assert.ok(listed, "Start the dedicated WSL distro before running the fixture")
  const home = `/home/${user}`
  const marker = `\\\\wsl$\\${listed}\\home\\${user}\\.codenomad-login-fixture`
  assert.equal((await read(marker, "utf8")).trim(), user, "The running distro must carry the disposable account marker")
  return { distro: listed, home, user }
}

const profileDirectories = {
  home: [],
  config: [".config", "opencode"],
  state: [".local", "state", "opencode"],
  data: [".local", "share", "opencode"],
  cache: [".cache", "opencode"],
  bin: [".cache", "opencode", "bin"],
  log: [".local", "share", "opencode", "log"],
}

export function verifyLoginEnvironment(entries, label, { home, runtime, windows: taskWindows = false } = {}) {
  let observedHome
  for (const entry of entries) {
    const equals = entry.indexOf("=")
    if (equals <= 0) continue
    const name = entry.slice(0, equals).toUpperCase()
    const value = entry.slice(equals + 1)
    if (name === (taskWindows ? "USERPROFILE" : "HOME")) observedHome = value
    if (taskWindows && name === "HOME" && value) {
      assert.equal(path.win32.normalize(value).toLowerCase(), path.win32.normalize(home).toLowerCase(),
        `${label} HOME differs from the disposable home`)
    }
    if (name === "XDG_RUNTIME_DIR" && runtime && value === runtime) continue
    assert.ok(!/^(?:XDG_|OPENCODE_)/.test(name), `${label} sets ${name}; use the default disposable profile`)
    if (name === "WSLENV") {
      for (const item of value.split(":")) {
        assert.ok(!/^(?:XDG_|OPENCODE_|(?:HOME|USERPROFILE|APPDATA|LOCALAPPDATA|PROGRAMDATA)(?:\/|$))/i.test(item),
          `${label} forwards an OpenCode profile setting through WSLENV`)
      }
    }
  }
  if (taskWindows) {
    assert.ok(observedHome && path.win32.normalize(observedHome).toLowerCase() === path.win32.normalize(home).toLowerCase(),
      `${label} does not use the disposable Windows profile`)
  } else assert.equal(observedHome, home, `${label} does not use the disposable home`)
}

export async function verifyLocalProfilePath(target, file = false) {
  assert.ok(path.isAbsolute(target) && path.normalize(target) === target, "The fixture profile path must be absolute and normalized")
  let current = path.parse(target).root
  for (const component of target.slice(current.length).split(path.sep).filter(Boolean)) {
    current = path.join(current, component)
    const info = await lstat(current).catch(error => {
      if (error.code !== "ENOENT") throw error
    })
    if (!info) break
    assert.ok(!info.isSymbolicLink() && await realpath(current) === current,
      "The disposable profile cannot contain linked paths")
    assert.ok(file && current === target ? info.isFile() && info.nlink === 1 : info.isDirectory(),
      "Unexpected object in the disposable profile")
  }
}

const readDirectoryIfPresent = (directory, options) => readdir(directory, options).catch(error => {
  if (error.code === "ENOENT") return []
  throw error
})

export async function verifyPristineServiceProfile(profile) {
  for (const kind of ["config", "state"]) {
    assert.ok((await readDirectoryIfPresent(profile[kind])).length === 0,
      `The disposable OpenCode ${kind} directory must be absent or empty`)
  }
}

export async function removeFixtureServiceFiles(profile) {
  for (const kind of ["state", "config"]) {
    const file = path.join(profile[kind], "service.json")
    await verifyLocalProfilePath(file, true)
    await rm(file, { force: true })
  }
}

// Probe fixed default paths before the CLI can create directories. A resumed
// Linux phase uses the paths already qualified when its receipt was created.
export async function verifyLocalServiceProfile(home, runCli, { pristine = true } = {}) {
  const paths = Object.fromEntries(Object.entries(profileDirectories).map(([kind, parts]) => [kind, path.join(home, ...parts)]))
  for (const target of Object.values(paths)) await verifyLocalProfilePath(target)
  if (pristine) await verifyPristineServiceProfile(paths)
  else for (const kind of ["config", "state"]) await verifyLocalProfilePath(path.join(paths[kind], "service.json"), true)
  if (runCli) {
    for (const [kind, expected] of Object.entries(paths)) {
      const reported = await runCli(["debug", "paths", kind])
      assert.equal(path.normalize(reported), expected, `Unexpected default OpenCode ${kind} path`)
    }
  }
  return paths
}

export async function verifyPristineWslServiceProfile(profile, linux) {
  await linux(["/bin/sh", "-ec", `
    for directory do
      test ! -e "$directory" && test ! -L "$directory" && continue
      test ! -L "$directory" && test -d "$directory" || exit 1
      entry=$(find "$directory" -mindepth 1 -maxdepth 1 -print -quit)
      if [ -n "$entry" ]; then
        echo "The disposable OpenCode directory must be absent or empty: $directory" >&2
        exit 1
      fi
    done
  `, "check-pristine-service", profile.config, profile.state])
}

export async function verifyWslServiceProfile(home, linux, runCli, { pristine = true } = {}) {
  assert.match(home, /^\/home\/cn-native-fixture(?:-[a-z\d]+)?$/)
  verifyLoginEnvironment((await linux(["/usr/bin/env", "-0"])).split("\0"), "WSL launcher", {
    home, runtime: `/run/user/${await linux(["/usr/bin/id", "-u"])}`,
  })
  await linux(["/bin/sh", "-ec", `
    if [ -e /etc/opencode ] || [ -L /etc/opencode ]; then
      test ! -L /etc/opencode && test -d /etc/opencode || exit 1
      entry=$(find /etc/opencode -mindepth 1 -maxdepth 1 -print -quit)
      test -z "$entry"
    fi
  `])
  const paths = Object.fromEntries(Object.entries(profileDirectories).map(([kind, parts]) => [kind, path.posix.join(home, ...parts)]))
  await linux(["/bin/sh", "-ec", `
    check_path() (
      wanted=$1
      IFS=/
      set -f
      set -- \${wanted#/}
      prefix=
      for part do
        prefix=$prefix/$part
        test ! -L "$prefix" || exit 1
        test -e "$prefix" || exit 0
        test -d "$prefix" && test -x "$prefix" || exit 1
      done
    )
    for directory do check_path "$directory"; done
  `, "check-opencode-profile", ...Object.values(paths)])
  if (pristine) await verifyPristineWslServiceProfile(paths, linux)
  if (runCli) {
    for (const [kind, expected] of Object.entries(paths)) {
      assert.equal(await runCli(["debug", "paths", kind]), expected, `Unexpected default WSL OpenCode ${kind} path`)
    }
  }
  return paths
}

export async function disposableAccount() {
  const { username, homedir } = os.userInfo()
  assert.match(username, /^cn-native-fixture(?:-[a-z\d]+)?$/i, "Use a fresh cn-native-fixture account on a disposable VM")
  const home = await realpath(homedir)
  assert.equal((await readFile(path.join(home, ".codenomad-login-fixture"), "utf8")).trim(), username,
    "The disposable VM account must carry its login fixture marker")
  assertNoSystemOpenCodeConfig()
  const env = fixtureSystemEnvironment()
  setFixtureToolPath(env)
  env.HOME = home
  if (windows) {
    assert.ok(path.isAbsolute(process.env.ProgramData))
    env.ProgramData = process.env.ProgramData
    const managedConfig = await readdir(path.join(env.ProgramData, "opencode")).catch(error => {
      if (error.code === "ENOENT") return []
      throw error
    })
    assert.deepEqual(managedConfig, [], "Use a VM without system-managed OpenCode configuration")
    env.USERPROFILE = home
    env.APPDATA = path.join(home, "AppData", "Roaming")
    env.LOCALAPPDATA = path.join(home, "AppData", "Local")
    env.HOMEDRIVE = path.parse(home).root.slice(0, -1)
    env.HOMEPATH = home.slice(env.HOMEDRIVE.length)
  } else {
    assert.ok(process.getuid() > 0, "Use an unprivileged systemd user")
    env.XDG_RUNTIME_DIR = `/run/user/${process.getuid()}`
  }
  return { home, env, run: (exe, args) => loginCommand(exe, args, home, env) }
}

export async function withLoginStartRoutes(account, cli, run) {
  return withOwnedFixtureDirectory(mkdtempSync(path.join(account.home, "codenomad-login-test-")), async root => {
    const config = path.join(root, "config.yaml")
    const password = randomUUID()
    let host, http
    try {
      await writeFile(config, `server:\n  opencodeBinary: ${JSON.stringify(cli)}\n`)
      host = launchFixture(rustServer(), [root, path.join(root, "identity.json"), "0", ""], {
        cwd: root, env: { ...account.env, CLI_CONFIG: config, CNRS_SERVER_PASSWORD: password, CNRS_FIXTURE_STDIN_STOP: "1" },
        shutdown: "shutdown\n", redact: [password],
      })
      http = await signInFixture(await host.ready(rustOrigin), password, await host.pid())
      return await run(async enabled => {
        const request = enabled === undefined ? undefined : {
          method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ enabled }),
        }
        const response = await http.fetch("/api/opencode/login-start", { ...request, signal: AbortSignal.timeout(90_000) })
        const body = await response.text()
        assert.equal(response.status, 200, body)
        return JSON.parse(body).state
      }, http, root)
    } finally {
      try { await http?.dispose() } finally { await host?.stop() }
    }
  })
}

async function bindPort(port) {
  const server = createServer()
  await new Promise((resolve, reject) => {
    server.once("error", reject)
    server.listen(port, "127.0.0.1", resolve)
  })
  return { port: server.address().port, close: () => new Promise(resolve => server.close(resolve)) }
}

export async function reservePort(port = 0, { registrationDirectory, excludedPorts } = {}) {
  if (port) return bindPort(port) // The occupied-port test binds its own recorded fixture port.
  const defaultState = path.join(os.homedir(), ...profileDirectories.state)
  const xdgState = process.env.XDG_STATE_HOME && path.join(process.env.XDG_STATE_HOME, "opencode")
  const excluded = new Set(excludedPorts)
  for (const directory of new Set([defaultState, xdgState, registrationDirectory].filter(Boolean))) {
    for (const entry of await readDirectoryIfPresent(directory, { withFileTypes: true })) {
      if (!entry.isFile() || !/^service(?:-.*)?\.json$/.test(entry.name)) continue
      try {
        const { url } = JSON.parse(await readFile(path.join(directory, entry.name), "utf8")) ?? {}
        if (typeof url === "string" && URL.canParse(url)) excluded.add(Number(new URL(url).port))
      } catch (error) {
        if (error.code !== "ENOENT" && !(error instanceof SyntaxError)) throw error
      }
    }
  }
  for (let attempt = 0; attempt < 32; attempt++) {
    // Built-in and channel-derived OpenCode defaults are all below 60000.
    const candidate = randomInt(60_000, 65_536)
    if (excluded.has(candidate)) continue
    try { return await bindPort(candidate) } catch (error) {
      if (error.code !== "EADDRINUSE" && error.code !== "EACCES") throw error
    }
  }
  throw Error("No private fixture port available outside OpenCode's default and excluded ports")
}

export async function serviceInfo(runCli, readRegistration, port, { listenerProof, anonymous = false } = {}) {
  const origin = `http://127.0.0.1:${port}`
  await until(async () => await runCli(["service", "status"]) === origin, "fixture service listening", 60_000)
  const state = await runCli(["debug", "paths", "state"])
  const registration = JSON.parse(await readRegistration(state))
  assert.equal(registration.url, origin)
  const { pid } = registration
  assert.ok(Number.isSafeInteger(pid) && pid > 0)
  if (listenerProof) await listenerProof(pid)
  else await verifyLoopbackListenerOwner(port, pid)
  const password = await runCli(["service", "get", "password"])
  assert.ok(password)
  const transport = listenerProof ? fixtureFetch : createAttestedFetch(origin, port, pid)
  try {
    if (anonymous) {
      const reply = await transport(`${origin}/api/info`, { signal: AbortSignal.timeout(10_000) })
      assert.equal(reply.status, 401, "the forwarded service still requires authentication")
      await reply.body?.cancel()
    }
    const reply = await transport(`${origin}/api/info`, {
      headers: { authorization: `Basic ${Buffer.from(`opencode:${password}`).toString("base64")}` },
      signal: AbortSignal.timeout(10_000),
    })
    assert.equal(reply.status, 200)
    const info = await reply.json()
    assert.equal(info.pid, pid)
    return { pid, version: info.version, origin }
  } finally { await transport.close?.() }
}
