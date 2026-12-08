import { AsyncResource } from "node:async_hooks"

// Content-addressed plugin reloads instantiate this module again in the same
// native host. Keep in-flight project mutations exclusive across incarnations,
// including work already admitted before the old registrations were disposed.
const registryKey = Symbol.for("codenomad.missions.exclusive.v1")
const pendingKey = Symbol.for("codenomad.missions.exclusive.pending.v1")
type Job = () => Promise<() => void>
type Lane = { tail: Promise<void>; waiting: Set<Job> }
const host = globalThis as typeof globalThis & {
  [registryKey]?: Map<string, Promise<void>>
  [pendingKey]?: Map<string, Lane>
}
const queues = host[registryKey] ??= new Map<string, Promise<void>>()
const lanes = host[pendingKey] ??= new Map<string, Lane>()

export function runMissionExclusive<T>(key: string, operation: () => Promise<T>, signal?: AbortSignal): Promise<T> {
  if (signal?.aborted) return Promise.reject(signal.reason)
  let lane = lanes.get(key)
  const previous = queues.get(key)
  // An older bundle may have appended a promise to the shared tail. Start a
  // new queue behind that promise so both incarnations keep their ordering.
  if (!lane || lane.tail !== previous) {
    const waiting = new Set<Job>()
    const tail = (previous ?? Promise.resolve()).then(async () => {
      let complete: (() => void) | undefined
      for (const job of waiting) {
        complete?.()
        waiting.delete(job)
        complete = await job()
      }
      if (queues.get(key) === tail) queues.delete(key)
      if (lanes.get(key)?.tail === tail) lanes.delete(key)
      complete?.()
    })
    lane = { tail, waiting }
    lanes.set(key, lane)
    queues.set(key, tail)
  }
  const { waiting } = lane
  return new Promise<T>((resolve, reject) => {
    const cancel = () => {
      waiting.delete(job)
      reject(signal?.reason)
    }
    // The drain can start in a different native invocation. Run each job in
    // the context that queued it, including its own database witness.
    const job = AsyncResource.bind(async () => {
      signal?.removeEventListener("abort", cancel)
      try { const result = await operation(); return () => resolve(result) }
      catch (error) { return () => reject(error) }
    })
    waiting.add(job)
    signal?.addEventListener("abort", cancel, { once: true })
  })
}

/** Refuse contention before effects when the caller already holds another lock. */
export function runAvailableMissionExclusive<T>(key: string, operation: () => Promise<T>): Promise<T> {
  if (queues.has(key)) return Promise.reject(new Error("Mission mutation is busy"))
  return runMissionExclusive(key, operation)
}
