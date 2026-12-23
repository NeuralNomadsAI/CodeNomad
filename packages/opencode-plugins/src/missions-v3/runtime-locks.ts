import type { Goal } from "@opencode/schema/goal"
import type { DeliveryOwner } from "./autonomy-state"
import type { IdleCapture, IdleHandoff } from "./idle-handoff"
import { createCalendarChecks } from "./calendar-checks"
import { beforeArming, confirmsCreation, contradictedReadback, goalReadback, matchesArming, matchesDispatch, observedPassID, type GoalArming } from "./goal-observation"
import { hubSlot } from "./runtime-hub"
import { MissionStoreError, openingDispatches, requireRevision, type MissionStoreV3 } from "./store"
import { MISSION_MAX_NODES, MISSION_MAX_REPORTS, isTerminalMissionStatus, passID, type MissionDocV3 } from "./schema"

function createKeyedLock() {
  const queues = new Map<string, Promise<void>>()
  async function run<T>(key: string | string[], task: (queued: boolean) => Promise<T>): Promise<T> {
    const keys = typeof key === "string" ? [key] : key
    // A busy parent may be awaiting a child report. Never hold the child's
    // place in the queue while waiting for the rest of the subtree.
    while (keys.length > 1 && keys.some(k => queues.has(k))) {
      await Promise.all(keys.map(k => queues.get(k)))
    }
    const previous = queues.get(keys[0]!)
    let release!: () => void
    const gate = new Promise<void>(resolve => { release = resolve })
    for (const k of keys) queues.set(k, gate)
    await previous
    try {
      return await task(!!previous)
    } finally {
      release()
      for (const k of keys) if (queues.get(k) === gate) queues.delete(k)
    }
  }
  return Object.assign(run, { busy: (key: string) => queues.has(key) })
}

type TreeControl = "graceful" | "interrupt" | "stop" | "resume"
export type TreeReplay = ReadonlyMap<string, string>
type DeferredReport = (replay: TreeReplay) => Promise<unknown>
type GoalControl = "arm" | "resume" | "pause" | "clear" | "interrupt"
type Check = "goal" | "activity" | "clear"
export type OpeningIdle = {
  at: number; observed: number; owned: boolean
  // A joined finish may reach confirmation before its first session check.
  start?: number | "unavailable"
  adopt: () => void
  discard: (accepted?: boolean) => void
  record: (pausedWait?: number) => Promise<boolean>
  pausedWait?: number; owner?: DeliveryOwner
  replay: (confirmed: MissionDocV3, fromConfirmed: boolean) => Promise<void>
  takeOver: (pausedWait?: number) => boolean | void
}
type IdleOrder = { users: number; latest: number; checking: Map<Promise<void>, number> }
type OpeningProof = { created?: number }
export type OpeningRead = {
  result?: Promise<OpeningProof | "unavailable" | undefined>
  proof?: OpeningProof
  revision?: number
  openingSince?: number
  waitSince?: number
  restoring?: boolean
  checks?: number
  drained?: () => void
  idle?: OpeningIdle
  verifying?: OpeningIdle
  confirmed?: MissionDocV3
  unproved?: OpeningIdle
  recorded?: boolean
  abandoned?: boolean
  retainIdle?: (idle: OpeningIdle) => void
}
type CoordinatorObservation = {
  // Shared only by observations of the same activation. An overlapping idle
  // can outlive the write that removes the native ID from the document.
  binding: { goalID?: string; activation?: Goal.State; event?: Goal.State; cleared?: boolean; directClear?: boolean }
  change?: string
  idle: boolean
}
type CoordinatorSignal = CoordinatorObservation & {
  reading?: Check
  retried?: Set<`${Check}:${"goal" | "idle"}`>
  settle: (signal: CoordinatorObservation, command: GoalControl | undefined, current: (check?: Check) => boolean, dispatch?: GoalArming) => Promise<void>
}
type Control = {
  action: TreeControl | "goal"
  terminal: boolean
  sessionID?: string
  // Reloaded Locations can still share this reservation with a tail-based reader.
  runID?: string
  coordinatorRunID?: string
  command?: GoalControl
  arming?: GoalArming
  creation?: Goal.State
  revokedReadback?: string
  finished: Promise<void>
  reports: Array<() => Promise<unknown>>
  closing?: boolean
  childRevision?: number
  pendingReports: () => boolean
  drainReports: () => Promise<void>
  signals: Map<string, CoordinatorSignal>
  limit: number
  replay: Map<string, string>
}

