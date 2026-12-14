import type { MissionDocV3 } from "./schema"

type Wake = (retry: boolean) => void

/** One deferred inventory per link. The last reader from each Location can
 * take over if the owner unloads before it publishes the parent link. */
export function createCalendarChecks() {
  const checks = new Map<string, Map<AbortSignal | undefined, Wake>>()
  return (project: string, parent: string, child: MissionDocV3, signal: AbortSignal | undefined, wake: Wake) => {
    const key = JSON.stringify([project, parent, child.id, child.sessionID])
    const pending = checks.get(key)
    if (pending) {
      pending.set(signal, wake)
      return
    }
    return (done: Promise<unknown>, confirmed: () => boolean) => {
      const readers = new Map([[signal, wake]])
      checks.set(key, readers)
      const finish = () => {
        if (checks.get(key) !== readers) return
        checks.delete(key)
        if (confirmed()) return
        for (const [reader, notify] of readers) {
          if (!reader?.aborted) return notify(!!signal?.aborted)
        }
      }
      void done.then(finish, finish)
    }
  }
}
