import { setTimeout as sleep } from "node:timers/promises"
export { sleep }

export const now = () => performance.timeOrigin + performance.now()
export const MARKER = /MK[A-Z]{2}\d{6}K/g

export async function json(send, route, { method = "GET", headers, body } = {}) {
  const response = await send(route, {
    method, headers: { ...headers, ...(body === undefined ? {} : { "content-type": "application/json" }) },
    body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(60_000),
  })
  if (!response.ok) {
    await response.body?.cancel?.().catch(() => {})
    throw Error(`${method} ${route} returned ${response.status}`)
  }
  const text = await response.text()
  return text ? JSON.parse(text) : undefined
}

export async function sseReader(send, onFrame, openTimeout = 15_000, { route = "/api/event", signal, onFailure, onRawFrame } = {}) {
  const controller = new AbortController()
  const openTimer = setTimeout(() => controller.abort(Error("SSE open timed out")), openTimeout)
  let response
  try {
    response = await send(route, { signal: AbortSignal.any([controller.signal, signal ?? AbortSignal.timeout(360_000)]) })
  } finally {
    clearTimeout(openTimer)
  }
  if (!response.ok || !response.headers.get("content-type")?.startsWith("text/event-stream")) {
    controller.abort()
    void response.body?.cancel?.().catch(() => {})
    throw Error(`Expected SSE at ${route} (HTTP ${response.status})`)
  }
  let failure
  const cancelled = () => controller.signal.aborted || signal?.aborted
  const reading = (async () => {
    const decoder = new TextDecoder()
    let buffer = ""
    for await (const chunk of response.body) {
      if (cancelled()) break
      const at = now()
      buffer += decoder.decode(chunk, { stream: true })
      let boundary
      while (!cancelled() && (boundary = /\r?\n\r?\n/.exec(buffer))) {
        const frame = buffer.slice(0, boundary.index)
        const rawHandled = onRawFrame?.(frame, at)
        if (rawHandled?.then) await rawHandled
        const lines = frame.split(/\r?\n/)
        const data = lines.filter(line => line.startsWith("data:")).map(line => line.slice(5).trimStart()).join("\n")
        buffer = buffer.slice(boundary.index + boundary[0].length)
        if (data) {
          const event = lines.find(line => line.startsWith("event:"))?.slice(6).trimStart()
          const handled = onFrame(data, at, event)
          if (handled?.then) await handled
        }
      }
    }
    if (!cancelled()) throw Error(`SSE ended at ${route}`)
  })().catch(error => {
    if (cancelled()) return
    failure = error
    onFailure?.(error)
  })
  return async () => {
    controller.abort()
    void response.body?.cancel?.().catch(() => {})
    await Promise.race([reading, sleep(2000, undefined, { ref: false })])
    if (failure) throw failure
  }
}

export function p95(values) {
  const sorted = values.filter(Number.isFinite).sort((a, b) => a - b)
  return sorted[Math.ceil(sorted.length * .95) - 1]
}
