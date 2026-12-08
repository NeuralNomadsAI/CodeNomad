import assert from "node:assert/strict"
import { mkdir, rmdir } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const projectCount = 4
const sessionsPerProject = 12
const total = projectCount * sessionsPerProject
const plugins = ["codenomad-session-pruning", "codenomad.automation", "codenomad.missions", "codenomad.memory"]
const turn = index => `Concurrent turn fixture ${index}`
const turnIndexes = new Map(Array.from({ length: total }, (_, index) => [turn(index), index]))
const providerStarted = new Map()
const releaseProvider = Promise.withResolvers()
const reply = { role: "assistant", content: "Concurrent turn completed." }
const nativeRequests = new Set()

await withCodenomadRs({
  cli: process.argv[2],
  plugins: "session-pruning,automation,missions,memory",
  onNativeRequest(method, url) {
    if (method === "GET" && /\/(?:form|permission)$/.test(url.pathname)) nativeRequests.add(url.pathname)
  },
  respond(request) {
    const user = request.messages?.findLast(message => message.role === "user")
    const text = typeof user?.content === "string" ? user.content :
      user?.content?.find(part => part.type === "text")?.text
    const index = turnIndexes.get(text)
    if (index === undefined) return reply
    return (async function* () {
      providerStarted.set(index, performance.now())
      yield { role: "assistant", content: "Running." }
      await releaseProvider.promise
      await delay(index * 20)
      yield reply
    })()
  },
}, async ({ root, client, git, fetch, openWorkspace, subscribeEvents, signal, serverOutput }) => {
  const projects = []
  for (let index = 0; index < projectCount; index++) {
    const directory = path.join(root, `project-${index}`)
    await mkdir(directory)
    await git(directory, "init", "--quiet", "--template=")
    projects.push(await openWorkspace(directory))
  }
  const ready = new Set()
  const terminal = new Map()
  const retries = []
  const nativeTerminal = new Map()
  const nativeRetries = []
  const events = new AbortController()
  let nativeConnected = false
  let eventError
  const nativeObserver = (async () => {
    for await (const event of client.event.subscribe({ signal: AbortSignal.any([signal, events.signal]) })) {
      if (event.type === "server.connected") nativeConnected = true
      if (event.type === "session.retry.scheduled") nativeRetries.push(event.data.error)
      if (/^session\.execution\.(succeeded|failed|interrupted)$/.test(event.type)) {
        nativeTerminal.set(event.data.sessionID, event.type)
      }
    }
  })().catch(error => { if (!events.signal.aborted) eventError = error })
  const stop = await subscribeEvents(({ type, instanceId, status, event }) => {
    if (type === "instance.eventStatus" && status === "connected") ready.add(instanceId)
    if (type !== "instance.event") return
    if (event.type === "session.retry.scheduled") retries.push(event.data.error)
    if (/^session\.execution\.(succeeded|failed|interrupted)$/.test(event.type)) {
      terminal.set(event.data.sessionID, event.type)
    }
  })

  try {
    await until(() => projects.every(project => ready.has(project.id)), "all Rust relay routes connect", 20_000, signal)
    await until(() => nativeConnected, "the native lifecycle observer connects", 20_000, signal)
    const sessions = []
    for (const project of projects) {
      await until(async () => {
        const { data } = await client.plugin.list({ location: project.location }, { signal })
        return plugins.every(id => data.some(plugin => plugin.id === id && plugin.state.status === "active"))
      }, "bundled plugins active", 20_000, signal)
      for (let index = 0; index < sessionsPerProject; index++) {
        sessions.push(await client.session.create({ location: project.location }, { signal }))
      }
    }
    const retiredDirectory = path.join(projects[0].location.directory, "removed")
    await mkdir(retiredDirectory)
    const retired = await client.session.create({ location: { directory: retiredDirectory } }, { signal })
    await rmdir(retiredDirectory)
    // A native read of either pending endpoint would boot the removed Location.
    for (const kind of ["form", "permission"]) {
      const route = `/api/session/${retired.id}/${kind}`
      const response = await fetch(`${projects[0].proxyPath}${route}`)
      assert.equal(response.status, 403, await response.text())
      assert.equal(nativeRequests.has(route), false)
    }

    const started = performance.now()
    // Bound the Windows fixture's per-socket PID attestation independently of
    // model concurrency. Every turn stays live until all have reached the provider.
    for (let offset = 0; offset < sessions.length; offset += 4) {
      await Promise.all(sessions.slice(offset, offset + 4).map((session, index) =>
        client.session.prompt({ sessionID: session.id, text: turn(offset + index) }, { signal })))
    }
    await until(() => providerStarted.size === total, "all conversations overlap at the fake provider", 45_000, signal)
    releaseProvider.resolve()
    await until(() => {
      if (eventError) throw eventError
      return sessions.every(session => nativeTerminal.has(session.id))
    }, "every turn settles in OpenCode", 45_000, signal)
    await until(() => sessions.every(session => terminal.has(session.id)), "all terminal events reach the Rust relay", 45_000, signal)
    const succeeded = sessions.filter(session => nativeTerminal.get(session.id) === "session.execution.succeeded" &&
      terminal.get(session.id) === "session.execution.succeeded").length
    console.log(JSON.stringify({ projects: projects.length, simultaneous: providerStarted.size,
      succeeded, relayedTerminals: terminal.size, retries, nativeRetries,
      providerAdmitMs: Math.round(Math.max(...providerStarted.values()) - started) }))
    assert.equal(succeeded, total)
    assert.deepEqual(nativeRetries, [])
    assert.deepEqual(retries, [])
  } catch (error) {
    console.error(JSON.stringify({ providerStarted: providerStarted.size, terminal: terminal.size,
      nativeTerminal: nativeTerminal.size, retries, nativeRetries }))
    console.error(serverOutput().slice(-8_000))
    throw error
  } finally {
    releaseProvider.resolve()
    events.abort()
    await nativeObserver
    await stop()
  }
})
