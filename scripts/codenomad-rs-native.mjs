import assert from "node:assert/strict"
import { execFile } from "node:child_process"
import { randomUUID } from "node:crypto"
import { constants, accessSync, realpathSync } from "node:fs"
import { access, mkdir } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { createInterface } from "node:readline"
import { promisify } from "node:util"
import { captureFixtureOutput, launchRustFixture, onFixtureSignal, rustOrigin, signInFixture, until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { createAttestedFetch, createAttestedRelay, fixtureTarget, isLocalAbsolutePath, RELAY_PLACEHOLDER_PASSWORD, resolveLocalExecutable, stripFixtureServerSecrets } from "./native-fixture-http.mjs"
import { assertFixtureRegistry } from "./native-fixture-environment.mjs"
import { withProductRuntime, writeFixtureServiceRegistration } from "./native-product-fixture.mjs"
import { fixturePath } from "./native-fixture-location.mjs"
import { sseReader } from "./perf/lib.mjs"

const repo = path.resolve(import.meta.dirname, "..")
const bundles = path.join(repo, "packages/opencode-plugins/dist/plugins")
const executable = `codenomad-rs${process.platform === "win32" ? ".exe" : ""}`
const execFileAsync = promisify(execFile)
const postJson = body => ({
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify(body),
})

async function settleCleanup(tasks) {
  const results = await Promise.allSettled(tasks)
  const errors = results.filter(result => result.status === "rejected").map(result => result.reason)
  if (errors.length === 1) throw errors[0]
  if (errors.length > 1) throw new AggregateError(errors, "Rust fixture cleanup failed")
}

export function primaryFixture(fixture, backend) {
  if (!backend) return fixture
  // Callers can destructure methods before a restart and read process state afterwards.
  for (const [key, value] of Object.entries(backend)) {
    if (typeof value === "function") fixture[key] = (...args) => backend[key](...args)
    else Object.defineProperty(fixture, key, { enumerable: true, get: () => backend[key] })
  }
  fixture.restartServer = async () => { backend = await backend.restart() }
  return fixture
}

/** Provisioning uses the Rust server's normal installer against the daemon's private config. */
export async function withCodenomadRs({
  cli, cliInstallRoot = process.env.CODENOMAD_NATIVE_CLI_ROOT,
  prepare = async () => ({}), beforeServer, plugins = process.env.CNRS_PROVISION_PLUGINS, fixturePluginAssets,
  deferBackend = false, distinctBackendConfig = false, genericKernel = false, catalog, afterShutdown,
  missions = false, missionsRead = false, serverEnv, httpConnections, routeTrace, onNativeRequest, beforeNativeEventChunk,
  rejectNativeRequest, observeNativeRequest, ...runtimeOptions
}, run) {
  assert(typeof cli === "string" && cli, "Pass an isolated OpenCode CLI executable path")
  const resolveCli = root => {
    const candidate = resolveLocalExecutable(path.resolve(root, cli), "isolated OpenCode CLI executable")
    const within = (directory, file) => {
      const relative = path.relative(directory, file)
      return relative && !path.isAbsolute(relative) && relative.split(path.sep)[0] !== ".."
    }
    if (!within(root, candidate)) {
      assert(isLocalAbsolutePath(cliInstallRoot),
        "Set CODENOMAD_NATIVE_CLI_ROOT to the private OpenCode install directory")
      const prefix = realpathSync.native(cliInstallRoot)
      const relative = path.relative(prefix, candidate).split(path.sep)
      assert(within(prefix, candidate) && relative.length === 5 &&
        relative[0] === "node_modules" && relative[1] === "@opencode" &&
        /^cli(?:-[a-z0-9-]+)?$/.test(relative[2]) && relative[3] === "bin" &&
        /^opencode(?:\.exe)?$/.test(relative[4]), "OpenCode CLI must belong to the allowlisted private npm install")
      accessSync(path.join(prefix, "package-lock.json"), constants.R_OK)
      const locationNames = /^(HOME|USERPROFILE|APPDATA|LOCALAPPDATA|TEMP|TMP|TMPDIR|XDG_(CONFIG|DATA|STATE|CACHE)_HOME|XDG_RUNTIME_DIR|npm_config_prefix)$/i
      const userLocations = [os.homedir(), ...Object.entries(process.env)
        .filter(([name]) => locationNames.test(name)).map(([, value]) => value)]
      for (let location of userLocations.filter(isLocalAbsolutePath)) {
        try { location = realpathSync.native(location) } catch (error) {
          if (error.code !== "ENOENT") throw error
        }
        assert(path.relative(location, prefix) && !within(location, prefix) && !within(prefix, location),
          "The private OpenCode install root must be separate from the user's directories")
      }
      assert(path.dirname(prefix) !== prefix, "The private OpenCode install must be in a dedicated directory")
    }
    accessSync(candidate, constants.X_OK)
    return candidate
  }
  const server = resolveLocalExecutable(process.env.RUNE_SERVER_EXE ??
    path.resolve(repo, process.env.CARGO_TARGET_DIR ?? "packages/server-rs/target", "debug", executable), "codenomad-rs executable")
  if (catalog) assertFixtureRegistry(catalog)
  const provision = plugins === true ? "1" : plugins
  if (provision && !fixturePluginAssets) {
    await access(bundles).catch(cause => {
      throw Error("Build plugin assets with `bun run --cwd packages/opencode-plugins build`", { cause })
    })
  }
  let callback, handlerFailure, backendCleanup
  const handlers = new Set()
  const backendOutputs = []
  const result = await withProductRuntime(cli, prepare, async ({
    client, connection, env, root, requests, providerRequests, quotaOrigin, requestKind, daemonLog, daemonOutputFiles,
  }) => {
    const pluginAssets = fixturePluginAssets ? fixturePath(root, path.resolve(root, fixturePluginAssets)) : bundles
    if (provision && fixturePluginAssets) await access(pluginAssets)
    const authorization = new Headers(connection.headers).get("authorization")
    assert(authorization, "The fixture daemon must require authentication")
    const lifetime = new AbortController()
    const backends = new Set()
    let backendCount = 0
    const { promise: eventsFailed, reject: rejectEvents } = Promise.withResolvers()
    void eventsFailed.catch(() => {})
    const stopBackends = () => backendCleanup ??= settleCleanup([...backends].map(backend => backend.stop()))
    const untrackSignal = onFixtureSignal(stopBackends, () => lifetime.abort())
    const startBackend = options => launchBackend(options)
    const launchBackend = async (options = {}, existingIdentity) => {
      const { selectedWsl = false, wslEnvironment = false, wslKernel = false, stoppedDeveloper = false } = options
      lifetime.signal.throwIfAborted()
      const relay = await createAttestedRelay(connection.endpoint.url, connection.pid, {
        requireClientAttestation: true,
        injectAuthorization: authorization,
        socketAttestation: connection.socketAttestation,
        beforeEventChunk: beforeNativeEventChunk,
        acceptUpgrade: url => url.pathname === "/api/experimental/client-mcp",
        onRequest: (onNativeRequest || observeNativeRequest || rejectNativeRequest) && (async (req, res, url) => {
          lifetime.signal.throwIfAborted()
          observeNativeRequest?.(req.method, url.pathname, url.search)
          if (rejectNativeRequest?.(req.method, url.pathname)) {
            req.resume()
            res.writeHead(503, { "content-type": "application/json", connection: "close" })
            res.end('{"error":"Fixture refused this native request"}')
            return false
          }
          if (!onNativeRequest) return
          const work = Promise.resolve().then(() => onNativeRequest(req, res, url))
          handlers.add(work)
          try {
            return await work
          } catch (error) {
            handlerFailure ??= { error }
            rejectEvents(error)
            throw error
          } finally { handlers.delete(work) }
        }),
      })
      const password = randomUUID()
      const occurrence = backendCount++
      const identity = existingIdentity ?? path.join(root, occurrence === 0 ? "identity.json" : `${randomUUID()}.json`)
      const data = identity.slice(0, -5) + ".data"
      const subscriptions = new Set()
      let host, http, raw, stopped
      const stop = () => stopped ??= (async () => {
        try {
          await settleCleanup([...subscriptions].map(close => close()))
        } finally {
          try { await settleCleanup([http?.dispose(), raw?.close()]) } finally {
            try { await host?.stop() } finally {
              try { await relay.close() } finally { backends.delete(backend) }
            }
          }
        }
      })()
      const backend = { stop }
      backends.add(backend)
      try {
        lifetime.signal.throwIfAborted()
        const backendEnv = stripFixtureServerSecrets(env)
        if (distinctBackendConfig) {
          for (const key of ["OPENCODE_CONFIG_DIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME"]) {
            backendEnv[key] = path.join(root, `backend-${key}`)
            await mkdir(backendEnv[key], { recursive: true })
          }
        }
        lifetime.signal.throwIfAborted()
        // The injected, attested daemon bypasses executable discovery and lifecycle.
        // This positional label exercises the selected-distro policy without WSL IO.
        const binary = selectedWsl ? "\\\\wsl.localhost\\codenomad-fixture\\opencode" : "fixture-opencode"
        host = launchRustFixture(server, [root, identity, "0", binary], {
          cwd: root,
          noGit: runtimeOptions.noGit,
          env: {
            ...backendEnv,
            CODENOMAD_REMOTE_CONTROL: "disabled",
            CNRS_FIXTURE_URL: relay.origin,
            CNRS_FIXTURE_PASSWORD: RELAY_PLACEHOLDER_PASSWORD,
            CNRS_FIXTURE_STDIN_STOP: "1",
            CNRS_SERVER_PASSWORD: password,
            CNRS_FIXTURE_PROVIDERS: quotaOrigin,
            // Read at each start: a scenario can change it before a restart.
            ...serverEnv,
            ...(routeTrace ? { CNRS_FIXTURE_ROUTE_TRACE: "1" } : {}),
            ...(missions || missionsRead ? { CNRS_FIXTURE_MISSIONS_READ: "1" } : {}),
            ...(missions ? { CNRS_FIXTURE_MISSIONS_RUN: "1" } : {}),
            ...(stoppedDeveloper ? { CODENOMAD_NATIVE_PARENT: "1" } : {}),
            ...(onNativeRequest ? { CLI_LOG_LEVEL: "trace" } : {}),
            ...(wslEnvironment ? { WSL_DISTRO_NAME: "CodeNomadFixture" } : {}),
            ...(wslKernel || genericKernel ? { CNRS_FIXTURE_WSL_KERNEL: wslKernel ? "1" : "generic" } : {}),
            ...(catalog ? { CNRS_FIXTURE_RELEASES: catalog } : {}),
            ...(provision ? { CNRS_PROVISION_PLUGINS: provision, CNRS_PLUGIN_ASSETS: pluginAssets, CNRS_PLUGIN_PROFILE_ROOT: root } : {}),
          },
          shutdown: stoppedDeveloper ? "codenomad:shutdown\n" : "shutdown\n",
          redact: [password],
        })
        if (stoppedDeveloper) createInterface({ input: host.child.stdout, crlfDelay: Infinity }).on("line", line => {
          const prefix = "CODENOMAD_NATIVE_REQUEST:"
          if (!line.startsWith(prefix)) return
          const { id, method } = JSON.parse(line.slice(prefix.length))
          if (method === "developer.status") host.child.stdin.write(`CODENOMAD_NATIVE_RESPONSE:${JSON.stringify({
            v: 1, id, ok: true, result: { status: { state: "stopped" } },
          })}\n`)
        })
        if (afterShutdown) backendOutputs.push(captureFixtureOutput(host.child, root, `fixture-rust-${occurrence}`))
        relay.allowClientPid(host.pid(), host.closed)
        const origin = await host.ready(rustOrigin)
        const pid = await host.pid()
        const signedIn = await signInFixture(origin, password, pid, { connections: httpConnections })
        if (lifetime.signal.aborted) await signedIn.dispose()
        else http = signedIn
        lifetime.signal.throwIfAborted()
        const fetch = (route, init = {}) => http.fetch(route, {
          ...init, signal: AbortSignal.any([lifetime.signal, init.signal ?? AbortSignal.timeout(15_000)]),
        })
        const openWorkspace = async (directory = root) => {
          // Admission can await daemon acquisition, provisioning, and a separate native location request.
          const reply = await fetch("/api/workspaces", {
            ...postJson({ path: fixturePath(root, directory) }), signal: AbortSignal.timeout(90_000),
          })
          const body = await reply.text()
          assert.equal(reply.status, 201, `Workspace opening failed: ${body}`)
          return JSON.parse(body)
        }
        const subscribeEvents = async onEvent => {
          const ids = { clientId: randomUUID(), connectionId: randomUUID() }
          const route = `/api/events?${new URLSearchParams(ids)}`
          const subscription = new AbortController()
          const signal = AbortSignal.any([lifetime.signal, subscription.signal])
          const queue = []
          let handling, queuedCharacters = 0
          const stop = await sseReader(http.fetch, async (data, _at, event) => {
            if (event === "codenomad.client.ping") {
              const pong = await fetch("/api/client-connections/pong", postJson(ids))
              assert.equal(pong.status, 204, "CodeNomad rejected the SSE pong")
              return
            }
            assert(queue.length < 256 && queuedCharacters + data.length <= 4 * 1024 * 1024,
              "Fixture SSE handler is falling behind")
            queue.push(data)
            queuedCharacters += data.length
            if (handling) return
            // Keep callbacks serial without making a slow callback delay protocol pongs.
            const work = Promise.resolve().then(async () => {
              try {
                while (!signal.aborted && queue.length) {
                  const next = queue.shift()
                  queuedCharacters -= next.length
                  await onEvent(JSON.parse(next))
                }
              } catch (error) {
                handlerFailure ??= { error }
                if (!signal.aborted) {
                  subscription.abort()
                  rejectEvents(error)
                }
              } finally {
                handling = undefined
                handlers.delete(work)
              }
            })
            handling = work
            handlers.add(work)
          }, 20_000, { route, signal, onFailure: rejectEvents })
          const close = async () => {
            subscriptions.delete(close)
            subscription.abort()
            queue.length = 0
            await stop()
          }
          subscriptions.add(close)
          return close
        }
        const unauthenticated = (route, init = {}) => {
          const target = fixtureTarget(route, origin)
          assert(target, "Expected a path on the owned CodeNomad origin")
          raw ??= createAttestedFetch(origin, Number(new URL(origin).port), pid)
          return raw(target, { ...init, signal: AbortSignal.any([lifetime.signal, init.signal ?? AbortSignal.timeout(15_000)]) })
        }
        return Object.assign(backend, { fetch, openWorkspace, subscribeEvents, unauthenticated, pid, data,
          backendLog: host.output, backendConfig: backendEnv.OPENCODE_CONFIG_DIR,
          countRouteTrace: label => host.stdout().split(/\r?\n/).filter(line => line === `route-trace ${label}`).length,
          stopServer: stop, killServer: () => host.kill(), serverClosed: host.closed, serverOutput: host.output, ...(routeTrace ? { serverStdout: host.stdout } : {}),
          async restart() {
            await stop()
            return launchBackend(options, identity)
          },
        })
      } catch (error) {
        await stop()
        throw error
      }
    }
    try {
      if (beforeServer) {
        const signal = AbortSignal.any([lifetime.signal, AbortSignal.timeout(30_000)])
        callback = Promise.resolve().then(() => beforeServer({ client, root, signal }))
        await callback
      }
      const backend = deferBackend ? undefined : await startBackend()
      const git = async (directory, ...args) => {
        const { stdout } = await execFileAsync("git", ["-c", "core.hooksPath=", ...args], {
          cwd: fixturePath(root, directory), env, windowsHide: true, timeout: 15_000, signal: lifetime.signal,
        })
        return stdout.trim()
      }
      const fixture = primaryFixture({
        root, fetchNative(route, init = {}) {
          const target = fixtureTarget(route, connection.endpoint.url)
          assert(target, "Expected a path on the owned OpenCode origin")
          const headers = new Headers(connection.headers)
          for (const [name, value] of new Headers(init.headers)) headers.set(name, value)
          return connection.fetch(target, {
            ...init, headers, signal: AbortSignal.any([lifetime.signal, init.signal ?? AbortSignal.timeout(30_000)]),
          })
        }, async registerService() {
          const { pid, version } = await client.server.info()
          const { url, auth: { password } } = connection.endpoint
          await writeFixtureServiceRegistration(env, { url, pid, version, password })
          return { url, password }
        }, env: stripFixtureServerSecrets(env), daemonLog, client, requests, providerRequests, requestKind,
        startBackend, git, signal: lifetime.signal,
        async waitForFixtureProvider(location) {
          // The native catalogue can expose built-in defaults before the workspace providers.
          const timeout = 15_000
          const signal = AbortSignal.any([lifetime.signal, AbortSignal.timeout(timeout)])
          await until(async () => {
            const { data } = await client.provider.list({ location }, { signal })
            return data.some(provider => provider.id === "fixture" && provider.settings?.baseURL === `${quotaOrigin}v1`)
          }, "native fixture provider on loopback", timeout, signal)
        },
        outputFiles: () => [...daemonOutputFiles, ...backendOutputs.flatMap(output => output.files)],
      }, backend)
      callback = Promise.resolve().then(() => run(fixture))
      return await Promise.race([eventsFailed, callback])
    } finally {
      lifetime.abort()
      try { await stopBackends() } finally { untrackSignal() }
    }
  }, {
    ...runtimeOptions, cleanup: true, resolveCli,
    afterShutdown: afterShutdown && (async logs => {
      await backendCleanup
      await settleCleanup(backendOutputs.map(output => output.done))
      await afterShutdown(logs)
    }),
    profileWork: () => callback || handlers.size || backendCleanup
      ? Promise.allSettled([callback, ...handlers, backendCleanup])
      : undefined,
  })
  if (handlerFailure) throw handlerFailure.error
  assert.equal(handlers.size, 0, "Fixture event or relay handler did not settle during teardown")
  return result
}
