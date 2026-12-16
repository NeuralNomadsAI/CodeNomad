import assert from "node:assert/strict"
import { execFile } from "node:child_process"
import { randomUUID } from "node:crypto"
import { existsSync, renameSync, rmSync, writeFileSync } from "node:fs"
import { mkdir, readFile, realpath, rm, writeFile } from "node:fs/promises"
import { createServer } from "node:http"
import os from "node:os"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { promisify } from "node:util"
import { captureFixtureOutput, fixtureShuttingDown, onFixtureSignal, registerFixtureChild } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { createAttestedFetch, createStreamRedactor, redactSecrets, resolveWorktreePackage, stripFixtureServerSecrets, verifyLoopbackListenerOwner } from "./native-fixture-http.mjs"
import { assertFixtureRegistry, assertNoSystemOpenCodeConfig, fixtureDaemonSwitches, setFixtureLocations, setFixtureToolPath } from "./native-fixture-environment.mjs"
import { fixtureOpenCodeFetch } from "./native-fixture-location.mjs"
import { requireFixtureRoot, setFixtureSubprocessEnvironment, temporaryFixtureRoot } from "./native-fixture-root.mjs"
import { fixtureChildPid, spawnFixtureChild, stopFixtureChild } from "./native-fixture-guards.mjs"
import { startFixtureSocketAttestation } from "./native-fixture-windows-attestation.mjs"

const execFileAsync = promisify(execFile)
const MAX_PROVIDER_BODY_BYTES = 2 * 1024 * 1024
const { OpenCode } = await import(resolveWorktreePackage("@opencode/client"))
const { Service } = await import(resolveWorktreePackage("@opencode/client/service"))

function assertNoAncestorProjectConfig(directory) {
  let current = directory
  for (;;) {
    for (const marker of [".opencode", ".agents", ".claude", "opencode.json", "opencode.jsonc", "AGENTS.md", "CLAUDE.md"]) {
      assert(!existsSync(path.join(current, marker)),
        `Project-config fixture ancestor must not contain ${marker}: ${current}`)
    }
    const parent = path.dirname(current)
    if (parent === current) break
    current = parent
  }
}

/** The resolved `opencode` folder fixtures are created in. With `projectConfig` the daemon reads
 * every ancestor's `.opencode/`, so it must lie outside the user's home and have no ancestor config. */
export async function fixtureParent({ projectConfig = false } = {}) {
  const requested = path.join(projectConfig && process.env.CODENOMAD_NATIVE_FIXTURE_PARENT || os.tmpdir(), "opencode")
  await mkdir(requested, { recursive: true })
  // The resolved path is both checked and used, so a link out of the home cannot reintroduce its ancestors.
  const parent = await realpath(requested)
  if (projectConfig) {
    if (!process.env.CI) {
      const relative = path.relative(await realpath(os.homedir()), parent)
      assert(path.isAbsolute(relative) || relative.split(path.sep)[0] === "..",
        "Project-config fixtures read every ancestor directory: set CODENOMAD_NATIVE_FIXTURE_PARENT outside your home")
    }
    assertNoAncestorProjectConfig(parent)
  }
  return parent
}

// Inherited only to run binaries: never provider credentials, cloud SDK settings, Git
// variables or user profile paths (a daemon reads all of them for provider discovery).
const INHERITED = /^(PATH|PATHEXT|SYSTEMROOT|WINDIR|COMSPEC|SYSTEMDRIVE|OS|NUMBER_OF_PROCESSORS|PROCESSOR_ARCHITECTURE|PROGRAMFILES|PROGRAMFILES\(X86\)|PROGRAMW6432|COMMONPROGRAMFILES|COMMONPROGRAMFILES\(X86\)|COMMONPROGRAMW6432|LANG|LANGUAGE|LC_[A-Z_]+|TZ|CI|USER|LOGNAME|TERM)$/i

/** The environment of a fixture-owned child: allowlisted process variables, then a private
 * home, profile, temp, XDG and npm tree under `root`, then `extra`. */
