type KeyedLock = <T>(key: string, task: () => Promise<T>) => Promise<T>

function createKeyedLock(): KeyedLock {
  const queues = new Map<string, Promise<void>>()
  return async <T>(key: string, task: () => Promise<T>): Promise<T> => {
    const previous = queues.get(key) ?? Promise.resolve()
    let release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    const tail = previous.then(() => gate, () => gate)
    queues.set(key, tail)
    await previous.catch(() => undefined)
    try {
      return await task()
    } finally {
      release()
      if (queues.get(key) === tail) queues.delete(key)
    }
  }
}

const scheduleTickLock = createKeyedLock()
const missionLifecycleLock = createKeyedLock()

/**
 * Outer per-Mission lock for overlapping schedule ticks (spans slow condition evaluation and shell
 * execution). Never acquire this inside `withMissionLifecycleLock`.
 */
export function withScheduleTickLock<T>(
  projectToken: string,
  missionID: string,
  task: () => Promise<T>,
): Promise<T> {
  return scheduleTickLock(`${projectToken}:${missionID}`, task)
}

/**
 * Inner fast per-Mission lock for lifecycle, automation, and goal state transitions across
 * creation, updates, control actions, final reports, idle checks, goal changes, startup
 * reconciliation, and the transition step of schedule ticks.
 *
 * Lock ordering invariant: `withScheduleTickLock` -> `withMissionLifecycleLock` -> `store.lock`.
 */
export function withMissionLifecycleLock<T>(
  projectToken: string,
  missionID: string,
  task: () => Promise<T>,
): Promise<T> {
  return missionLifecycleLock(`${projectToken}:${missionID}`, task)
}