export type InstructionResult = void | "unavailable" | "unconfirmed" | "waiting" | { delivered: MissionDocV3 }
type InstructionReader = {
  read: (attempt: number) => Promise<InstructionResult>
  takeOver: (delivered: MissionDocV3) => boolean
}
type InstructionRetry = {
  key: string
  timer?: ReturnType<typeof setTimeout>
  deadline: number
  readers: Map<AbortSignal | undefined, InstructionReader>
  attempt: number
  project: string
  mission: string
  delay: number
  finish?: () => void
}

// A Location can load its own copy of this module. The queues and their
// reentrant reservations must have the same lifetime and visibility.
function createLocks() {
  return {
    scheduleTickLock: createKeyedLock(), missionLifecycleLock: createKeyedLock(), treeLock: createKeyedLock(),
    instructionLock: createKeyedLock(),
    instructionRetries: new Map<string, InstructionRetry>(),
    instructionConfirming: new Map<string, Promise<unknown>>(),
    calendarChecks: createCalendarChecks(),
    deleting: new Set<string>(), controls: new Map<string, Control>(),
    activeShellRuns: new Map<string, string>(),
    pendingPrompts: new Map<string, Set<AbortController & { hold?: (until: Promise<void>) => void }>>(),
    idleReads: new Map<string, { renewed: boolean; onIdle?: (owned: boolean, at: number, replay: (handoff?: IdleHandoff) => void, capture?: IdleCapture) => boolean | "stale" | void }>(),
    openingReads: new Map<string, OpeningRead>(),
    idleOrders: new Map<string, IdleOrder>(),
    observation: 0,
    childInterrupts: new Set<{ projectToken: string; sessionID: string; created: number }>(),
  }
}
const locks = hubSlot("locks.lifecycle", createLocks)
const { scheduleTickLock, missionLifecycleLock, treeLock, deleting, controls } = locks
export const { activeShellRuns, pendingPrompts, idleReads } = locks
export const openingReads = locks.openingReads ??= new Map()
const idleOrders = locks.idleOrders ??= new Map()
const instructionLock = locks.instructionLock ??= createKeyedLock()
export const instructionRetries = locks.instructionRetries ??= new Map()
const instructionConfirming = locks.instructionConfirming ??= new Map()
export const calendarCheck = locks.calendarChecks ??= createCalendarChecks()

export function nextObservation() {
  return (locks.observation = (locks.observation ?? 0) + 1)
}

type Instruction = NonNullable<MissionDocV3["pendingInstruction"]>
export function openingReadKey(projectToken: string, id: string, saved: Instruction) {
  return JSON.stringify([projectToken, id, saved.sessionID, saved.runID, saved.messageID])
}

export function releaseOpeningRead(
  key: string, read: OpeningRead, aborted = false, retain?: (idle: OpeningIdle) => void,
) {
  if (read.restoring || read.result || read.checks || read.verifying || openingReads.get(key) !== read) return false
  openingReads.delete(key)
  const { confirmed, idle, unproved, abandoned, retainIdle } = read
  read.idle = read.unproved = read.retainIdle = undefined
  read.abandoned = false
  unproved?.discard(false)
  if (!idle) return false
  if (confirmed) { void idle.replay(confirmed, true).catch(() => undefined); idle.discard(false); return false }
  if (!aborted && !abandoned) { (retain ?? retainIdle)?.(idle); idle.discard(false); return false }
  const taken = idle.takeOver(idle.pausedWait)
  idle.discard(false)
  if (taken === false) (retain ?? retainIdle)?.(idle)
  return taken !== false
}

// Keep the newest valid observation only while checks or their detached
// replays overlap. A rejected newer sample leaves the earlier one eligible.
export function observeIdle(key: string, observed: number) {
  const order = idleOrders.get(key) ?? { users: 0, latest: -Infinity, checking: new Map<Promise<void>, number>() }
  if (!order.users++) idleOrders.set(key, order)
  let accepted = false
  const current = () => observed >= order.latest
  const later = () => [...order.checking].filter(([, at]) => at > observed).map(([done]) => done)
  const accept = () => {
    accepted = true
    order.latest = Math.max(order.latest, observed)
  }
  return {
    current, later, accept,
    accepted: () => accepted,
    retain() { order.users++ },
    release() {
      if (!--order.users && idleOrders.get(key) === order) idleOrders.delete(key)
    },
    beginCheck() {
      let resolve!: () => void
      let done = false
      const promise = new Promise<void>(r => { resolve = r })
      order.checking.set(promise, observed)
      return (valid: boolean) => {
        if (done) return
        done = true
        if (valid) accept()
        order.checking.delete(promise)
        resolve()
      }
    },
  }
}