export async function fixtureEnvironment(root, extra = {}) {
  root = requireFixtureRoot(root)
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => INHERITED.test(key)))
  const temp = path.join(root, "tmp")
  Object.assign(env, {
    HOME: root, USERPROFILE: root, OPENCODE_TEST_HOME: root,
    APPDATA: path.join(root, "AppData", "Roaming"), LOCALAPPDATA: path.join(root, "AppData", "Local"),
    // Redirect %ProgramData% for runtimes before 2.5.0; 2.5.0+ resolves ProgramData from the OS drive (guarded by assertNoSystemOpenCodeConfig).
    ProgramData: path.join(root, "ProgramData"), TEMP: temp, TMP: temp, TMPDIR: temp,
    XDG_CONFIG_HOME: path.join(root, "XDG_CONFIG_HOME"), XDG_DATA_HOME: path.join(root, "XDG_DATA_HOME"),
    XDG_STATE_HOME: path.join(root, "XDG_STATE_HOME"), XDG_CACHE_HOME: path.join(root, "XDG_CACHE_HOME"),
    npm_config_userconfig: path.join(root, ".npmrc"), npm_config_globalconfig: path.join(root, "global.npmrc"), npm_config_cache: path.join(root, "npm-cache"),
    ...extra,
  })
  assertFixtureEnvironment(env, extra)
  for (const directory of [env.APPDATA, env.LOCALAPPDATA, env.ProgramData, temp]) await mkdir(directory, { recursive: true })
  return setFixtureSubprocessEnvironment(env, root)
}

export async function fixtureToolEnvironment(root) {
  const env = await fixtureEnvironment(root)
  setFixtureLocations(env, env.HOME)
  setFixtureToolPath(env)
  env.GIT_ALLOW_PROTOCOL = "file"
  return env
}

// These options may coincide with the parent only when the fixture supplies them.
const explicitSettings = new Set([
  ...fixtureDaemonSwitches, "npm_config_audit", "npm_config_fund", "npm_config_registry", "CNRS_FIXTURE_NO_USER_PATH",
])

export function assertFixtureEnvironment(env, extra = {}) {
  if (env.npm_config_registry !== undefined) assertFixtureRegistry(env.npm_config_registry)
  const leaked = Object.keys(env).filter(key => !INHERITED.test(key)
    && !(explicitSettings.has(key) && Object.hasOwn(extra, key) && extra[key] === env[key])
    && process.env[key] !== undefined && process.env[key] === env[key])
  assert.deepEqual(leaked, [], "A fixture child inherits only allowlisted variables")
  assert(Object.keys(env).every(key => !/^(GIT_|CLOUDSDK_|GOOGLE_|AWS_|AZURE_)|_API_KEY$/i.test(key)), "No Git, cloud or provider credential variable reaches a fixture child")
}

/** Registers the fixture daemon where host-side discovery looks (`$XDG_STATE_HOME/opencode/service[-<name>].json`
 * of the fixture `env`), so a fixture host child finds this daemon and never the user's shared service. */
export async function writeFixtureServiceRegistration(env, { url, pid, version, password }, name) {
  const directory = path.join(env.XDG_STATE_HOME, "opencode")
  await mkdir(directory, { recursive: true })
  const file = path.join(directory, name ? `service-${name}.json` : "service.json")
  await writeFile(file, JSON.stringify({ url, pid, version, password }))
  return file
}

// Shared by product-contract fixtures. Explicit owned process, random password,
// private discovery/database/home, and a loopback synthetic provider only.
// `projectConfig` lets the daemon read a fixture project's own `.opencode/` folder. Project discovery
// walks every ancestor directory, so outside CI the fixture must live outside the user's home
// (`CODENOMAD_NATIVE_FIXTURE_PARENT`), or it would read the user's own agents and skills.
// `registry` points the daemon's package installs at a loopback fake npm registry
// (`npm_config_registry`), so package fixtures never reach the public registry.
// `service` enables native persisted calendar wakes in this owned child only.
// `flags` sets OPENCODE_FLAGS in the owned daemon for native flag qualification.
// `cleanup` removes the private profile after the daemon and provider have stopped.
// `run` also receives the daemon's `env`, the environment of every other fixture-owned child.
async function settledWithin(work, timeout) {
  const timer = new AbortController()
  try {
    return await Promise.race([
      Promise.resolve(work).then(() => true, () => true),
      delay(timeout, false, { signal: timer.signal }),
    ])
  } finally { timer.abort() }
}

async function removeProfile(directory) {
  const options = { recursive: true, force: true }
  if (process.platform !== "win32") return rm(directory, { ...options, maxRetries: 5 })
  // Bun on Windows can return EPERM immediately despite rm's maxRetries while an image is loaded.
  for (let attempt = 0; ; attempt++) {
    try {
      return await rm(directory, options)
    } catch (error) {
      if (attempt === 5 || !["EACCES", "EBUSY", "EPERM", "ENOTEMPTY", "EMFILE", "ENFILE"].includes(error.code)) throw error
      await delay(100 * (attempt + 1))
    }
  }
}

