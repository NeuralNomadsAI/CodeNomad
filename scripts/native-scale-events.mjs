import path from "node:path"

export function observeRetry(retrying, { type, data: { sessionID, finish } }) {
  if (type === "session.retry.scheduled") retrying.add(sessionID)
  else if (["session.execution.started", "session.execution.succeeded", "session.execution.failed",
    "session.execution.interrupted", "session.step.started", "session.step.first-token", "session.deleted"].includes(type) ||
    (type === "session.step.ended" && finish !== "error")) retrying.delete(sessionID)
}

export function streamWindows() {
  const windows = [], gaps = []
  let open, gap
  return {
    windows, gaps,
    start(at) {
      if (open) return
      if (gap) gap.end = at
      gap = undefined
      open = { start: at, end: Infinity }
      windows.push(open)
    },
    end(at, reason) {
      if (open) open.end = at
      open = undefined
      if (reason && !gap) {
        gap = { start: at, reason }
        gaps.push(gap)
      } else if (!reason && gap) {
        gap.end = at
        gap = undefined
      }
    },
  }
}

export function locationKey(location) {
  if (typeof location?.directory !== "string" || "workspaceID" in location || !path.isAbsolute(location.directory)) return
  const directory = path.normalize(location.directory)
  return process.platform === "win32" ? directory.toLowerCase() : directory
}

export function sessionLocations() {
  const known = new Map()
  return {
    remember(id, location) { known.set(id, locationKey(location)) },
    eventDirectory(event) {
      const { sessionID, location } = event.data
      const placement = event.type === "session.created" || event.type === "session.moved"
      const supplied = event.location ?? (placement ? location : undefined)
      const directory = supplied === undefined ? known.get(sessionID) : locationKey(supplied)
      if (placement) known.set(sessionID, locationKey(location ?? supplied))
      if (event.type === "session.deleted") known.delete(sessionID)
      return directory
    },
  }
}

// Each candidate needs an owning Location and a common live epoch. Within that epoch,
// a higher sequence delivered on the same session lane proves a lower ID was skipped.
export function compareEvents(native, subscriber, locations, cutoff, finish, { workloadStart = -Infinity, sessions = [] } = {}) {
  const overlap = native.stream.windows.flatMap(left => subscriber.stream.windows.flatMap(right => {
    const start = Math.max(left.start, right.start)
    const end = Math.min(left.end, right.end, finish)
    return start < end ? [{ start, end }] : []
  }))
  const inWindow = (at, window) => at >= window.start && at < window.end
  const laneKey = (event, window) => JSON.stringify([window.start, event.sessionID, event.aggregate])
  const covered = [], matched = [], missing = [], unresolved = [], gaps = [], duplicates = [], relativeLag = []
  let ineligible = 0
  for (const event of native.events.values()) {
    const created = event.created ?? event.at
    if (created < workloadStart || created >= cutoff) continue
    if (!locations.has(event.directory) || !event.sessionID || !event.aggregate ||
        !Number.isSafeInteger(event.seq) || !Number.isFinite(event.created)) {
      ineligible++
      continue
    }
    const window = overlap.find(window => inWindow(event.created, window) && inWindow(event.at, window))
    if (!window) {
      gaps.push(event)
      continue
    }
    covered.push({ event, window })
  }
  const passed = new Map()
  for (const { event, window } of covered) {
    const deliveries = subscriber.events.get(event.id)?.times.filter(at => inWindow(at, window)) ?? []
    if (!deliveries.length) continue
    matched.push(event)
    relativeLag.push(deliveries[0] - event.at)
    if (deliveries.length > 1) duplicates.push({ ...event, extraDeliveries: deliveries.length - 1 })
    const lane = laneKey(event, window)
    passed.set(lane, Math.max(event.seq, passed.get(lane) ?? -1))
  }
  const matchedIds = new Set(matched.map(event => event.id))
  for (const { event, window } of covered) {
    if (matchedIds.has(event.id)) continue
    if (subscriber.events.has(event.id)) {
      gaps.push(event)
    } else if ((passed.get(laneKey(event, window)) ?? -1) > event.seq) {
      missing.push(event)
    } else if (window.end < finish) {
      gaps.push(event)
    } else {
      unresolved.push(event)
    }
  }
  const matchedSessions = new Set(matched.map(event => event.sessionID))
  const unverifiedSessions = sessions.filter(id => !matchedSessions.has(id))
  const inconclusive = Boolean(gaps.length || unresolved.length || unverifiedSessions.length || native.stream.gaps.length)
  return {
    compared: matched.length + missing.length,
    matched: matched.length, missing, unresolved, gaps, ineligible, duplicates, relativeLag, inconclusive, unverifiedSessions,
    overlapMs: overlap.reduce((sum, window) => sum + window.end - window.start, 0),
    streamGaps: subscriber.stream.gaps,
  }
}
