import assert from "node:assert/strict"
import { spawn } from "node:child_process"
import { createInterface } from "node:readline"
import { resolveFixtureJobBinary } from "./native-fixture-process.mjs"

export function startFixtureSocketAttestation() {
  if (process.platform !== "win32") return
  const executable = resolveFixtureJobBinary()
  assert(executable, "Build codenomad-fixture-job to run Windows fixture socket attestation")
  const child = spawn(executable, ["--socket-attestation"], { windowsHide: true, stdio: ["pipe", "pipe", "ignore"] })
  const lines = createInterface({ input: child.stdout })
  const pending = []
  let failure
  const fail = error => {
    failure ??= error
    for (const request of pending.splice(0)) {
      clearTimeout(request.timer)
      request.reject(failure)
    }
  }
  const closed = new Promise(resolve => child.once("close", resolve))
  child.on("error", fail)
  child.stdin.on("error", fail)
  lines.on("close", () => fail(Error("Fixture socket attestation closed")))
  lines.on("line", line => {
    const request = pending.shift()
    if (!request) return fail(Error("Unexpected fixture socket attestation response"))
    clearTimeout(request.timer)
    request.resolve(line)
  })

  const query = command => {
    if (failure) return Promise.reject(failure)
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        fail(Error("Fixture socket attestation timed out"))
        child.kill()
      }, 5000)
      pending.push({ resolve, reject, timer })
      child.stdin.write(`${command}\n`)
    })
  }
  const verify = async (port, peer, pid) => {
    const owner = await query(`tcp ${port} ${peer}`)
    assert.equal(owner, String(pid), `Loopback socket ${port}:${peer} does not belong to fixture PID ${pid}`)
  }
  return {
    verifyOwner: (port, pid) => verify(port, 0, pid),
    verifyPeer: (localPort, remotePort, pid) => verify(remotePort, localPort, pid),
    probeIdentity: async pid => {
      const result = JSON.parse(await query(`pid ${pid}`))
      return result.status === "ok" && /^\d+$/.test(result.startId ?? "")
        ? { status: "ok", identity: { startId: result.startId } }
        : { status: result.status === "dead" ? "dead" : "unknown", identity: null }
    },
    async close() {
      fail(Error("Fixture socket attestation closing"))
      child.stdin.end()
      const kill = setTimeout(() => child.kill(), 1000)
      try { await closed } finally { clearTimeout(kill) }
    },
  }
}