export async function withProductRuntime(cli, prepare, run, options = {}) {
  const { projectConfig = false, registry, cleanup = false, resolveCli, profileWork, afterShutdown } = options
  if (!resolveCli) assert(cli && path.isAbsolute(cli), "Pass an absolute isolated CLI executable path")
  if (registry) assertFixtureRegistry(registry)
  assertNoSystemOpenCodeConfig()
  const parent = await fixtureParent({ projectConfig })
  let root, preparation, runtime, removal, unblock, failure
  const startup = new AbortController()
  const remove = () => root && (removal ??= removeProfile(root))
  const discard = writer => removal ??= (async () => {
    const abandoned = `${root}.abandoned-${randomUUID()}`
    for (let attempt = 0; ; attempt++) {
      try {
        renameSync(root, abandoned)
        break
      } catch (error) {
        if (error.code === "ENOENT") return
        if (attempt === 5 || !["EACCES", "EBUSY", "EPERM", "ENOTEMPTY"].includes(error.code)) {
          throw Error(`Unable to discard fixture profile ${root}: ${error.message}`, { cause: error })
        }
        await delay(100 * (attempt + 1))
      }
    }
    // Occupy the old path until the writer settles or the process exits.
    writeFileSync(root, "", { flag: "wx" })
    unblock = () => {
      if (!unblock) return
      process.off("exit", unblock)
      unblock = undefined
      rmSync(root, { force: true })
    }
    process.once("exit", unblock)
    void Promise.resolve(writer).then(unblock, unblock).catch(console.error)
    await removeProfile(abandoned)
  })()
  const untrack = cleanup ? onFixtureSignal(async () => {
    const writers = Promise.allSettled([preparation, afterShutdown && runtime, profileWork?.()])
    if (await settledWithin(writers, 12_000) || !root) return remove()
    await discard(writers)
    return unblock
  }, () => startup.abort(), { untilSettled: true }) : undefined
  try {
    assert(!cleanup || !fixtureShuttingDown(), "Fixture shutting down")
    // Install the signal hook before allocation, then publish the path in the same JS turn.
    root = temporaryFixtureRoot(path.join(parent, "product-native-"))
    preparation = prepareProductRuntime(root, prepare, options, startup.signal)
    const prepared = await preparation
    startup.signal.throwIfAborted()
    if (resolveCli) cli = resolveCli(root)
    runtime = runProductRuntime(root, cli, run, options, prepared)
    return await runtime
  } catch (error) {
    failure = error
    throw error
  } finally {
    try {
      if (cleanup) {
        const writer = profileWork?.()
        if (writer && !await settledWithin(writer, 2_000)) {
          await discard(writer)
        } else {
          await remove()
        }
      }
    } catch (error) {
      if (failure) throw new AggregateError([failure, error], "Fixture execution and cleanup failed")
      throw error
    } finally { untrack?.() }
  }
}

async function prepareProductRuntime(root, prepare, { projectConfig, registry, flags, cleanup, git = true }, signal) {
  const password = randomUUID()
  const env = await fixtureEnvironment(root, {
    ...(registry ? { npm_config_registry: registry, npm_config_audit: "false", npm_config_fund: "false" } : {}),
    OPENCODE_CONFIG_DIR: path.join(root, "config"), OPENCODE_DB: path.join(root, "fixture.db"),
    ...(projectConfig ? {} : { OPENCODE_CONFIG_PROJECT_DISABLE: "1", OPENCODE_DISABLE_PROJECT_CONFIG: "1" }), OPENCODE_DISABLE_MODELS_FETCH: "1", OPENCODE_DISABLE_FFF: "1",
    OPENCODE_SERVER_PASSWORD: password, ...(flags === undefined ? {} : { OPENCODE_FLAGS: flags }) })
  for (const key of ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"]) {
    await mkdir(env[key], { recursive: true })
  }
  setFixtureLocations(env, root)
  setFixtureToolPath(env)
  await mkdir(env.OPENCODE_CONFIG_DIR)
  signal.throwIfAborted()
  const configuration = await prepare({ root, configDirectory: env.OPENCODE_CONFIG_DIR, signal, env: stripFixtureServerSecrets(env) })
  signal.throwIfAborted()
  if (git && !existsSync(path.join(root, ".git"))) {
    await execFileAsync("git", ["-c", "core.hooksPath=", "init", "--quiet", "--template=", root], {
      windowsHide: true, timeout: cleanup ? 5_000 : 30_000, env,
    })
  }
  return { password, env, configuration }
}

