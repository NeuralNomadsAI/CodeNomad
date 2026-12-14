import type { MissionDocV3 } from "./schema"

type Wake = () => void

/** Join the barrier, not the inventory result. Each surviving Location can
 * recheck the current wait under the parent's lifecycle lock. */
export function createCalendarChecks() {
  const checks = new Map<string, Map<AbortSignal | undefined, Wake>>()
  return (project: string, parent: string, child: MissionDocV3, signal: AbortSignal | undefined, wake: Wake) => {
    const key = JSON.stringify([project, parent, child.id, child.sessionID])
    const pending = checks.get(key)
    if (pending) {
      pending.set(signal, wake)
      return
    }
    return (done: Promise<unknown>) => {
      const readers = new Map([[signal, wake]])
      checks.set(key, readers)
      const finish = () => {
        if (checks.get(key) !== readers) return
        checks.delete(key)
        for (const [reader, notify] of readers) {
          if (!reader?.aborted) notify()
        }
      }
      void done.then(finish, finish)
    }
  }
}
