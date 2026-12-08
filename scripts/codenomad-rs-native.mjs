import assert from "node:assert/strict"
import { execFile } from "node:child_process"
import { randomUUID } from "node:crypto"
import { constants, accessSync, realpathSync } from "node:fs"
import { access } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { promisify } from "node:util"
import { launchRustFixture, onFixtureSignal, rustOrigin, signInFixture } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { createAttestedRelay, isLocalAbsolutePath, RELAY_PLACEHOLDER_PASSWORD, resolveLocalExecutable, stripFixtureServerSecrets } from "./native-fixture-http.mjs"
import { withProductRuntime } from "./native-product-fixture.mjs"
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

/** Provisioning uses the Rust server's normal installer against the daemon's private config. */
export async function withCodenomadRs({
  cli, cliInstallRoot = process.env.CODENOMAD_NATIVE_CLI_ROOT,
  prepare = async () => ({}), beforeServer, plugins = process.env.CNRS_PROVISION_PLUGINS, onNativeRequest, routeTrace,
  beforeNativeEventChunk, ...runtimeOptions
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
  const provision = plugins === true ? "1" : plugins
  if (provision) {
    await access(bundles).catch(cause => {
      throw Error("Build plugin assets with `npm run build --workspace @codenomad/opencode-plugins`", { cause })
    })
  }
  let callback, handlerFailure
  const handlers = new Set()
  const result = await withProductRuntime(cli, prepare, async ({ client, connection, env, root, requests, providerRequests, quotaOrigin }) => {
    if (beforeServer) {
      callback = Promise.resolve().then(() => beforeServer({ client, root, signal: AbortSignal.timeout(30_000) }))
      await callback
    }
    const authorization = new Headers(connection.headers).get("authorization")
    assert(authorization, "The fixture daemon must require authentication")
    const lifetime = new AbortController()
    const { promise: eventsFailed, reject: rejectEvents } = Promise.withResolvers()
    // A hook can fail during the server's initial connection, before run has started.
    void eventsFailed.catch(() => {})
    const relay = await createAttestedRelay(connection.endpoint.url, connection.pid, {
      requireClientAttestation: true,
      injectAuthorization: authorization,
      beforeEventChunk: beforeNativeEventChunk,
      onRequest: onNativeRequest && (async (req, res, url) => {
        lifetime.signal.throwIfAborted()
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
    let host, http
    const subscriptions = new Set()
    const untrackSignal = onFixtureSignal(() => relay.close(), () => lifetime.abort())
    async function startServer() {
      host = launchRustFixture(server, [root, path.join(root, "identity.json"), "0", "fixture-opencode"], {
        cwd: root,
        noGit: runtimeOptions.noGit,
        env: {
          ...stripFixtureServerSecrets(env),
          CODENOMAD_REMOTE_CONTROL: "disabled",
          CNRS_FIXTURE_URL: relay.origin,
          CNRS_FIXTURE_PASSWORD: RELAY_PLACEHOLDER_PASSWORD,
          CNRS_FIXTURE_STDIN_STOP: "1",
          CNRS_SERVER_PASSWORD: password,
          ...(routeTrace ? { CNRS_FIXTURE_ROUTE_TRACE: "1" } : {}),
          CNRS_FIXTURE_PROVIDERS: quotaOrigin,
          ...(provision ? { CNRS_PROVISION_PLUGINS: provision, CNRS_PLUGIN_ASSETS: bundles, CNRS_PLUGIN_PROFILE_ROOT: root } : {}),
        },
        shutdown: "shutdown\n",
        redact: [password],
      })
      relay.allowClientPid(host.pid(), host.closed)
      const origin = await host.ready(rustOrigin)
      http = await signInFixture(origin, password, await host.pid())
    }
    async function stopServer() {
      try {
        await Promise.all([...subscriptions].map(close => close()))
      } finally {
        try { await http?.dispose() }
        finally { await host?.stop() }
      }
    }
    try {
      await startServer()
      const fetch = (route, init = {}) => http.fetch(route, {
        ...init, signal: AbortSignal.any([lifetime.signal, init.signal ?? AbortSignal.timeout(15_000)]),
      })
      const openWorkspace = async (directory = root) => {
        const reply = await fetch("/api/workspaces", postJson({ path: fixturePath(root, directory) }))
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
      const git = async (directory, ...args) => {
        const { stdout } = await execFileAsync("git", ["-c", "core.hooksPath=", ...args], {
          cwd: fixturePath(root, directory), env, windowsHide: true, timeout: 15_000, signal: lifetime.signal,
        })
        return stdout.trim()
      }
      callback = Promise.resolve().then(() => run({
        root, fetch, openWorkspace, subscribeEvents, client, requests, providerRequests, git,
        env: stripFixtureServerSecrets(env), signal: lifetime.signal,
        stopServer: () => host.stop(), serverOutput: () => host.output(),
        ...(routeTrace ? { serverStdout: () => host.stdout() } : {}),
        restartServer: async () => {
          await stopServer()
          lifetime.signal.throwIfAborted()
          await startServer()
        },
      }))
      return await Promise.race([eventsFailed, callback])
    } finally {
      lifetime.abort()
      try { await stopServer() }
      finally { try { await relay.close() } finally { untrackSignal() } }
    }
  }, {
    ...runtimeOptions, cleanup: true, resolveCli,
    profileWork: () => callback || handlers.size ? Promise.allSettled([callback, ...handlers]) : undefined,
  })
  if (handlerFailure) throw handlerFailure.error
  assert.equal(handlers.size, 0, "Fixture event or relay handler did not settle during teardown")
  return result
}