export type IdleOrderHandle = ReturnType<typeof observeIdle>

function allReadersAborted(pending?: InstructionRetry) {
  return !!pending && pending.readers.size > 0 && [...pending.readers.keys()].every(owner => Boolean(owner?.aborted))
}

function finishInstruction(messageID: string, key: string, abandoned = false) {
  const pending = instructionRetries.get(messageID)
  clearTimeout(pending?.timer)
  instructionRetries.delete(messageID)
  const read = openingReads.get(key)
  const dispatch = openingDispatches.get(messageID)
  openingDispatches.delete(messageID)
  if (read) {
    read.restoring = false
    if (abandoned) read.abandoned = true
    // An in-flight reader still holds the document from before requeue.
    read.openingSince = dispatch?.created ?? dispatch?.at ?? read.openingSince
    releaseOpeningRead(key, read, abandoned)
  }
  pending?.finish?.()
}

// The receipt is already gone. Transfer only the committed pass's wakes.
function handOffDelivery(pending: InstructionRetry, delivered: MissionDocV3) {
  for (const [owner, reader] of pending.readers) {
    if (!owner?.aborted && reader.takeOver(delivered)) return
  }
}

/** The receipt owns the deadline, read budget and participating Locations.
 * Select the reader under the message lock, including after a renewal. */
function scheduleInstruction(messageID: string, pending: InstructionRetry, result: "unavailable" | "unconfirmed") {
  if (result === "unavailable") pending.attempt++
  // The next calendar tick must see the outcome of a startup refusal.
  // Hold the tick queue, never the message lock, during publication.
  if (!pending.finish && openingDispatches.get(messageID)?.refused) {
    const done = new Promise<void>(resolve => { pending.finish = resolve })
    void withScheduleTickLock(pending.project, pending.mission, () => done)
  }
  clearTimeout(pending.timer)
  pending.deadline = Date.now() + pending.delay
  const timer = setTimeout(() => {
    instructionConfirming.delete(messageID)
    void instructionLock(messageID, async () => {
      if (instructionRetries.get(messageID)?.timer !== timer) return
      let handled = false
      try {
        for (const [owner, reader] of pending.readers) {
          if (owner?.aborted) continue
          const outcome = await reader.read(pending.attempt)
          if (typeof outcome === "object") { handled = true; return handOffDelivery(pending, outcome.delivered) }
          // A retry can itself dispatch. Its publication window belongs to
          // the message even if the sender unloaded during the first read.
          if (outcome === "unconfirmed") return scheduleInstruction(messageID, pending, outcome)
          if (owner?.aborted) continue
          handled = true
          if (outcome === "unavailable") scheduleInstruction(messageID, pending, outcome)
          return
        }
      } finally {
        if (pending.timer === timer) finishInstruction(messageID, pending.key, !handled && allReadersAborted(pending))
      }
    }).catch(() => undefined)
  }, pending.delay)
  timer.unref?.()
  pending.timer = timer
}

/** A move and Resume can release the same message through different Locations.
 * The first send can await Resume, so let an overlapping check drain later. */
