import assert from "node:assert/strict"
import { readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { OpenCode } from "@opencode/client"
import { Service } from "@opencode/client/service"
import { fixtureChildPid, spawnFixtureChild, stopFixtureChild } from "./native-fixture-guards.mjs"

export function assertRevisionConflict({ status, body }) {
  assert.equal(status, 400, "Expected a native RPC rejection")
  assert.equal(body?._tag, "RpcError")
  assert.equal(body.type, "mission.error")
  assert.equal(body.data?.code, "conflict", "Stale Mission revision")
}

export function goalResumed(before, after) {
  return typeof before?.id === "string" && before.id.trim() !== "" && after?.id === before.id
    && typeof before.boot === "string" && before.boot.trim() !== ""
    && typeof after.boot === "string" && after.boot.trim() !== "" && after.boot !== before.boot
    && (after.status === "active" || after.status === "complete")
}

export async function readGoal(client, root, sessionID, resumeSignal) {
  const timeout = AbortSignal.timeout(15_000)
  const signal = resumeSignal ? AbortSignal.any([resumeSignal, timeout]) : timeout
  while (true) {
    signal.throwIfAborted()
    try {
      return (await client.rpc.call({
        rpcID: "opencode.goal", method: "get", input: { sessionID }, location: { directory: root },
      }, { headers: { "x-opencode-directory": root }, signal })).output
    } catch (error) {
      if (error?._tag !== "RpcError" || error.type !== "rpc.unavailable") throw error
      await delay(100, undefined, { signal })
    }
  }
}

export async function waitForResume(daemon, sessionID, before, timeoutMs) {
  const deadline = Date.now() + timeoutMs
  const signal = AbortSignal.timeout(timeoutMs)
  let after
  try {
    while (Date.now() < deadline) {
      after = await daemon.getGoal(sessionID, signal)
      if (signal.aborted || Date.now() >= deadline) break
      if (goalResumed(before, after)) return after
      await delay(100, undefined, { signal })
    }
  } catch (error) {
    if (!signal.aborted) throw error
  }
  assert.fail(`Expected ${before.id} to resume on a new daemon boot, got ${JSON.stringify(after)}`)
}

export async function finishMissionProbe(daemon, failure) {
  try {
    await daemon?.stop()
  } catch (cleanup) {
    if (failure) throw new AggregateError([failure, cleanup], "Mission probe and cleanup failed")
    throw cleanup
  }
}

export async function startMissionDaemon({
  cli, root, env, cwd = root, label, logFile, spawn = spawnFixtureChild, timeoutMs = 30_000,
}) {
  let output = "", spawnError
  const child = spawn(cli, ["serve", "--service", "--hostname", "127.0.0.1", "--port", "0", "--print-logs"], {
    cwd, fixtureRoot: root, env, windowsHide: true,
  })
  const stopped = new Promise(resolve => child.once("close", resolve))
  const stop = async () => {
    await stopFixtureChild(child, stopped)
    if (logFile) await writeFile(logFile, output)
  }
  try {
    child.on("error", err => { spawnError = err })
    child.stdout.on("data", d => { output += d })
    child.stderr.on("data", d => { output += d })
    const deadline = Date.now() + timeoutMs
    while (!/http:\/\/127\.0\.0\.1:\d+/.test(output)) {
      if (spawnError) throw spawnError
      if (child.exitCode !== null || Date.now() >= deadline) throw new Error(`${label} failed:\n${output.slice(-2000)}`)
      await delay(25)
    }
    const file = path.join(env.XDG_STATE_HOME, "opencode/service.json")
    const pid = await fixtureChildPid(child)
    assert(Number.isSafeInteger(pid) && pid > 0, `${label} did not report its PID`)
    let endpoint
    while (!endpoint && Date.now() < deadline) {
      if (spawnError) throw spawnError
      if (child.exitCode !== null) throw new Error(`${label} exited before registration:\n${output.slice(-2000)}`)
      try {
        if (JSON.parse(await readFile(file, "utf8")).pid === pid) endpoint = await Service.discover({ file })
      } catch {}
      if (!endpoint) await delay(25)
    }
    assert(endpoint, `${label} did not register isolated service.json`)
    const headers = Service.headers(endpoint)
    const client = OpenCode.make({ baseUrl: endpoint.url, headers })
    return { endpoint, headers, client, stop }
  } catch (error) {
    await finishMissionProbe({ stop }, error)
    throw error
  }
}
