import assert from "node:assert/strict"
import { randomUUID } from "node:crypto"
import { access, realpath } from "node:fs/promises"
import path from "node:path"
import { launchFixture, onFixtureSignal, rustOrigin, signInFixture } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { createAttestedRelay, RELAY_PLACEHOLDER_PASSWORD, resolveLocalExecutable, stripFixtureServerSecrets } from "./native-fixture-http.mjs"
import { withProductRuntime } from "./native-product-fixture.mjs"
import { sseReader } from "./perf/lib.mjs"

const repo = path.resolve(import.meta.dirname, "..")
const bundles = path.join(repo, "packages/opencode-plugins/dist/plugins")
const executable = `codenomad-rs${process.platform === "win32" ? ".exe" : ""}`
const postJson = body => ({
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify(body),
})

/** Provisioning uses the Rust server's normal installer against the daemon's private config. */
export async function withCodenomadRs({
  cli, prepare = async () => ({}), plugins = process.env.CNRS_PROVISION_PLUGINS, ...runtimeOptions
}, run) {
  cli = resolveLocalExecutable(cli, "isolated OpenCode CLI executable")
  if (process.platform === "win32" && process.env.APPDATA) {
    const userNpm = path.join(process.env.APPDATA, "npm")
    const prefix = await realpath(userNpm).catch(error => {
      if (error.code === "ENOENT") return userNpm
      throw error
    })
    const relative = path.relative(prefix, cli)
    assert(path.isAbsolute(relative) || relative.split(path.sep)[0] === "..",
      "Install the OpenCode CLI in a private fixture directory outside the user's npm prefix")
  }
  const server = resolveLocalExecutable(process.env.RUNE_SERVER_EXE ??
    path.resolve(repo, process.env.CARGO_TARGET_DIR ?? "packages/server-rs/target", "debug", executable), "codenomad-rs executable")
  const provision = plugins === true ? "1" : plugins
  if (provision) {
    await access(bundles).catch(cause => {
      throw Error("Build plugin assets with `npm run build --workspace @codenomad/opencode-plugins`", { cause })
    })
  }
  return withProductRuntime(cli, prepare, async ({ client, connection, env, root, requests }) => {
    const authorization = new Headers(connection.headers).get("authorization")
    assert(authorization, "The fixture daemon must require authentication")
    const relay = await createAttestedRelay(connection.endpoint.url, connection.pid, {
      requireClientAttestation: true,
      injectAuthorization: authorization,
    })
    const password = randomUUID()
    let host, http
    const subscriptions = new Set()
    const lifetime = new AbortController()
    const untrackSignal = onFixtureSignal(() => relay.close(), () => lifetime.abort())
    try {
      host = launchFixture(server, [root, path.join(root, "identity.json"), "0", cli], {
        cwd: root,
        env: {
          ...stripFixtureServerSecrets(env),
          GIT_CONFIG_NOSYSTEM: "1",
          GIT_CONFIG_GLOBAL: path.join(root, "empty.gitconfig"),
          GIT_TEMPLATE_DIR: "",
          GIT_CEILING_DIRECTORIES: path.dirname(root),
          npm_config_prefix: path.join(root, "npm-prefix"),
          CODENOMAD_REMOTE_CONTROL: "disabled",
          CNRS_FIXTURE_NO_USER_PATH: "1",
          CNRS_FIXTURE_NPM_PREFIX_ONLY: "1",
          CNRS_FIXTURE_URL: relay.origin,
          CNRS_FIXTURE_PASSWORD: RELAY_PLACEHOLDER_PASSWORD,
          CNRS_FIXTURE_STDIN_STOP: "1",
          CNRS_SERVER_PASSWORD: password,
          ...(provision ? { CNRS_PROVISION_PLUGINS: provision, CNRS_PLUGIN_ASSETS: bundles, CNRS_PLUGIN_PROFILE_ROOT: root } : {}),
        },
        shutdown: "shutdown\n",
        redact: [password],
      })
      relay.allowClientPid(host.pid(), host.closed)
      const origin = await host.ready(rustOrigin)
      http = await signInFixture(origin, password, await host.pid())
      const fetch = http.fetch
      const openWorkspace = async (directory = root) => {
        const reply = await fetch("/api/workspaces", postJson({ path: directory }))
        const body = await reply.text()
        assert.equal(reply.status, 201, `Workspace opening failed: ${body}`)
        return JSON.parse(body)
      }
      const { promise: eventsFailed, reject: rejectEvents } = Promise.withResolvers()
      const subscribeEvents = async onEvent => {
        const ids = { clientId: randomUUID(), connectionId: randomUUID() }
        const route = `/api/events?${new URLSearchParams(ids)}`
        const stop = await sseReader(fetch, async (data, _at, event) => {
          if (event === "codenomad.client.ping") {
            const pong = await fetch("/api/client-connections/pong", postJson(ids))
            assert.equal(pong.status, 204, "CodeNomad rejected the SSE pong")
          } else {
            await onEvent(JSON.parse(data))
          }
        }, 20_000, { route, signal: lifetime.signal, onFailure: rejectEvents })
        const close = async () => {
          subscriptions.delete(close)
          await stop()
        }
        subscriptions.add(close)
        return close
      }
      return await Promise.race([eventsFailed, run({ root, fetch, openWorkspace, subscribeEvents, client, requests })])
    } finally {
      lifetime.abort()
      try {
        await Promise.all([...subscriptions].map(close => close()))
      } finally {
        try {
          await http?.dispose()
        } finally {
          try { await host?.stop() } finally {
            try { await relay.close() } finally { untrackSignal() }
          }
        }
      }
    }
  }, { ...runtimeOptions, cleanup: true })
}