export async function withInstructionLock(
  projectToken: string, id: string, saved: Instruction,
  restore: (deadline?: number, attempt?: number) => Promise<InstructionResult>,
  retry?: Pick<InstructionRetry, "delay" | "project" | "mission"> & InstructionReader & { signal?: AbortSignal; confirm?: boolean },
  revision?: number,
) {
  const { messageID } = saved
  const key = openingReadKey(projectToken, id, saved)
  // Resume can wait for a chain of confirmations, never for a queued dispatch:
  // the dispatch may itself need the tree reservation held by Resume.
  while (!retry && instructionConfirming.has(messageID)) await instructionConfirming.get(messageID)
  const busy = instructionLock.busy(messageID)
  if (busy && !retry) return
  // A reader arriving while another Location is reading must be eligible
  // to take over if that Location unloads before the read completes.
  const join = (pending?: InstructionRetry) => {
    if (pending && retry && pending.project === retry.project && pending.mission === retry.mission
      && !retry.signal?.aborted && !pending.readers.has(retry.signal)) pending.readers.set(retry.signal, retry)
  }
  if (busy) join(instructionRetries.get(messageID))
  const checked = instructionLock(messageID, async () => {
    if (retry?.signal?.aborted) return
    let pending = instructionRetries.get(messageID)
    const deadline = openingDispatches.has(messageID) ? pending?.deadline : undefined
    // A competing reader owns no cleanup until its check completes. A
    // rejected read leaves the existing timer and its readers in charge.
    let keep = !!pending && !!retry
    if (!pending && retry) {
      pending = { readers: new Map(), attempt: 0, deadline: 0,
        key, project: retry.project, mission: retry.mission, delay: retry.delay }
      instructionRetries.set(messageID, pending)
    }
    join(pending)
    // Keep an unverified idle across this receipt's bounded retries, but
    // release each context read so the next attempt gets fresh evidence.
    const read: OpeningRead = openingReads.get(key) ?? {}
    read.restoring = true
    read.abandoned = false
    if (revision !== undefined) read.revision = Math.max(read.revision ?? 0, revision)
    openingReads.set(key, read)
    let handled = false
    try {
      const result = await restore(deadline, pending?.attempt)
      if (!retry || !pending) { handled = true; return }
      if (typeof result === "object") { handled = true; keep = false; return handOffDelivery(pending, result.delivered) }
      if (keep && result !== "unconfirmed" && (result === "waiting" || retry.signal?.aborted)) return
      if (result !== "unavailable" && result !== "unconfirmed") { handled = !retry.signal?.aborted; keep = false; return }
      scheduleInstruction(messageID, pending, result)
      keep = true
    } finally {
      if (!keep) finishInstruction(messageID, key, !handled && Boolean(retry?.signal?.aborted))
    }
  })
  if (retry?.confirm && (!busy || instructionConfirming.has(messageID))) {
    const tracked = checked.catch(() => undefined)
    instructionConfirming.set(messageID, tracked)
    void tracked.then(() => {
      if (instructionConfirming.get(messageID) === tracked) instructionConfirming.delete(messageID)
    })
  } else instructionConfirming.delete(messageID)
  if (!busy) return checked
  void checked.catch(() => undefined)
}

// An interrupt must revoke a wake before its durable write can take the same lifecycle lock.
export const childInterrupts = locks.childInterrupts ??= new Set()

export function childWaitChanged(projectToken: string, doc: MissionDocV3) {
  const control = controls.get(`${projectToken}:${doc.id}`)
  if (control) control.childRevision = Math.max(control.childRevision ?? 0, doc.revision)
}

export function childWakeCheck(projectToken: string, doc: MissionDocV3) {
  const wait = doc.goal?.childWait
  if (!wait || wait.interrupted) return "interrupted"
  for (const event of childInterrupts) {
    if (event.projectToken === projectToken && event.sessionID === wait.sessionID
      && event.created >= (wait.pausedAt ?? wait.pauseWindow?.from ?? 0)) return "interrupted"
  }
  const control = controls.get(`${projectToken}:${doc.id}`)
  return !doc.goal?.childResult && (control?.childRevision ?? 0) > doc.revision ? "changed" : "current"
}

export function lifecycleBusy(projectToken: string, id: string) {
  return missionLifecycleLock.busy(`${projectToken}:${id}`)
}

export function isPausing(projectToken: string, id: string) {
  const control = controls.get(`${projectToken}:${id}`)
  return !!control && control.action !== "goal"
}

/** A native call can await the report itself. Save it now and defer only its effects. */
export function deferForTree(projectToken: string, id: string, settle: DeferredReport, kind?: "task" | "final") {
  const control = controls.get(`${projectToken}:${id}`)
  if (!control || control.terminal) return false
  // Pause checks remaining workers after goal control, so their results must be visible immediately.
  if (kind === "task" && (control.action === "graceful" || control.action === "interrupt")) return false
  if (control.reports.length >= control.limit) throw new MissionStoreError("conflict", "Mission report queue full")
  if (kind === "final") control.closing = true
  control.reports.push(() => settle(control.replay))
  return true
}

/** A native read may await the event that disproves its cleanup authority.
 * Fence the command immediately and persist the revocation during replay. */
export function revokeDuringControl(projectToken: string, id: string, goalID: string, persist: () => Promise<void>) {
  const control = controls.get(`${projectToken}:${id}`)
  if (!control || control.revokedReadback) return
  control.revokedReadback = goalID
  control.reports.push(persist)
}

