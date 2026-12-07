import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import { mkdtemp, readFile, readdir, realpath, rm, writeFile } from "node:fs/promises"
import { createServer } from "node:net"
import os from "node:os"
import path from "node:path"
import { launchFixture, rustOrigin, signInFixture, until } from "../../packages/rune-app/fixtures/fixture-host.mjs"
import { createAttestedFetch, fixtureFetch, verifyLoopbackListenerOwner } from "../native-fixture-http.mjs"
import { assertNoSystemOpenCodeConfig, setFixtureToolPath } from "../native-fixture-environment.mjs"
import { fixtureSystemEnvironment } from "../native-fixture-root.mjs"
import { command, rustServer, windows } from "./opencode-installation.mjs"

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
  return { home, env, run: (exe, args) => command(exe, args, home, env) }
}

export async function withLoginStartRoutes(account, cli, run) {
  const root = await mkdtemp(path.join(account.home, "codenomad-login-test-"))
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
    })
  } finally {
    try { await http?.dispose() } finally {
      try { await host?.stop() } finally { await rm(root, { recursive: true, force: true, maxRetries: 5 }) }
    }
  }
}

export async function reservePort(port = 0) {
  const server = createServer()
  await new Promise((resolve, reject) => {
    server.once("error", reject)
    server.listen(port, "127.0.0.1", resolve)
  })
  return { port: server.address().port, close: () => new Promise(resolve => server.close(resolve)) }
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
