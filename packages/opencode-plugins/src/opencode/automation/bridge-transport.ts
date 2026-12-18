import childProcess from "node:child_process"
import {
  MAX_REGISTRATION_BYTES,
  WINDOWS_INTEROP,
  type AutomationBridgeRegistration,
  type DiscoveredBridgeRegistration,
} from "./bridge-registry"

export const REQUEST_TIMEOUT_MS = 95_000
export const PROBE_TIMEOUT_MS = 5_000
export const OWNERSHIP_PROBE_TIMEOUT_MS = 30_000
export const INSPECTION_TIMEOUT_MS = 15_000
export const RECONNECT_INTERVAL_MS = 250
export const PROBE_CONCURRENCY = 4
const MAX_BRIDGE_RESPONSE_BYTES = 8 * 1024 * 1024

export interface BridgeResponse {
  result?: unknown
  owned?: unknown
  error?: string
  code?: unknown
  titles?: string[]
  developerTarget?: unknown
  restartId?: unknown
  windowState?: unknown
}

export async function callBridge(
  registration: DiscoveredBridgeRegistration,
  body: Record<string, unknown>,
  timeoutMs = PROBE_TIMEOUT_MS,
  signal?: AbortSignal,
): Promise<{ status: number; body: BridgeResponse }> {
  signal?.throwIfAborted()
  const rejectRedirects = body.mode === "developer-restart" || body.mode === "developer-reconnect"
  if (registration[WINDOWS_INTEROP]) return callWindowsBridge(registration, body, timeoutMs, signal, rejectRedirects)
  const requestSignal = signal ? AbortSignal.any([signal, AbortSignal.timeout(timeoutMs)]) : AbortSignal.timeout(timeoutMs)
  const response = await fetch(registration.url, {
    method: "POST",
    headers: { "content-type": "application/json", "x-codenomad-automation-token": registration.token },
    body: JSON.stringify(body),
    signal: requestSignal,
    redirect: rejectRedirects ? "error" : "follow",
  })
  const contentLength = Number(response.headers.get("content-length"))
  if (Number.isFinite(contentLength) && contentLength > MAX_BRIDGE_RESPONSE_BYTES) {
    throw new Error("Native automation bridge response is too large")
  }
  const reader = response.body?.getReader()
  const chunks: Buffer[] = []
  let bytes = 0
  if (reader) {
    while (true) {
      const { done, value } = await reader.read()
      if (done) break
      bytes += value.byteLength
      if (bytes > MAX_BRIDGE_RESPONSE_BYTES) {
        await reader.cancel()
        throw new Error("Native automation bridge response is too large")
      }
      chunks.push(Buffer.from(value))
    }
  }
  return {
    status: response.status,
    body: JSON.parse(Buffer.concat(chunks, bytes).toString("utf8")) as BridgeResponse,
  }
}

function callWindowsBridge(
  registration: AutomationBridgeRegistration,
  body: Record<string, unknown>,
  timeoutMs: number,
  signal: AbortSignal | undefined,
  rejectRedirects: boolean,
): Promise<{ status: number; body: BridgeResponse }> {
  signal?.throwIfAborted()
  return new Promise((resolve, reject) => {
    const child = childProcess.spawn("curl.exe", [
      // First argument disables curlrc, which can turn on redirect following.
      ...(rejectRedirects ? ["--disable", "--globoff"] : []),
      "--verbose", "--silent", "--show-error", "--max-time", String(timeoutMs / 1_000),
      "--noproxy", "*",
      "--request", "POST",
      "--header", "content-type: application/json",
      "--header", `x-codenomad-automation-token: ${registration.token}`,
      "--data-binary", "@-",
      "--write-out", "\n%{http_code}",
      registration.url,
    ], { stdio: ["pipe", "pipe", "pipe"], windowsHide: true })
    const stdout: Buffer[] = []
    const stderr: Buffer[] = []
    let stdoutBytes = 0
    let settled = false
    const finish = (error?: Error) => {
      if (settled) return false
      settled = true
      clearTimeout(timer)
      signal?.removeEventListener("abort", onAbort)
      if (error) reject(error)
      return true
    }
    const timer = setTimeout(() => {
      child.kill()
      finish(new Error("Native automation bridge request timed out"))
    }, timeoutMs)
    const onAbort = () => { child.kill(); finish(signal!.reason) }
    signal?.addEventListener("abort", onAbort, { once: true })
    if (signal?.aborted) { onAbort(); return }
    child.stdout.on("data", (chunk: Buffer) => {
      stdoutBytes += chunk.length
      if (stdoutBytes > MAX_BRIDGE_RESPONSE_BYTES + 16) {
        child.kill()
        finish(new Error("Native automation bridge response is too large"))
        return
      }
      stdout.push(chunk)
    })
    child.stderr.on("data", (chunk: Buffer) => {
      if (stderr.reduce((total, value) => total + value.length, 0) < MAX_REGISTRATION_BYTES) stderr.push(chunk)
    })
    child.on("error", (error) => finish(error))
    child.on("close", (code) => {
      if (!finish()) return
      const output = Buffer.concat(stdout, stdoutBytes).toString("utf8")
      const separator = output.lastIndexOf("\n")
      const status = separator >= 0 ? Number(output.slice(separator + 1)) : NaN
      if (rejectRedirects && status >= 300 && status < 400) {
        reject(new Error("Windows native automation bridge redirected the request"))
        return
      }
      if (code !== 0 || !Number.isInteger(status)) {
        // Curl's exit 7 also covers denied sockets. Its connect diagnostic proves
        // refusal; keep verbose headers/private tokens out of the returned error.
        const refused = code === 7 && /\bfailed: Connection refused\b/i.test(Buffer.concat(stderr).toString("utf8"))
        const error = new Error("Windows native automation bridge request failed")
        reject(refused ? Object.assign(error, { code: "ECONNREFUSED" }) : error)
        return
      }
      try {
        resolve({ status, body: JSON.parse(output.slice(0, separator)) as BridgeResponse })
      } catch {
        reject(new Error("Native automation bridge returned an invalid response"))
      }
    })
    child.stdin.on("error", (error) => finish(error))
    child.stdin.end(JSON.stringify(body))
  })
}