export function readbackRevoked(projectToken: string, id: string, goalID: string) {
  return controls.get(`${projectToken}:${id}`)?.revokedReadback === goalID
}

export function pendingResume(projectToken: string, id: string) {
  const control = controls.get(`${projectToken}:${id}`)
  return control?.action === "resume" ? control.finished : undefined
}

export function holdOpeningBriefs(projectToken: string, id: string) {
  const key = `${projectToken}:${id}`
  const control = controls.get(key)
  if (control?.action !== "interrupt" && control?.action !== "graceful") return
  for (const prompt of pendingPrompts.get(key) ?? []) prompt.hold?.(control.finished)
}

/** Before an implicit decision, apply the reports accepted during its reads.
 * The owner retains the reservation; nested observations stay in the signal queue. */
export function replayPendingReports(store: MissionStoreV3, mission: MissionDocV3, before?: "wake") {
  const control = controls.get(`${store.projectToken}:${mission.id}`)
  if (!control?.pendingReports()) return
  // Sibling results share the current wake. Only a final report can revoke
  // it; replaying another child's notice first would steal its acknowledgement.
  if (before === "wake" ? !control.closing : control.action !== "goal") return
  return replay(control)

  async function replay({ drainReports, pendingReports }: Control) {
    let latest: MissionDocV3
    do {
      await drainReports()
      latest = requireRevision(mission.id, await store.get(mission.id, true))
    } while (pendingReports())
    const samePass = latest.status === "running" && latest.sessionID === mission.sessionID
      && passID(latest) === passID(mission)
    return { latest, samePass }
  }
}

// A native command may await its own idle hook. Reconcile from live state
// after explicit reports, coalescing repeated notifications for each pass.
export function deferCoordinatorSignal(
  projectToken: string, doc: MissionDocV3, goal: Goal.State | null | undefined, settle: CoordinatorSignal["settle"],
  source: "event" | "readback" = "event",
) {
  const control = controls.get(`${projectToken}:${doc.id}`)
  if (!control || control.sessionID !== doc.sessionID) return
  if (control.coordinatorRunID === undefined
    ? control.runID !== doc.runs.at(-1)?.id && control.runID !== observedPassID(doc)
    : control.coordinatorRunID !== observedPassID(doc)) return
  const dispatch = control.arming
  const proof = control.creation
  // The first subscriber may have pinned a replacement before the receipt
  // is stored. Compare the earlier creation before filtering by pinned ID.
  if (source === "event" && goal) {
    const observed = dispatch?.readback ? dispatch : proof && { goalID: proof.id, readback: goalReadback(doc, proof) }
    const conflict = observed && contradictedReadback(doc, goal, observed)
    if (conflict) {
      control.revokedReadback = conflict
      return
    }
  }
  // Report replay can outlive the arming write within this reservation.
  const confirms = source === "event" && goal && confirmsCreation(doc, goal)
    && (!dispatch?.armingObjective || matchesDispatch(goal, dispatch))
  if (control.terminal && !(control.command === "clear" && goal === null) && !confirms) return
  const pending = control.signals.get(doc.id)
  // Filter before merging: an obsolete activation must not consume a newer idle.
  const saved = !dispatch || (doc.goal?.dispatchedAt === dispatch.armingAt
    && doc.goal?.goalID !== dispatch.armingPreviousID) ? doc.goal : undefined
  // Keep the first command-time event independently of the newest idle fence.
  if (goal) {
    if (!confirms && (dispatch ? !matchesArming(goal, dispatch) : beforeArming(doc, goal))) return
    if (saved?.goalID && goal.id !== saved.goalID) return
    if (confirms) control.creation ??= goal
    // Another subscriber can see progress first. Pin the command identity
    // before filtering older events, without lowering the activation time.
    if (dispatch?.armingObjective && !dispatch.armingID && (dispatch.armingUntil === undefined || matchesDispatch(goal, dispatch))) {
      dispatch.armingID = goal.id
      dispatch.readback = goalReadback(doc, goal, dispatch)
    }
    // A newer passive sample cannot supersede the original activation proof.
    const activatedAt = Math.max(saved?.activatedAt ?? -1, pending?.binding.activation?.updatedAt ?? -1)
    if (goal.updatedAt < activatedAt || (goal.status === "active" && goal.updatedAt === activatedAt)) {
      if (proof || !confirms) return
      if (pending) {
        control.signals.set(doc.id, { ...pending, binding: { ...pending.binding, event: goal } })
        return
      }
    }
  }
  // Neither idle nor clear identifies the goal. Preserve the observed
  // activation through both events, even before the arming write lands.
  const goalID = goal?.id ?? pending?.binding.goalID ?? saved?.goalID
  const activation = goal?.status === "active" ? goal : undefined
  // Readbacks advance the idle fence but cannot manufacture an activation event.
  const event = source === "event" ? activation : pending?.binding.event?.id === goalID ? pending?.binding.event : undefined
  const signal: CoordinatorSignal = {
    binding: { goalID, activation, event: control.creation ?? event },
    idle: goal === undefined, change: goal === undefined ? undefined : goal?.status ?? "cleared",
    settle,
  }
  if (!signal.binding.activation && pending && (pending.binding.goalID === goalID || !pending.binding.goalID)) {
    if (pending.binding.goalID === goalID) signal.binding = pending.binding
    signal.idle ||= pending.idle
    signal.change ??= pending.change
    if (pending.binding === signal.binding && pending.idle === signal.idle && pending.change === signal.change) {
      // Repeated goal and idle hooks invalidate different facts. A duplicate
      // completion must leave room for an idle overtaking the next busy read.
      if (!pending.reading) return
      const cause = `${pending.reading}:${goal === undefined ? "idle" : "goal"}` as const
      if (pending.retried?.has(cause)) return
      signal.retried = new Set(pending.retried).add(cause)
    }
  }
  control.signals.set(doc.id, signal)
}