async function runProductRuntime(root, cli, run, { service = false, respond, quota, cleanup, noGit, loopbackProviders = [], afterShutdown, nativeRequestTimeout }, { password, env, configuration }) {
  const requests = []
  const providerRequests = []
  const kinds = new WeakMap()
  let providerError
  // Keep idle sockets until fixture teardown: OpenCode's pooled reuse can race a server idle close.
  const provider = createServer({ keepAliveTimeout: 0 }, async (req, res) => {
    providerRequests.push({ method: req.method, path: req.url.split("?", 1)[0] })
    try {
      if (req.method !== "POST" || req.url !== "/v1/chat/completions") {
        if (quota && req.method === "GET") await quota(req, res)
        else res.writeHead(404).end()
        return
      }
      const chunks = []
      let bytes = 0
      for await (const chunk of req.iterator({ destroyOnReturn: false })) {
        bytes += chunk.length
        if (bytes > MAX_PROVIDER_BODY_BYTES) {
          providerError ??= Error("Fixture provider request body exceeds 2 MiB")
          res.writeHead(413, { connection: "close" }).end()
          req.resume()
          return
        }
        chunks.push(chunk)
      }
      const request = JSON.parse(Buffer.concat(chunks, bytes).toString("utf8"))
      requests.push(request)
      const kind = req.headers["x-codenomad-fixture-kind"]
      if (kind) kinds.set(request, kind)
      const scripted = await respond?.(request, kind, res) ?? { role: "assistant", content: "FIXTURE_ANSWER" }
      if (res.destroyed || res.writableEnded) return
      if (!request.stream) {
        res.setHeader("Content-Type", "application/json")
        res.end(JSON.stringify({ id: "fixture", object: "chat.completion", model: "fixture",
          choices: [{ index: 0, message: scripted, finish_reason: "stop" }] }))
        return
      }
      res.setHeader("Content-Type", "text/event-stream")
      const deltas = scripted[Symbol.asyncIterator] ? scripted : [scripted]
      const write = (delta, finish_reason) => {
        res.write(`data: ${JSON.stringify({ id: "fixture", object: "chat.completion.chunk", model: "fixture",
          choices: [{ index: 0, delta, finish_reason }], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } })}\n\n`)
      }
      let tools = false
      for await (const delta of deltas) {
        if (res.destroyed) return
        tools ||= !!delta.tool_calls
        write(delta, null)
      }
      if (res.destroyed) return
      write({}, tools ? "tool_calls" : "stop")
      res.end("data: [DONE]\n\n")
    } catch (error) { providerError ??= error; res.destroy(error) }
  })
  const outRedactor = createStreamRedactor([password])
  const errRedactor = createStreamRedactor([password])
  let output = "", stdout = "", spawnError
  const appendOut = chunk => { if (chunk) { stdout = (stdout + chunk).slice(-65536); output = (output + chunk).slice(-65536) } }
  const appendErr = chunk => { if (chunk) output = (output + chunk).slice(-65536) }
  const currentStdout = () => stdout + outRedactor.peek()
  const currentOutput = () => output + outRedactor.peek() + errRedactor.peek()
  let child, stopped, attestedFetch, socketAttestation, disposal, daemonOutput
  const dispose = () => disposal ??= (async () => {
    try {
      try {
        if (child) await stopFixtureChild(child, stopped)
      } finally {
        try { await attestedFetch?.close() } finally { await socketAttestation?.close() }
      }
    } finally {
      provider.closeAllConnections()
      await new Promise(resolve => provider.close(resolve))
    }
  })()
  const untrack = cleanup ? registerFixtureChild(dispose) : undefined
  try {
    await new Promise((resolve, reject) => {
      provider.once("error", reject)
      provider.listen(0, "127.0.0.1", resolve)
    })
    assert(!cleanup || !fixtureShuttingDown(), "Fixture shutting down")
    const quotaOrigin = `http://127.0.0.1:${provider.address().port}/`
    const baseURL = `${quotaOrigin}v1`
    const providers = { ...configuration?.providers, fixture: {
      package: "@opencode/ai/providers/openai-compatible", settings: { baseURL, apiKey: "fixture-only" },
      models: { fixture: {}, ...configuration?.providers?.fixture?.models },
    } }
    for (const id of loopbackProviders) {
      // Retain provider settings loaded by OpenCode from the fixture's config files.
      providers[id] = { ...providers[id], settings: { ...providers[id]?.settings, baseURL } }
    }
    env.OPENCODE_CONFIG_CONTENT = JSON.stringify({
      update: "disable", ...configuration, model: "fixture/fixture", enabled_providers: ["fixture", ...loopbackProviders],
      providers,
    })
    child = spawnFixtureChild(cli, ["serve", ...(service ? ["--service"] : []), "--hostname", "127.0.0.1", "--port", "0", "--print-logs"], { cwd: root, fixtureRoot: root, env, noGit, windowsHide: true })
    if (afterShutdown) daemonOutput = captureFixtureOutput(child, root, "fixture-daemon")
    stopped = new Promise(resolve => child.once("close", code => {
      appendOut(outRedactor.flush())
      appendErr(errRedactor.flush())
      resolve(code)
    }))
    child.on("error", error => { spawnError = error })
    child.stdout.on("data", data => appendOut(outRedactor.push(data)))
    child.stderr.on("data", data => appendErr(errRedactor.push(data)))
    const deadline = Date.now() + 30_000
    let announcedUrl
    while (!(announcedUrl = currentStdout().match(/^server listening on (http:\/\/127\.0\.0\.1:\d+)\/?\r?\n/m)?.[1])) {
      if (spawnError) throw spawnError
      if (child.exitCode !== null || Date.now() > deadline) throw new Error(redactSecrets(currentOutput().slice(-3000), [password]))
      await delay(25)
    }
    let endpoint
    const pid = await fixtureChildPid(child)
    assert(Number.isSafeInteger(pid) && pid > 0, "Private OpenCode did not report its PID")
    if (service) {
      const file = path.join(env.XDG_STATE_HOME, "opencode/service.json")
      while (!endpoint && Date.now() < deadline) {
        if (spawnError) throw spawnError
        assert.equal(child.exitCode, null, "Owned service exited before registration")
        try {
          // Read registration locally without calling Service.discover(), which sends /api/info before OS attestation.
          const raw = JSON.parse(await readFile(file, "utf8"))
          if (raw.pid === pid && raw.url === announcedUrl) {
            const auth = raw.auth ?? { type: "basic", username: "opencode", password: raw.password ?? password }
            endpoint = { url: raw.url, auth }
          }
        } catch { /* Registration publication and readiness may still be in flight. */ }
        if (!endpoint) await delay(25)
      }
    } else endpoint = { url: announcedUrl, auth: { type: "basic", username: "opencode", password } }
    assert(endpoint && endpoint.url === announcedUrl)
    const port = Number(new URL(endpoint.url).port)
    socketAttestation = startFixtureSocketAttestation()
    const verifyOwner = socketAttestation?.verifyOwner ?? verifyLoopbackListenerOwner
    await verifyOwner(port, pid)
    attestedFetch = createAttestedFetch(new URL(endpoint.url).origin, port, pid, socketAttestation)
    const boundedFetch = fixtureOpenCodeFetch(root, request => {
      const { pathname } = new URL(request.url)
      // Event subscribers are cancelled by their consumer or fixture teardown.
      if (request.method === "GET" && pathname === "/api/event") {
        return attestedFetch(request)
      }
      const timeout = nativeRequestTimeout?.(request.method, pathname) ?? 30_000
      return attestedFetch(request, {
        signal: AbortSignal.any([request.signal, AbortSignal.timeout(timeout)]),
      })
    })
    const headers = Service.headers(endpoint)
    const client = OpenCode.make({ baseUrl: endpoint.url, headers, fetch: boundedFetch })
    assert.equal((await client.server.info()).pid, pid)
    const result = await run({ client, root, requests, providerRequests, requestKind: request => kinds.get(request),
      quotaOrigin, env, daemonLog: currentOutput,
      daemonOutputFiles: daemonOutput?.files ?? [],
      connection: { endpoint, pid, headers, client, fetch: boundedFetch, socketAttestation, assertCurrent() {} } })
    if (providerError) throw providerError
    return result
  } catch (error) {
    throw providerError ?? error
  } finally {
    try {
      await dispose()
      if (daemonOutput) {
        await daemonOutput.done
        await afterShutdown({ root })
      }
    } finally {
      untrack?.()
      if (!cleanup) {
        await writeFile(path.join(root, "daemon.log"), redactSecrets(output, [password]))
        console.log(`Isolated fixture: ${root}`)
      }
    }
  }
}