/** A command readback is also an activation observation. Merge it before
 * publishing the snapshot so only idle hooks following that activation survive. */
export function confirmGoalActivation(projectToken: string, doc: MissionDocV3, active: Goal.State) {
  const pending = controls.get(`${projectToken}:${doc.id}`)?.signals.get(doc.id)
  if (pending && (pending.idle || pending.change)) deferCoordinatorSignal(projectToken, doc, active, pending.settle, "readback")
}

/** An activation delivered during the command can outlive the native goal.
 * The reservation has already checked its session, pass and arming identity. */
export function commandActivation(projectToken: string, id: string) {
  return controls.get(`${projectToken}:${id}`)?.signals.get(id)?.binding.activation
}

export function markGoalControl(projectToken: string, id: string, command: GoalControl, proof?: GoalArming) {
  const control = controls.get(`${projectToken}:${id}`)
  if (!control) return
  control.command = command
  // A queued resume has not run yet. Idle evidence before dispatch belongs
  // to the paused execution, even if the native goal keeps the same ID.
  if (command === "resume" || command === "arm") {
    control.arming = proof
    const pending = control.signals.get(id)
    if (command === "arm") control.creation = undefined
    // Resume starts a new execution, not a new goal. Retain only the
    // authenticated creation event, never the preflight idle or activation.
    if (pending && control.creation) {
      control.signals.set(id, { binding: { event: control.creation }, idle: false, settle: pending.settle })
    } else control.signals.delete(id)
  }
  if (command === "clear" && proof?.goalID) control.replay.set(id, proof.goalID)
}

export function assertNotPausing(projectToken: string, id: string) {
  if (isPausing(projectToken, id)) throw new MissionStoreError("conflict", `Mission ${id} control in progress`)
}

export function assertControlReady(projectToken: string, id: string) {
  const control = controls.get(`${projectToken}:${id}`)
  if (control && control.action !== "graceful") throw new MissionStoreError("conflict", `Mission ${id} control in progress`)
}

export function assertNoPendingStop(doc: MissionDocV3) {
  if (doc.pendingStopSessionIDs) throw new MissionStoreError("conflict", `Mission ${doc.id} has an unfinished stop`)
}

export function assertAvailable(projectToken: string, id: string) {
  if (deleting.has(`${projectToken}:${id}`)) throw new MissionStoreError("conflict", `Mission ${id} is being deleted`)
}

/** Serialize only the storage portion of an attachment or move with selection of a subtree to delete. */
export function withMissionTreeChange<T>(
  store: MissionStoreV3, id: string, parentID: string | null | undefined, task: () => Promise<T>,
): Promise<T> {
  const { projectToken } = store
  return treeLock(projectToken, async () => {
    assertAvailable(projectToken, id)
    assertNotPausing(projectToken, id)
    if (parentID) {
      assertAvailable(projectToken, parentID)
      assertNotPausing(projectToken, parentID)
      const parent = await store.get(parentID)
      if (parent) assertNoPendingStop(parent)
    }
    return task()
  })
}

/** Reserve the entire subtree after its earlier transitions drain. */
export async function withMissionTreeControl(
  store: MissionStoreV3, id: string, expectedRevision: number | undefined, action: TreeControl,
  control: (tree: MissionDocV3[]) => Promise<void>,
) {
  const { projectToken } = store
  const ids = [id, ...(await store.descendantsOf(id)).map(d => d.id)].sort()
  const keys = ids.map(mid => `${projectToken}:${mid}`)
  for (const mid of ids) assertNotPausing(projectToken, mid)
  const { mission, affectedIDs } = await withReservation(store, id, action, keys, reserve => missionLifecycleLock(keys, () =>
    treeLock(projectToken, async () => {
      const tree = await store.controlTree(id, expectedRevision)
      if (tree.length !== ids.length || tree.map(d => d.id).sort().some((mid, i) => mid !== ids[i])) {
        throw new MissionStoreError("conflict", `Mission ${id} tree changed during control`)
      }
      for (const mid of ids) {
        assertAvailable(projectToken, mid)
        assertNotPausing(projectToken, mid)
      }
      if (action !== "stop") tree.forEach(assertNoPendingStop)
      if (action === "stop") await store.reserveControl(id, expectedRevision, () => reserve(tree))
      else reserve(tree)
      return tree
    })), control)
  return { mission, affectedIDs }
}

/** The lifecycle lock stays held through the command and its receipt. Only
 * reentrant hooks and reports bypass it, using the same replay as tree control. */
export async function withGoalControl<T>(store: MissionStoreV3, doc: MissionDocV3, command: () => Promise<T>) {
  const key = `${store.projectToken}:${doc.id}`
  if (controls.has(key)) return { result: await command(), mission: undefined }
  return withReservation(store, doc.id, "goal", [key], async reserve => {
    reserve([doc])
    return [doc]
  }, command)
}

async function withReservation<T>(
  store: MissionStoreV3, id: string, action: Control["action"], keys: string[],
  acquire: (reserve: (tree: MissionDocV3[]) => void) => Promise<MissionDocV3[]>,
  control: (tree: MissionDocV3[]) => Promise<T>,
) {
  const { projectToken } = store
  const reports: Array<() => Promise<unknown>> = []
  const signals = new Map<string, CoordinatorSignal>()
  // Allow a full plan and report window per Mission, including the write barriers.
  const limit = 2 * (MISSION_MAX_NODES + MISSION_MAX_REPORTS) * keys.length
  const replay = new Map<string, string>()
  let release!: () => void
  const finished = new Promise<void>(resolve => { release = resolve })
  let head = 0
  const pendingReports = () => head < reports.length
  const drainReports = async () => {
    while (pendingReports()) await reports[head++]!()
  }
  const docs = await acquire(tree => {
    for (const doc of tree) {
      controls.set(`${projectToken}:${doc.id}`, {
        action, terminal: isTerminalMissionStatus(doc.status), sessionID: doc.sessionID,
        runID: doc.runs.at(-1)?.id, coordinatorRunID: observedPassID(doc),
        finished, reports, signals, replay, limit, pendingReports, drainReports,
      })
    }
  })
  let reconciled = 0
  const pending = () => pendingReports() || signals.size > 0
  const drain = async (recovering = false) => {
    while (pending()) {
      try {
        if (pendingReports()) await drainReports()
        else {
          const [mid, signal] = signals.entries().next().value!
          // A native read or a storage write can itself deliver a newer observation.
          const current = (check?: Check) => {
            if (check) signal.reading = check
            return signals.get(mid) === signal && !pendingReports()
          }
          if (++reconciled > limit) {
            signals.clear()
            throw new MissionStoreError("conflict", "Mission notification limit exceeded")
          }
          signal.reading = "goal"
          const owner = controls.get(`${projectToken}:${mid}`)
          try { await signal.settle(signal, owner?.command, current, owner?.arming) }
          finally {
            signal.reading = undefined
            if (current()) signals.delete(mid)
          }
        }
      } catch (error) {
        if (!recovering) throw error
      }
    }
  }
  try {
    const result = await control(docs)
    let mission: MissionDocV3 | undefined
    if (action !== "goal" || pending()) {
      do {
        // Reentrant reports can arrive during delivery or even the final read.
        await drain()
        mission = await store.get(id)
      } while (pending())
    }
    return { result, affectedIDs: docs.map(doc => doc.id), mission }
  } catch (error) {
    await drain(true)
    throw error
  } finally {
    for (const key of keys) controls.delete(key)
    release()
  }
}

/** Reserve the exact subtree, then drain prior transitions without holding a lock during native cleanup. */
export async function withMissionDeletion<T>(
  store: MissionStoreV3, id: string, expectedRevision: number | undefined,
  remove: (tree: MissionDocV3[], all: MissionDocV3[]) => Promise<T>,
): Promise<T> {
  const { projectToken } = store
  const { tree, all } = await withMissionLifecycleLock(projectToken, id, () => treeLock(projectToken, async () => {
    const all = await store.list()
    const root = requireRevision(id, all.find(d => d.id === id), expectedRevision)
    const tree = [root, ...await store.descendantsOf(id, all)]
    for (const doc of tree) {
      assertAvailable(projectToken, doc.id)
      assertControlReady(projectToken, doc.id)
    }
    for (const doc of tree) deleting.add(`${projectToken}:${doc.id}`)
    return { tree, all }
  }))
  try {
    await Promise.all(tree.slice(1).map(async doc => {
      const key = `${projectToken}:${doc.id}`
      await missionLifecycleLock(key, async () => {})
      await controls.get(key)?.finished
    }))
    return await store.withDeletionFence(tree.map(doc => doc.id), expectedRevision, () => remove(tree, all))
  } finally {
    for (const doc of tree) deleting.delete(`${projectToken}:${doc.id}`)
  }
}

/**
 * Outer per-Mission lock for overlapping schedule ticks (spans slow condition evaluation and shell
 * execution). Never acquire this inside `withMissionLifecycleLock`.
 */
export function withScheduleTickLock<T>(
  projectToken: string,
  missionID: string,
  task: (queued: boolean) => Promise<T>,
): Promise<T> {
  return scheduleTickLock(`${projectToken}:${missionID}`, task)
}

// Plugin instances in this process can reconcile the same native inventory.
// Retain a generation only while a tick or a removal is in flight.
type Cadence = { users: number; removals: number; generation: number }
const cadences = hubSlot("locks.cadences", () => new Map<string, Cadence>())

export async function withScheduleActivity<T>(
  projectToken: string, missionID: string, scheduleID: string, action: "tick" | "remove",
  task: (current: () => boolean) => Promise<T>,
): Promise<T> {
  const key = JSON.stringify([projectToken, missionID, scheduleID])
  const state = cadences.get(key) ?? { users: 0, removals: 0, generation: 0 }
  if (!state.users++) cadences.set(key, state)
  const generation = state.removals ? undefined : state.generation
  if (action === "remove") {
    state.removals++
    state.generation++
  }
  try { return await task(() => generation === state.generation) }
  finally {
    if (action === "remove") state.removals--
    if (!--state.users) cadences.delete(key)
  }
}

/**
 * Inner fast per-Mission lock for lifecycle, automation, and goal state transitions across
 * creation, updates, control actions, final reports, idle checks, goal changes, startup
 * reconciliation, and the transition step of schedule ticks.
 *
 * Order: schedule tick -> lifecycle -> tree change -> store.
 */
export async function withMissionLifecycleLock<T>(
  projectToken: string,
  missionID: string,
  task: () => Promise<T>,
  mode?: "after-control" | { duringControl: () => Promise<T>; replay?: TreeReplay },
): Promise<T> {
  const key = `${projectToken}:${missionID}`
  const reservedAction = () => {
    const control = controls.get(key)
    if (typeof mode !== "object" || !control) return
    // Only the effect being drained for this tree owns its reservation.
    return mode.replay === control.replay ? task : mode.duringControl
  }
  // Reentrant hooks bypass detached results waiting for this reservation.
  const immediate = reservedAction()
  if (immediate) return immediate()
  if (mode !== "after-control") assertNotPausing(projectToken, missionID)
  return missionLifecycleLock(key, async () => {
    assertAvailable(projectToken, missionID)
    const reserved = reservedAction()
    if (reserved) return reserved()
    if (mode === "after-control" && controls.has(key)) {
      await controls.get(key)?.finished
      assertAvailable(projectToken, missionID)
    }
    assertNotPausing(projectToken, missionID)
    return task()
  })
}
