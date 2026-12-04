import type { OpenCodeEvent, SessionMessageInfo } from "@opencode/client"
import { createData, type Data } from "@opencode/client/solid"
import { batch, createRoot, createSignal } from "solid-js"
import { getRootClient } from "./opencode-client"
import { seedSessionMessagesV2 } from "./message-v2/bridge"
import { normalizeSessionMessage } from "./message-v2/normalizers"
import { MESSAGE_WINDOW_PAGE_SIZE } from "./message-v2/message-window"
import { messageStoreBus } from "./message-v2/bus"
import { sseManager } from "../lib/sse-manager"
import { backendEvents } from "../lib/server-events"
import { captureBackendOperation } from "../lib/backend-operation"
import { sessions, withSession } from "./session-state"
import { idleReadAdmissionEpoch } from "./session-generation-recovery"
import { getLogger } from "../lib/logger"
import { isExecutionTerminalEvent } from "../lib/native-execution-events"
import { createCompactionDeltaBuffer } from "./compaction-delta-buffer"
import {
  boundedTranscript, eventAffectsMessages, eventMayAppendMessage, eventSessionId, invalidatesFetchedPage,
  MAX_TRANSCRIPT_MESSAGES,
} from "./opencode-data-events"
import { mergePageWithSnapshot, snapshotRows, type OpenCodeRowSnapshot } from "./opencode-data-read-merge"
import { createReconnect, type ReconnectCapture } from "./opencode-reconnect"
import { hasTranscriptProjectionGates, isTranscriptWatched, publishResyncedTranscriptPage, scheduleTranscriptProjection } from "./opencode-projection-frame"
import { cancelTranscriptProjections, flushTranscriptProjections } from "./opencode-projection-frame"
import {
  divergenceFor, isDiverged, MAX_DIVERGENCE_REPAIRS, owedFragments, settleHeldTargets, type TranscriptDivergence,
} from "./opencode-data-divergence"
import { fitLiveEvent, recordPageFragments, type PageFragments } from "./opencode-data-fragments"

const log = getLogger("session")

type DataEntry = {
  operation: ReturnType<typeof captureBackendOperation>
  data: Data
  emit: (event: OpenCodeEvent) => void
  /** Rows installed from an authoritative page are `fetched` before the read merge. */
  syncMessages: (sessionId: string, messages: SessionMessageInfo[], isCurrent: () => boolean, fetched?: SessionMessageInfo[]) => Promise<boolean>
  pageFragments: (sessionId: string) => PageFragments | undefined
  syncAuthoritative: (sessionId: string, isCurrent: () => boolean) => Promise<boolean>
  dispose: () => void
}

type QueuedTranscriptEvent = {
  event: OpenCodeEvent
  onApplied?: (data: Data) => void
  publication?: TranscriptPublication
}

type TranscriptPublication = (input: {
  instanceId: string
  sessionId: string
  data: Data
  events: readonly OpenCodeEvent[]
}) => void

// Opt-in publications observe a reduced chunk, not individual event states.
// Legacy onDeferred callbacks remain per-event ordering barriers.
export type OpenCodeDataEventAdmission = {
  deferred: boolean
  publication?: TranscriptPublication
}

type TranscriptEntry = {
  /** Replaced only through replaceTranscriptEntry, which bumps entryRevision. */
  entry: DataEntry
  /** Tracked by reactive readers of `entry` (the inbox), which a replacement must rebind. */
  entryRevision: ReturnType<typeof createSignal<number>>
  directory: string
  generation: number
  rotating: boolean
  rotationGeneration: number
  /** Content deltas admitted but not yet reduced into `entry`; reduced in
   * admission order by the frame lane or the next read/projection barrier. */
  contentBatch: OpenCodeEvent[]
  needsAuthoritativeResync: boolean
  /** Reconnect reconciliation: live events keep admitting while one quiet
   * snapshot replaces the seeded page; events are never dropped for it. */
  reconnectResync: boolean
  preserveNativePageOnResync: boolean
  resyncing: boolean
  resyncGeneration: number
  freshEntry?: DataEntry
  retryCount: number
  retryTimer?: ReturnType<typeof setTimeout>
  retireWhenDrained: boolean
  /** Admitted `session.execution.started` events; a settlement's publication
   * fence is a newer execution, not same-round activity. */
  executionEpoch: number
  /** A settlement-style reconciliation read in flight, scoped to the reducer
   * entry that started it: replacing the entry abandons the read and its
   * flag, and the abandoned completion can neither clear a successor's flag
   * nor publish against it. */
  settlementReadPending: boolean
  settlementReadEntry?: DataEntry
  /** The SDK reconciliation promise publication currently follows: a demand
   * arriving mid-read may invalidate the message key and chain a trailing
   * read, and the newest read's completion owns the publication. */
  settlementReadPromise?: Promise<unknown>
  /** The publishing chain the recorded read armed; callers holding obligations
   * on the read settle with it (the SDK promise settles one hop earlier). */
  settlementReadChain?: Promise<unknown>
  /** The execution epoch the followed read owes a publication for; a newer
   * settlement arriving mid-read upgrades it, so sharing the fetch never
   * drops the newest publication demand. */
  settlementReadEpoch: number
  queue: QueuedTranscriptEvent[]
  /** Inbox-delivery repairs (authoritative reads a relocating delivery owes)
   * that started and not settled: a retirement barrier. */
  deliveryRepairPending: number
  /** A repair demand reconnect carried across its reset; seeding owes it a new
   * read instead of trailing behind the quiet reconciliation. */
  deliveryRepairOwed: boolean
  /** Live events that targeted rows this reducer lacks (a missed start). */
  divergence?: TranscriptDivergence
  onResynced?: (data: Data) => void
}

export type { TranscriptEntry }

// ponytail: overflow collapses all native deltas; one quiet, revision-stable fresh snapshot becomes authority.
const MAX_TRANSCRIPT_EVENT_QUEUE = 4096
const MAX_ROTATION_RESERVE = 64
const TRANSCRIPT_REPLAY_BUDGET_MS = 8
const MAX_TRANSCRIPT_REPLAY_CHUNK = 64
const TRANSCRIPT_RESYNC_QUIET_MS = 25
const TRANSCRIPT_RETRY_DELAY_MS = 25
const MAX_TRANSCRIPT_RETRY_DELAY_MS = 1000
// The page size of the SDK's own `message.sync`.
const SDK_MESSAGE_PAGE_SIZE = 20
const entries = new Map<string, DataEntry>()
const dataAuthorities = new WeakMap<Data, ReturnType<typeof captureBackendOperation>>()
const transcriptEntries = new Map<string, TranscriptEntry>()
const mutationRevisions = new Map<string, ReturnType<typeof createSignal<number>>>()
const messageRevisions = new Map<string, number>()
const fullDataRevisions = new Map<string, number>()
const instanceGenerations = new Map<string, number>()
const instanceDataRevisions = new Map<string, ReturnType<typeof createSignal<number>>>()
const unobservedCompactions = new Set<string>()
type CompactionDeltaContext = {
  instanceId: string
  directory: string
  onDeferred?: (data: Data) => void
  onResynced?: (data: Data) => void
  publication?: TranscriptPublication
}
const coalescedCompactionEvents = new WeakSet<object>()
const compactionDeltas = createCompactionDeltaBuffer<CompactionDeltaContext>((event, context) => {
  coalescedCompactionEvents.add(event)
  applyOpenCodeDataEvent(context.instanceId, context.directory, event, context.onDeferred, context.onResynced, false,
    context.publication ? { deferred: false, publication: context.publication } : undefined)
})
let nextInstanceGeneration = 0

function messageRevisionKey(instanceId: string, sessionId: string): string {
  return `${instanceId}\0${sessionId}`
}

/** Streaming content updates whose reduction can wait for the frame: they
 * only extend an open fragment or a held tool part, so classifying them at
 * admission is equivalent to classifying them at reduction (their emit never
 * changes the fragment counts or part existence the classification reads). */
const CONTENT_DELTA_EVENTS = new Set<OpenCodeEvent["type"]>([
  "session.text.delta",
  "session.reasoning.delta",
  "session.tool.input.delta",
  "session.tool.progress",
])

/** Hidden windows pause animation frames; this timer keeps buffered deltas
 * bounded-stale instead (mirroring the projection frame's interval). */
const HIDDEN_CONTENT_BATCH_INTERVAL_MS = 250
/** A suspended compositor may never deliver a frame; cap the wait. */
const CONTENT_BATCH_FALLBACK_MS = 32

function mutationRevision(key: string): ReturnType<typeof createSignal<number>> {
  let revision = mutationRevisions.get(key)
  if (!revision) {
    revision = createSignal(0)
    mutationRevisions.set(key, revision)
  }
  return revision
}

function instanceDataRevision(instanceId: string): ReturnType<typeof createSignal<number>> {
  let revision = instanceDataRevisions.get(instanceId)
  if (!revision) {
    revision = createSignal(0)
    instanceDataRevisions.set(instanceId, revision)
  }
  return revision
}

function bumpMutationRevision(key: string): void {
  mutationRevision(key)[1]((current) => current + 1)
}

export function getOpenCodeInstanceGeneration(instanceId: string): number {
  instanceDataRevision(instanceId)[0]()
  let generation = instanceGenerations.get(instanceId)
  if (generation === undefined) {
    generation = ++nextInstanceGeneration
    instanceGenerations.set(instanceId, generation)
  }
  return generation
}

function createDataEntry(instanceId: string, directory: string): DataEntry {
  const controller = new AbortController()
  const operation = captureBackendOperation(instanceId, controller.signal)
  const listeners = new Set<(event: { name: OpenCodeEvent["type"]; details: OpenCodeEvent }) => void>()
  const messageSnapshots = new Map<string, SessionMessageInfo[]>()
  const pendingSnapshots = new Map<string, unknown[]>()
  const pendingRestore = new Map<string, unknown[]>()
  // Fragments the latest authoritative page installed, per session.
  const pageFragments = new Map<string, PageFragments>()
  // Bumped only by events that make a fetched page obsolete.
  const destructiveRevisions = new Map<string, number>()
  const instanceGeneration = getOpenCodeInstanceGeneration(instanceId)
  let disposed = false
  return createRoot((dispose) => {
    const event = {
      listen(handler: (event: { name: OpenCodeEvent["type"]; details: OpenCodeEvent }) => void) {
        listeners.add(handler)
        return () => listeners.delete(handler)
      },
      on(type: OpenCodeEvent["type"], handler: (event: OpenCodeEvent) => void) {
        return event.listen(({ details }) => {
          if (details.type === type) handler(details)
        })
      },
    }
    const api = () => {
      // SDK-owned reconciliation publishes after its request resolves. Fence
      // every native read before returning it to that reducer as well.
      const fence = (target: any): any => new Proxy(target, { get(value, key) {
        const member = Reflect.get(value, key)
        if (typeof member === "function") return async (input: unknown, options?: { signal?: AbortSignal }) => {
          operation.signal.throwIfAborted()
          const signal = options?.signal ? AbortSignal.any([operation.signal, options.signal]) : operation.signal
          const result = key === "active"
            ? await member.call(value, { ...(input as object), signal })
            : await member.call(value, input, { ...options, signal })
          operation.signal.throwIfAborted()
          return result
        }
        return member && typeof member === "object" ? fence(member) : member
      } })
      operation.signal.throwIfAborted()
      const client = fence(getRootClient(instanceId))
      return new Proxy(client, {
        get(target, property, receiver) {
          if (property === "session" && pendingSnapshots.size > 0) {
            return new Proxy(client.session, {
              get(sessionTarget, sessionProperty, sessionReceiver) {
                if (sessionProperty !== "inbox") return Reflect.get(sessionTarget, sessionProperty, sessionReceiver)
                return new Proxy(client.session.inbox, {
                  get(inboxTarget, inboxProperty, inboxReceiver) {
                    if (inboxProperty !== "list") return Reflect.get(inboxTarget, inboxProperty, inboxReceiver)
                    return async (input: { sessionID: string }, options?: unknown) => {
                      const snapshot = pendingSnapshots.get(input.sessionID)
                      if (snapshot) return [...snapshot]
                      return (client.session.inbox.list as any)(input, options)
                    }
                  },
                })
              },
            })
          }
          if (property !== "message") return Reflect.get(target, property, receiver)
          return new Proxy(client.message, {
            get(messageTarget, messageProperty, messageReceiver) {
              if (messageProperty !== "list") return Reflect.get(messageTarget, messageProperty, messageReceiver)
              return async (input: { sessionID: string }, options?: unknown) => {
                // Native terminal-tool reconciliation replaces its cache after
                // awaiting this response, without fencing intervening events.
                // A destructive event during the fetch makes the page obsolete
                // and restarts the read; streamed events only extend it, so the
                // page merges with the rows they created or changed.
                for (;;) {
                  if (!operation.current() || disposed || getOpenCodeInstanceGeneration(instanceId) !== instanceGeneration) {
                    throw new Error("Stale read from disposed OpenCode projection")
                  }
                  // A current native page can already contain buffered text.
                  // Reduce it before the row snapshot, never append it again
                  // to a page that was fetched after delta admission.
                  compactionDeltas.flush(instanceId, input.sessionID)
                  flushBatchedContentForRead(instanceId, input.sessionID)
                  const snapshot = messageSnapshots.get(input.sessionID)
                  if (snapshot) return { data: [...snapshot].reverse(), cursor: {} }
                  const revision = destructiveRevisions.get(input.sessionID) ?? 0
                  const since = snapshotRows(data.session.message.list(input.sessionID))
                  const response = await (client.message.list as any)(input, options)
                  if (!operation.current() || disposed || getOpenCodeInstanceGeneration(instanceId) !== instanceGeneration) {
                    throw new Error("Stale read from disposed OpenCode projection")
                  }
                  compactionDeltas.flush(instanceId, input.sessionID)
                  flushBatchedContentForRead(instanceId, input.sessionID)
                  if ((destructiveRevisions.get(input.sessionID) ?? 0) !== revision) continue
                  const live = data.session.message.list(input.sessionID)
                  const merged = mergePageWithSnapshot(live, response.data, since, owedFragmentsOf(instanceId, input.sessionID, data))
                  pageFragments.set(input.sessionID, recordPageFragments(response.data, merged))
                  // Clear SDK anchor stitching (@opencode/client 2.4.3+) right
                  // before returning the merged single page so sync installs it
                  // verbatim instead of prepending evicted or pre-reorder rows.
                  if (live.length > 0) {
                    const mergedIds = new Set(merged.map((message: SessionMessageInfo) => message.id))
                    const remaining = data.session.pending.list(input.sessionID).filter((item) => !mergedIds.has(item.id))
                    if (remaining.length > 0) pendingRestore.set(input.sessionID, remaining)
                    else pendingRestore.delete(input.sessionID)
                    data.session.evict(input.sessionID)
                  }
                  return { ...response, data: merged }
                }
              }
            },
          })
        },
      })
    }
    const data = createData({
      api: api as any,
      directory,
      event: event as any,
      connection: {
        status: () => sseManager.getRawStatus(instanceId) === "connected" ? "connected" : "reconnecting",
      },
      onError: (error) => log.warn("Failed to refresh OpenCode projection", { instanceId, error }),
    })
    dataAuthorities.set(data, operation)
    const syncWrappers = new WeakMap<Promise<void>, Promise<void>>()
    const originalMessageSync = data.session.message.sync.bind(data.session.message)
    data.session.message.sync = (sessionId: string) => {
      const raw = originalMessageSync(sessionId)
      const existing = syncWrappers.get(raw)
      if (existing) return existing
      const wrapped = raw.then(async () => {
        const pending = pendingRestore.get(sessionId)
        if (!pending || !operation.current() || disposed) return
        pendingRestore.delete(sessionId)
        pendingSnapshots.set(sessionId, pending)
        try {
          await data.session.pending.sync(sessionId)
        } finally {
          pendingSnapshots.delete(sessionId)
        }
      })
      syncWrappers.set(raw, wrapped)
      return wrapped
    }
    const emit = (details: OpenCodeEvent) => {
      if (!operation.current()) return
      // Isolated fresh-entry resyncs already fence their entire transaction.
      // Only destructive events applied to this reducer restart its own reads.
      const sessionId = eventSessionId(details)
      if (sessionId && invalidatesFetchedPage(details.type)) {
        destructiveRevisions.set(sessionId, (destructiveRevisions.get(sessionId) ?? 0) + 1)
      }
      // A re-delivered `session.tool.called` must not regress a tool part that
      // already settled: the SDK reducer overwrites the state wholesale, which
      // would flip a completed read's images back to "running" until the next
      // settlement read healed it. Native tool IDs are unique per step, so a
      // `called` whose newest matching part is already completed or error is stale.
      if (details.type === "session.tool.called" && isStaleToolCalled(data, details)) {
        const payload = (details as { data?: { sessionID?: unknown; assistantMessageID?: unknown; id?: unknown } }).data
        log.warn("Dropped a re-delivered session.tool.called for a settled tool part; applying it would regress the completed result (and its images) back to running", {
          instanceId,
          sessionId: payload?.sessionID,
          messageId: payload?.assistantMessageID,
          toolId: payload?.id,
        })
        return
      }
      for (const listener of listeners) listener({ name: details.type, details })
    }
    return {
      operation,
      data,
      emit(details: OpenCodeEvent) {
        emit(details)
      },
      pageFragments(sessionId: string) {
        return pageFragments.get(sessionId)
      },
      async syncMessages(sessionId: string, messages: SessionMessageInfo[], isCurrent: () => boolean, fetched?: SessionMessageInfo[]) {
        if (!operation.current() || !isCurrent()) return false
        // Only an authoritative page records provenance; a rotation replays the
        // reducer's own rows and keeps the record it had.
        if (fetched) pageFragments.set(sessionId, recordPageFragments(fetched, messages))
        const pending = [...data.session.pending.list(sessionId)]
        messageSnapshots.set(sessionId, messages)
        try {
          // Clear SDK anchor stitching (@opencode/client 2.4.3+) so a bounded
          // rotation or reconciled window replaces the reducer's single page
          // instead of prepending evicted or pre-reorder rows.
          data.session.evict(sessionId)
          await data.session.message.sync(sessionId)
          if (pending.length && operation.current() && isCurrent()) {
            pendingSnapshots.set(sessionId, pending)
            await data.session.pending.sync(sessionId)
          }
          return operation.current() && isCurrent()
        } finally {
          messageSnapshots.delete(sessionId)
          pendingSnapshots.delete(sessionId)
        }
      },
      async syncAuthoritative(sessionId: string, isCurrent: () => boolean) {
        if (!operation.current() || !isCurrent()) return false
        const client = getRootClient(instanceId)
        const baseline = sessions().get(instanceId)?.get(sessionId)
        const activeRequest = client.session.active({ signal: operation.signal })
        data.session.invalidate(sessionId)
        data.session.pending.invalidate(sessionId)
        data.session.message.invalidate(sessionId)
        data.session.permission.invalidate(sessionId)
        data.session.form.invalidate(sessionId)
        const [, , , , , active] = await Promise.all([
          data.session.sync(sessionId),
          data.session.pending.sync(sessionId),
          data.session.message.sync(sessionId),
          data.session.permission.sync(sessionId),
          data.session.form.sync(sessionId),
          activeRequest,
        ])
        if (!operation.current() || !isCurrent()) return false
        data.session.setStatus(sessionId, sessionId in active ? "running" : "idle")
        if (!(sessionId in active) && baseline?.generationAdmissionEpoch !== undefined) {
          withSession(instanceId, sessionId, session => {
            const epoch = idleReadAdmissionEpoch(baseline, session)
            if (session.idleReadAdmissionEpoch === epoch) return false
            session.idleReadAdmissionEpoch = epoch
          })
        }
        return true
      },
      dispose() {
        disposed = true
        controller.abort()
        dispose()
      },
    }
  })
}

/** Fragments the transcript owning reducer `data` still owes, for its reads' merge. */
function owedFragmentsOf(instanceId: string, sessionId: string, data: Data): Set<string> {
  const transcript = transcriptEntries.get(messageRevisionKey(instanceId, sessionId))
  return transcript?.entry.data === data && transcript.divergence?.entry === transcript.entry
    ? owedFragments(transcript.divergence)
    : new Set()
}

/** After an authoritative page installed: settle what it now holds. */
function settleInstalledPage(sessionId: string, transcript: TranscriptEntry, entry: DataEntry): void {
  if (transcript.entry !== entry || transcript.divergence?.entry !== entry) return
  settleHeldTargets(transcript.divergence, entry.data, entry.pageFragments(sessionId))
}

function ensureData(instanceId: string, directory: string) {
  captureBackendOperation(instanceId)
  const existing = entries.get(instanceId)
  if (existing?.operation.current()) return existing
  existing?.dispose()
  const entry = createDataEntry(instanceId, directory)
  entries.set(instanceId, entry)
  return entry
}

function ensureTranscript(instanceId: string, sessionId: string, directory: string) {
  captureBackendOperation(instanceId)
  const key = messageRevisionKey(instanceId, sessionId)
  const existing = transcriptEntries.get(key)
  if (existing?.entry.operation.current()) return existing
  if (existing) { invalidateTranscript(existing); existing.entry.dispose() }
  const transcript: TranscriptEntry = {
    entry: createDataEntry(instanceId, directory),
    entryRevision: createSignal(0),
    directory,
    generation: getOpenCodeInstanceGeneration(instanceId),
    rotating: false,
    rotationGeneration: 0,
    contentBatch: [],
    needsAuthoritativeResync: false,
    reconnectResync: false,
    preserveNativePageOnResync: false,
    resyncing: false,
    resyncGeneration: 0,
    retryCount: 0,
    retireWhenDrained: false,
    executionEpoch: 0,
    settlementReadPending: false,
    settlementReadEpoch: 0,
    queue: [],
    deliveryRepairPending: 0,
    deliveryRepairOwed: false,
  }
  transcriptEntries.set(key, transcript)
  return transcript
}

/** Disposes the transcript's reducer for `next`. Readers still bound to the old
 * one would keep its last state, e.g. a delivered prompt shown as queued. */
function replaceTranscriptEntry(transcript: TranscriptEntry, next: DataEntry): void {
  const previous = transcript.entry
  // The successor owns reconciliation from here; a read the previous entry
  // started is abandoned with it.
  transcript.settlementReadPending = false
  transcript.settlementReadEntry = undefined
  transcript.settlementReadPromise = undefined
  transcript.settlementReadChain = undefined
  // A replaced reducer never sees the old entry's buffered deltas: reads that
  // replace it flush first, so anything left here is superseded.
  transcript.contentBatch = []
  transcript.entry = next
  previous.dispose()
  transcript.entryRevision[1]((value) => value + 1)
}

/** True when admitting `event` relocates an already-materialized prompt row
 * that is not the reducer's last row: the SDK's delivery handler moves the
 * admitted prompt to the tail of its list, reordering rows whose position the
 * native message page owns. Such a delivery owes an authoritative read. */
function deliveryRelocatesRow(entry: DataEntry, event: OpenCodeEvent): boolean {
  if (event.type !== "session.inbox.delivered") return false
  const sessionId = eventSessionId(event)
  const inboxID = (event.data as { inboxID?: unknown }).inboxID
  if (!sessionId || typeof inboxID !== "string") return false
  const rows = entry.data.session.message.list(sessionId)
  const index = rows.findIndex(row => row.id === inboxID)
  return index >= 0 && index !== rows.length - 1
}

/** The native message page owns a delivered prompt's position; the reducer's
 * list position does not. Invalidate the SDK's message key and finish the
 * authoritative read — sharing any in-flight one — then publish through the
 * gated frame path live events use (a missing gate registration keeps the
 * direct projection), fenced like a settlement read: a newer admitted
 * execution supersedes the publication, same-round activity does not. The
 * outstanding read is a retirement barrier, and reconnect carries the demand. */
function reconcileDeliveredPromptPage(instanceId: string, sessionId: string, transcript: TranscriptEntry): void {
  transcript.deliveryRepairPending += 1
  transcript.deliveryRepairOwed = false
  transcript.entry.data.session.message.invalidate(sessionId)
  void completeSettlementRead(instanceId, sessionId, transcript, { publishGated: true })
    ?.finally(() => {
      transcript.deliveryRepairPending = Math.max(0, transcript.deliveryRepairPending - 1)
      // The read's own publication pass ran its retirement check while this
      // counter still held the barrier; retry it now that the repair settled,
      // so a drained settlement is not left resident. Abandoned scopes are
      // already guarded by the current-transcript check.
      retireDrainedTranscript(instanceId, sessionId, transcript)
    })
}

function getOpenCodeFullDataRevision(instanceId: string, sessionId: string): number {
  return fullDataRevisions.get(messageRevisionKey(instanceId, sessionId)) ?? 0
}

function isTranscriptCurrent(instanceId: string, sessionId: string, transcript: TranscriptEntry): boolean {
  return transcript.entry.operation.current() && transcriptEntries.get(messageRevisionKey(instanceId, sessionId)) === transcript
    && getOpenCodeInstanceGeneration(instanceId) === transcript.generation
}

function isRotationCurrent(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
  entry: DataEntry,
  generation: number,
): boolean {
  return isTranscriptCurrent(instanceId, sessionId, transcript)
    && !transcript.resyncing
    && transcript.entry === entry
    && transcript.rotationGeneration === generation
}

function clearTranscriptRetry(transcript: TranscriptEntry): void {
  if (transcript.retryTimer) clearTimeout(transcript.retryTimer)
  transcript.retryTimer = undefined
}

function retryDelay(transcript: TranscriptEntry): number {
  return Math.min(TRANSCRIPT_RETRY_DELAY_MS * 2 ** transcript.retryCount, MAX_TRANSCRIPT_RETRY_DELAY_MS)
}

function scheduleAuthoritativeResync(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
  delay = TRANSCRIPT_RESYNC_QUIET_MS,
): void {
  if (!isTranscriptCurrent(instanceId, sessionId, transcript)) return
  transcript.needsAuthoritativeResync = true
  if (transcript.resyncing) return
  clearTranscriptRetry(transcript)
  const run = () => {
    transcript.retryTimer = undefined
    if (!isTranscriptCurrent(instanceId, sessionId, transcript)) return
    void resyncAuthoritativeTranscript(instanceId, sessionId, transcript)
  }
  transcript.retryTimer = setTimeout(run, delay)
}

function collapseTranscriptQueue(instanceId: string, sessionId: string, transcript: TranscriptEntry): void {
  transcript.queue = []
  transcript.contentBatch = []
  // Dropping-mode recovery owns the transcript; a pending reconnect
  // reconciliation must not re-admit events onto a collapsed projection.
  transcript.reconnectResync = false
  if (!transcript.needsAuthoritativeResync) {
    transcript.rotationGeneration += 1
    transcript.rotating = false
  }
  scheduleAuthoritativeResync(instanceId, sessionId, transcript)
}

/** Reconnect continuity: capture, reset, reseed and trailing reconciliation
 * for verified same-source reconnects (see opencode-reconnect.ts). */
const reconnect = createReconnect({
  capture: instanceId => {
    const prefix = `${instanceId}\0`
    const live: ReconnectCapture[] = []
    for (const [key, transcript] of transcriptEntries) {
      if (!key.startsWith(prefix)) continue
      const sessionId = key.substring(prefix.length)
      flushTranscriptContentBatch(instanceId, sessionId, transcript)
      const messages = transcript.entry.data.session.message.list(sessionId)
      if (messages.length) {
        live.push({
          sessionId,
          directory: transcript.directory,
          messages,
          // A settlement still waiting on running work (e.g. a user shell) must
          // keep waiting after the reconnect, not strand its reducer forever.
          retireWhenDrained: transcript.retireWhenDrained,
          deliveryRepairOwed: transcript.deliveryRepairPending > 0 || transcript.deliveryRepairOwed,
          onResynced: transcript.onResynced,
        })
      }
    }
    return live
  },
  resetInstance: destroyOpenCodeData,
  recreateTranscript: (instanceId, capture) => {
    const transcript = ensureTranscript(instanceId, capture.sessionId, capture.directory)
    transcript.reconnectResync = true
    transcript.retireWhenDrained = capture.retireWhenDrained
    transcript.deliveryRepairOwed = capture.deliveryRepairOwed
    // Without a later admitted event, nothing re-registers the publication
    // callback; carry it so a quiet snapshot still reaches the display.
    transcript.onResynced = capture.onResynced
    return transcript
  },
  seedPage: (instanceId, capture) =>
    ensureTranscript(instanceId, capture.sessionId, capture.directory)
      .entry.syncMessages(capture.sessionId, boundedTranscript(capture.messages), () => true),
  resumeDeliveryRepair: (instanceId, sessionId, transcript) => {
    transcript.deliveryRepairOwed = false
    if (!isTranscriptCurrent(instanceId, sessionId, transcript)) return
    reconcileDeliveredPromptPage(instanceId, sessionId, transcript)
  },
  scheduleDroppingResync: scheduleAuthoritativeResync,
  isCurrent: isTranscriptCurrent,
  fullDataRevision: getOpenCodeFullDataRevision,
  clearRetryTimer: clearTranscriptRetry,
  resyncAuthoritative: resyncAuthoritativeTranscript,
})

/** A finished resync that leaves queued arrivals (they could not rotate while
 * the fresh read owned the transcript) restarts rotation to drain them. */
function resumeRotationAfterResync(instanceId: string, sessionId: string, transcript: TranscriptEntry): void {
  if (transcript.queue.length) startTranscriptRotation(instanceId, sessionId, transcript)
}

function isResyncCurrent(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
  generation: number,
  fresh: DataEntry,
): boolean {
  return isTranscriptCurrent(instanceId, sessionId, transcript)
    && transcript.resyncing
    && transcript.resyncGeneration === generation
    && transcript.freshEntry === fresh
}

async function resyncAuthoritativeTranscript(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
): Promise<void> {
  if (!isTranscriptCurrent(instanceId, sessionId, transcript)
    || (!transcript.needsAuthoritativeResync && !transcript.reconnectResync)
    || transcript.resyncing) return
  flushTranscriptContentBatch(instanceId, sessionId, transcript)
  transcript.resyncing = true
  const generation = ++transcript.resyncGeneration
  const fresh = createDataEntry(instanceId, transcript.directory)
  transcript.freshEntry = fresh
  const instanceGeneration = getOpenCodeInstanceGeneration(instanceId)
  const revision = getOpenCodeFullDataRevision(instanceId, sessionId)
  let swapped = false
  try {
    const synced = await fresh.syncAuthoritative(
      sessionId,
      () => isResyncCurrent(instanceId, sessionId, transcript, generation, fresh)
        && getOpenCodeInstanceGeneration(instanceId) === instanceGeneration
        && getOpenCodeFullDataRevision(instanceId, sessionId) === revision,
    )
    if (!isResyncCurrent(instanceId, sessionId, transcript, generation, fresh)) return
    if (!synced
      || getOpenCodeInstanceGeneration(instanceId) !== instanceGeneration
      || getOpenCodeFullDataRevision(instanceId, sessionId) !== revision) {
      transcript.resyncing = false
      transcript.freshEntry = undefined
      if (transcript.reconnectResync) reconnect.scheduleTrailing(instanceId, sessionId, transcript)
      else scheduleAuthoritativeResync(instanceId, sessionId, transcript)
      resumeRotationAfterResync(instanceId, sessionId, transcript)
      return
    }

    transcript.freshEntry = undefined
    transcript.needsAuthoritativeResync = false
    transcript.reconnectResync = false
    transcript.resyncing = false
    transcript.retryCount = 0
    swapped = true
    replaceTranscriptEntry(transcript, fresh)

    if (transcript.onResynced) {
      transcript.onResynced(fresh.data)
    } else if (!publishResyncedTranscriptPage(instanceId, sessionId, fresh.data)) {
      projectOpenCodeMessages(instanceId, sessionId, fresh.data, false)
    }
    if (!isTranscriptCurrent(instanceId, sessionId, transcript) || transcript.entry !== fresh) return
    if (transcript.entry === fresh && !transcript.needsAuthoritativeResync) transcript.preserveNativePageOnResync = false
    if (transcript.retireWhenDrained && fresh.data.session.status(sessionId) === "running") {
      // Native session activity is the evidence that an execution newer than
      // the carried settlement is live (its start event was never admitted,
      // e.g. it fell inside a disconnect window); it outranks the settlement.
      // Unfinished history in the page — an old running shell or an assistant
      // a failure left incomplete — only delays retirement, exactly as
      // isUnsettledAtSettlement already does.
      transcript.retireWhenDrained = false
    }
    resumeRotationAfterResync(instanceId, sessionId, transcript)
    retireDrainedTranscript(instanceId, sessionId, transcript)
  } catch {
    if (!isResyncCurrent(instanceId, sessionId, transcript, generation, fresh)) return
    transcript.resyncing = false
    transcript.freshEntry = undefined
    transcript.retryCount += 1
    if (transcript.reconnectResync) reconnect.scheduleTrailing(instanceId, sessionId, transcript)
    else scheduleAuthoritativeResync(instanceId, sessionId, transcript, retryDelay(transcript))
    resumeRotationAfterResync(instanceId, sessionId, transcript)
  } finally {
    if (!swapped) fresh.dispose()
  }
}

function enqueueTranscriptEvent(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
  queued: QueuedTranscriptEvent,
): void {
  transcript.queue.push(queued)
  if (transcript.queue.length >= MAX_TRANSCRIPT_EVENT_QUEUE) {
    collapseTranscriptQueue(instanceId, sessionId, transcript)
  }
}

async function drainTranscriptQueue(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
  entry: DataEntry,
  generation: number,
): Promise<boolean> {
  const current = () => isRotationCurrent(instanceId, sessionId, transcript, entry, generation)
  while (transcript.queue.length > 0) {
    if (!current()) return false
    const started = performance.now()
    let count = 0
    let needsRotation = false
    let publication: TranscriptPublication | undefined
    let events: OpenCodeEvent[] = []
    const publish = () => {
      if (publication && events.length) publication({ instanceId, sessionId, data: entry.data, events })
      events = []
      return current()
    }
    while (transcript.queue.length && count < MAX_TRANSCRIPT_REPLAY_CHUNK) {
      if (!current()) return false
      const queued = transcript.queue[0]
      // A different publication or an event-specific callback is an ordering
      // barrier: never run its side effects against a later event's state.
      if (queued.onApplied || queued.publication !== publication) {
        if (!publish()) return false
        publication = queued.publication
        if (count && performance.now() - started >= TRANSCRIPT_REPLAY_BUDGET_MS) break
        // Publication can admit more events or collapse the queue.
        if (transcript.queue[0] !== queued) return false
      }
      const messages = entry.data.session.message.list(sessionId)
      const runningCompactions = messages.filter((message) => message.type === "compaction" && message.status === "running").length
      if (eventMayAppendMessage(queued.event, runningCompactions) && messages.length >= MAX_TRANSCRIPT_MESSAGES) {
        needsRotation = true
        break
      }
      transcript.queue.shift()
      const relocatesDelivery = deliveryRelocatesRow(entry, queued.event)
      emitTranscriptEvent(instanceId, sessionId, transcript, entry, queued.event)
      if (queued.event.type === "session.step.started") {
        // Keep each replay chunk's synchronous budget untouched: the scan runs
        // at the next task boundary, never inside a chunk.
        queueMicrotask(() => reconcileStrandedRoundTools(instanceId, sessionId, transcript))
      }
      if (relocatesDelivery && current()) reconcileDeliveredPromptPage(instanceId, sessionId, transcript)
      if (!current()) return false
      if (queued.publication) events.push(queued.event)
      if (queued.onApplied) {
        queued.onApplied(entry.data)
        if (!current()) return false
        if (!publish()) return false
      }
      count += 1
      if (performance.now() - started >= TRANSCRIPT_REPLAY_BUDGET_MS) break
    }
    if (!publish()) return false
    if (!transcript.queue.length) return true
    // A real task boundary lets input/timers run, including hidden windows.
    // Microtasks (including SDK sync) do not provide that opportunity.
    await new Promise<void>((resolve) => setTimeout(resolve, 0))
    if (!current()) return false
    if (needsRotation) return true
  }
  return true
}

async function rotateTranscript(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
  entry: DataEntry,
  generation: number,
): Promise<void> {
  try {
    while (isRotationCurrent(instanceId, sessionId, transcript, entry, generation)) {
      let runningCompactions = entry.data.session.message.list(sessionId)
        .filter((message) => message.type === "compaction" && message.status === "running").length
      const appendCount = transcript.queue.reduce((count, item) => {
        const appends = eventMayAppendMessage(item.event, runningCompactions)
        if (item.event.type === "session.compaction.started") runningCompactions += 1
        if ((item.event.type === "session.compaction.ended" || item.event.type === "session.compaction.failed") && runningCompactions > 0) {
          runningCompactions -= 1
        }
        return count + Number(appends)
      }, 0)
      const reserve = Math.min(Math.max(appendCount, 1), MAX_ROTATION_RESERVE)
      const snapshot = boundedTranscript(
        entry.data.session.message.list(sessionId),
        MAX_TRANSCRIPT_MESSAGES - reserve,
      )
      const synced = await entry.syncMessages(
        sessionId,
        snapshot,
        () => isRotationCurrent(instanceId, sessionId, transcript, entry, generation),
      )
      if (!synced || !isRotationCurrent(instanceId, sessionId, transcript, entry, generation)) return
      if (!await drainTranscriptQueue(instanceId, sessionId, transcript, entry, generation)) return
      if (transcript.queue.length === 0) break
    }
  } catch {
    if (!isRotationCurrent(instanceId, sessionId, transcript, entry, generation)) return
    transcript.retryCount += 1
    transcript.queue = []
    transcript.needsAuthoritativeResync = true
    transcript.rotationGeneration += 1
    transcript.rotating = false
    scheduleAuthoritativeResync(instanceId, sessionId, transcript, retryDelay(transcript))
  } finally {
    if (transcript.rotationGeneration === generation) transcript.rotating = false
    if (!isTranscriptCurrent(instanceId, sessionId, transcript) || transcript.entry !== entry) entry.dispose()
    retireDrainedTranscript(instanceId, sessionId, transcript)
  }
}

function startTranscriptRotation(instanceId: string, sessionId: string, transcript: TranscriptEntry): void {
  if (transcript.rotating || transcript.needsAuthoritativeResync || transcript.resyncing || transcript.queue.length === 0) return
  transcript.rotating = true
  const generation = ++transcript.rotationGeneration
  const entry = transcript.entry
  queueMicrotask(() => void rotateTranscript(instanceId, sessionId, transcript, entry, generation))
}

function invalidateTranscript(transcript: TranscriptEntry): void {
  clearTranscriptRetry(transcript)
  transcript.resyncGeneration += 1
  transcript.rotationGeneration += 1
  transcript.needsAuthoritativeResync = false
  transcript.reconnectResync = false
  transcript.resyncing = false
  transcript.rotating = false
  transcript.queue = []
  transcript.freshEntry?.dispose()
  transcript.freshEntry = undefined
}

export function applyOpenCodeDataEvent(
  instanceId: string,
  directory: string,
  event: OpenCodeEvent,
  onDeferred?: (data: Data) => void,
  onResynced?: (data: Data) => void,
  skipUnobservedCompaction = false,
  admission?: OpenCodeDataEventAdmission,
): Data {
  if (admission) admission.deferred = false
  if (event.type === "server.connected") reconnect.onServerConnected(instanceId, event)
  const primary = ensureData(instanceId, directory)
  // This native reducer owns transcript/inbox projection only. CodeNomad's
  // stores already reconcile catalogues, Shells and connection state. Even
  // with sync:false, feeding these events to createData starts HTTP refreshes.
  if (!/^(session|permission|form)\./.test(event.type)) return primary.data
  const sessionId = eventSessionId(event)
  const coalesced = coalescedCompactionEvents.delete(event)
  if (typeof sessionId === "string" && !coalesced) {
    if (event.type === "session.compaction.ended" || event.type === "session.compaction.failed"
      || event.type === "session.deleted" || event.type === "session.revert.committed") {
      // Terminal events replace summary text. Destructive events must not let
      // a delayed fragment resurrect a removed or invalidated compaction.
      compactionDeltas.cancel(instanceId, sessionId)
      unobservedCompactions.delete(messageRevisionKey(instanceId, sessionId))
    } else if (event.type !== "session.compaction.delta") {
      // A second start or another same-session event observes preceding text
      // in native order; unrelated sessions never force a flush.
      compactionDeltas.flush(instanceId, sessionId)
    }
  }
  if (event.type === "session.deleted" && typeof sessionId === "string") {
    const key = messageRevisionKey(instanceId, sessionId)
    const transcript = transcriptEntries.get(key)
    transcript?.entry.emit(event)
    if (transcript) {
      invalidateTranscript(transcript)
      transcript.entry.dispose()
    }
    transcriptEntries.delete(key)
    mutationRevisions.delete(key)
    messageRevisions.delete(key)
    fullDataRevisions.delete(key)
    return transcript?.entry.data ?? primary.data
  }
  if (typeof sessionId === "string" && !coalesced) {
    const key = messageRevisionKey(instanceId, sessionId)
    fullDataRevisions.set(key, (fullDataRevisions.get(key) ?? 0) + 1)
    if (event.type === "session.execution.started") {
      // Publication fence for a settlement's reconciliation read: only a newer
      // execution supersedes it, never same-round activity such as a late
      // terminal tool event.
      const transcript = transcriptEntries.get(key)
      if (transcript) {
        transcript.executionEpoch += 1
        // Each execution gets its own repair budget.
        transcript.divergence = undefined
      }
    }
    if (eventAffectsMessages(event)) messageRevisions.set(key, (messageRevisions.get(key) ?? 0) + 1)
    if (event.type === "session.inbox.cancelled" || event.type === "session.revert.committed") bumpMutationRevision(key)
    if (skipUnobservedCompaction && event.type.startsWith("session.compaction.") && !transcriptEntries.has(key)) {
      // No native reducer/visible transcript is observing this session. The
      // next activation loads authoritative messages instead of storing deltas.
      if (event.type === "session.compaction.started") unobservedCompactions.add(key)
      if (event.type === "session.compaction.ended" || event.type === "session.compaction.failed") unobservedCompactions.delete(key)
      return primary.data
    }
  }
  const transcript = typeof sessionId === "string"
    ? ensureTranscript(instanceId, sessionId, directory)
    : undefined
  const entry = transcript?.entry ?? primary
  // Ordering barrier: buffered deltas are older than this event. A structural
  // event reduces them first whatever path it now takes; a fellow content
  // delta joins the batch instead (order preserved, one write per frame).
  if (transcript && typeof sessionId === "string" && !CONTENT_DELTA_EVENTS.has(event.type)) {
    flushTranscriptContentBatch(instanceId, sessionId, transcript)
  }
  if (transcript && typeof sessionId === "string") {
    if (event.type === "session.compaction.started") unobservedCompactions.delete(messageRevisionKey(instanceId, sessionId))
    // A new execution must not inherit a preceding settlement's deferred cleanup.
    if (event.type === "session.execution.started" || eventMayAppendMessage(event)) transcript.retireWhenDrained = false
  }
  if (transcript && typeof sessionId === "string") {
    if (onResynced) transcript.onResynced = onResynced
    if (event.type === "session.compaction.delta" && unobservedCompactions.delete(messageRevisionKey(instanceId, sessionId))) {
      // Activation during a previously unobserved compaction has no start row
      // in the SDK reducer. Recover its exact native summary instead of making
      // up a start or appending a delta to a REST page that already includes it.
      transcript.preserveNativePageOnResync = true
      collapseTranscriptQueue(instanceId, sessionId, transcript)
      if (admission) admission.deferred = true
      return transcript.entry.data
    }
    if (transcript.needsAuthoritativeResync || (transcript.resyncing && !transcript.reconnectResync)) {
      collapseTranscriptQueue(instanceId, sessionId, transcript)
      if (admission) admission.deferred = true
      return transcript.entry.data
    }
    if (event.type === "session.compaction.delta" && !coalesced) {
      // The message revision above fences CodeNomad reads at admission, even
      // though the reactive payload is reduced only once per interval. SDK
      // reads flush the buffer before and after their fetch instead.
      if (admission) admission.deferred = true
      compactionDeltas.push(instanceId, sessionId, event, { instanceId, directory, onDeferred, onResynced, publication: admission?.publication })
      return entry.data
    }
    if (transcript.rotating
      || transcript.queue.length > 0
      || (eventMayAppendMessage(event, transcript.entry.data.session.message.list(sessionId)
        .filter((message) => message.type === "compaction" && message.status === "running").length)
        && transcript.entry.data.session.message.list(sessionId).length >= MAX_TRANSCRIPT_MESSAGES)) {
      // Queued replay must never overtake older buffered deltas.
      if (CONTENT_DELTA_EVENTS.has(event.type)) flushTranscriptContentBatch(instanceId, sessionId, transcript)
      if (admission) admission.deferred = true
      enqueueTranscriptEvent(instanceId, sessionId, transcript, { event, onApplied: onDeferred, publication: admission?.publication })
      startTranscriptRotation(instanceId, sessionId, transcript)
      return transcript.entry.data
    }
  }
  const relocatesDelivery = transcript ? deliveryRelocatesRow(entry, event) : false
  if (transcript && typeof sessionId === "string") {
    if (CONTENT_DELTA_EVENTS.has(event.type)) admitContentDelta(instanceId, sessionId, transcript, entry, event)
    else emitTranscriptEvent(instanceId, sessionId, transcript, entry, event)
  }
  else entry.emit(event)
  // A finished round's tool still running or streaming once a later round
  // began lost its terminal event mid-execution: reconcile it at this step
  // boundary instead of waiting for the execution's settlement.
  if (event.type === "session.step.started" && transcript && typeof sessionId === "string") {
    reconcileStrandedRoundTools(instanceId, sessionId, transcript)
  }
  if (relocatesDelivery && transcript && isTranscriptCurrent(instanceId, sessionId!, transcript)) {
    reconcileDeliveredPromptPage(instanceId, sessionId!, transcript)
  }
  if (coalesced) {
    onDeferred?.(entry.data)
    if (!transcript || (isTranscriptCurrent(instanceId, sessionId!, transcript) && transcript.entry === entry)) {
      admission?.publication?.({ instanceId, sessionId: sessionId!, data: entry.data, events: [event] })
    }
  }
  return entry.data
}

export function getOpenCodeMessageRevision(instanceId: string, sessionId: string): number {
  return messageRevisions.get(messageRevisionKey(instanceId, sessionId)) ?? 0
}

export function invalidateOpenCodeSessionContent(instanceId: string, sessionId: string): void {
  compactionDeltas.cancel(instanceId, sessionId)
  unobservedCompactions.delete(messageRevisionKey(instanceId, sessionId))
  const key = messageRevisionKey(instanceId, sessionId)
  bumpMutationRevision(key)
  messageRevisions.set(key, (messageRevisions.get(key) ?? 0) + 1)
  fullDataRevisions.set(key, (fullDataRevisions.get(key) ?? 0) + 1)
  entries.get(instanceId)?.data.session.message.invalidate(sessionId)
  const transcript = transcriptEntries.get(key)
  if (!transcript) return
  // Discard both pending rotations and the old SDK projection. Invalidating
  // just the visible page allows the next native event to restore stale parts.
  invalidateTranscript(transcript)
  replaceTranscriptEntry(transcript, createDataEntry(instanceId, transcript.directory))
  // The pruning handler (or the next session open) reloads the native UI page
  // together with its cursors. SDK reconciliation still repairs its independent
  // projection, but its 20-message seed cannot replace that 200-message page.
  transcript.preserveNativePageOnResync = true
  collapseTranscriptQueue(instanceId, sessionId, transcript)
}

export function getOpenCodeMutationRevision(instanceId: string, sessionId: string): number {
  return mutationRevision(messageRevisionKey(instanceId, sessionId))[0]()
}

export function getOpenCodeSessionInbox(instanceId: string, sessionId: string, directory: string) {
  if (!captureBackendOperation(instanceId).current()) return []
  instanceDataRevision(instanceId)[0]()
  const transcript = ensureTranscript(instanceId, sessionId, directory)
  transcript.entryRevision[0]()
  return transcript.entry.data.session.pending.list(sessionId)
}

export async function syncOpenCodeSessionInbox(instanceId: string, sessionId: string, directory: string, signal?: AbortSignal): Promise<void> {
  signal = captureBackendOperation(instanceId, signal).signal
  if (signal.aborted) return
  const transcript = ensureTranscript(instanceId, sessionId, directory)
  const admitted = new Set(transcript.entry.data.session.pending.list(sessionId).map((item) => item.id))
  await transcript.entry.data.session.pending.sync(sessionId)
  if (signal.aborted || !isTranscriptCurrent(instanceId, sessionId, transcript)) return
  // An item the reducer admitted that the authoritative inbox no longer lists
  // was delivered or cancelled without events; a delivery's user message may
  // never be admitted either. The disappearance owes the settlement read that
  // reconciles both; nothing invalidated the SDK's message key, so it does
  // here (an owed dropping-mode resync keeps the projection fenced).
  const remaining = new Set(transcript.entry.data.session.pending.list(sessionId).map((item) => item.id))
  if ([...admitted].some((id) => !remaining.has(id))) {
    const current = transcriptEntries.get(messageRevisionKey(instanceId, sessionId))
    if (current === transcript && isTranscriptCurrent(instanceId, sessionId, transcript)) {
      transcript.entry.data.session.message.invalidate(sessionId)
      completeSettlementRead(instanceId, sessionId, transcript)
    }
  }
}

/** The session reducer's rows when a REST load starts its fetch. */
export function captureOpenCodeRowSnapshot(instanceId: string, sessionId: string): OpenCodeRowSnapshot {
  const transcript = transcriptEntries.get(messageRevisionKey(instanceId, sessionId))
  if (transcript) flushTranscriptContentBatch(instanceId, sessionId, transcript)
  return snapshotRows(transcript ? transcript.entry.data.session.message.list(sessionId) : [])
}

/** Merges a REST-loaded page (newest first) with the reducer rows created or
 * changed since `since`, as the reducer's own reads do. */
export function mergeOpenCodeLoadedPage(
  instanceId: string,
  sessionId: string,
  page: SessionMessageInfo[],
  since: OpenCodeRowSnapshot,
): SessionMessageInfo[] {
  const transcript = transcriptEntries.get(messageRevisionKey(instanceId, sessionId))
  if (transcript) flushTranscriptContentBatch(instanceId, sessionId, transcript)
  return transcript ? mergePageWithSnapshot(transcript.entry.data.session.message.list(sessionId), page, since) : page
}

/** Seeds a session reducer with the newest rows of a loaded latest page: it
 * ignores streamed events for messages it does not hold, so a message that was
 * already streaming when the page loaded would stay frozen. An empty reducer
 * is seeded unless the session is known idle; a reducer holding rows is
 * reseeded when it diverged or lacks an open assistant message of the page. */
export async function seedOpenCodeSessionMessages(
  instanceId: string,
  sessionId: string,
  directory: string,
  page: SessionMessageInfo[],
  knownIdle = false,
  /** The page as fetched, before a first load merged it with live rows. */
  fetched: SessionMessageInfo[] = page,
): Promise<void> {
  const operation = captureBackendOperation(instanceId)
  if (!operation.current()) return
  const existing = transcriptEntries.get(messageRevisionKey(instanceId, sessionId))
  // Nothing streams into a known-idle session without a reducer.
  if (!existing && knownIdle) return
  const transcript = existing ?? ensureTranscript(instanceId, sessionId, directory)
  flushTranscriptContentBatch(instanceId, sessionId, transcript)
  if (transcript.rotating || transcript.resyncing || transcript.needsAuthoritativeResync || transcript.reconnectResync) return
  const entry = transcript.entry
  // The loaded page (oldest first) gives the SDK's own latest page without another read.
  const seed = page.slice(-SDK_MESSAGE_PAGE_SIZE)
  const diverged = isDiverged(transcript, entry)
  const needsSeed = entry.data.session.message.list(sessionId).length
    ? diverged || seed.some((message) => message.type === "assistant" && message.time.completed === undefined
      && !entry.data.session.message.get(sessionId, message.id))
    : diverged || !knownIdle
  if (!needsSeed) return
  // Resident rows keep text their stream displayed while the page still holds
  // the open fragment empty (the read merge's open-fragment rule).
  const live = entry.data.session.message.list(sessionId)
  const merged = live.length ? mergePageWithSnapshot(live, [...seed].reverse(), snapshotRows(live)).reverse() : seed
  try {
    const current = () => operation.current() && isTranscriptCurrent(instanceId, sessionId, transcript) && transcript.entry === entry
    if (await entry.syncMessages(sessionId, merged, current, fetched) && current()) settleInstalledPage(sessionId, transcript, entry)
  } catch (error) {
    log.warn("Failed to seed OpenCode session messages", { instanceId, sessionId, error })
  }
}

/** Reduces a session event as it fits the reducer (`fitLiveEvent`): a delivery
 * behind an authoritative page is dropped, one for a row or fragment the
 * reducer lacks (its start never arrived) records a divergence and reduces
 * only when that is harmless, and a reducer exception records one too. */
function emitTranscriptEvent(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
  entry: DataEntry,
  event: OpenCodeEvent,
): void {
  const fit = fitLiveEvent(entry.data, entry.pageFragments(sessionId), event)
  if (fit.kind === "drop") return
  if (fit.kind === "diverged" && !fit.apply) {
    noteTranscriptDivergence(instanceId, sessionId, transcript, fit.key, event)
    return
  }
  try {
    entry.emit(event)
  } catch (error) {
    log.warn("Failed to reduce a native transcript event", { instanceId, sessionId, type: event.type, error })
    noteTranscriptDivergence(instanceId, sessionId, transcript, REDUCE_FAILED_TARGET)
    return
  }
  if (fit.kind === "diverged") noteTranscriptDivergence(instanceId, sessionId, transcript, fit.key, event, fit.settlement)
  else if (fit.settles !== undefined && transcript.divergence?.entry === entry) transcript.divergence.targets.delete(fit.settles)
}

const REDUCE_FAILED_TARGET = "\0reduce-failed"

/** Admits a content delta: classified now (drop/divergence semantics are
 * identical to the synchronous path), reduced later in one frame batch. */
function admitContentDelta(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
  entry: DataEntry,
  event: OpenCodeEvent,
): void {
  const fit = fitLiveEvent(entry.data, entry.pageFragments(sessionId), event)
  if (fit.kind === "drop") return
  if (fit.kind === "diverged" && !fit.apply) {
    noteTranscriptDivergence(instanceId, sessionId, transcript, fit.key, event)
    return
  }
  transcript.contentBatch.push(event)
  armContentBatchWake()
  if (fit.kind === "diverged") noteTranscriptDivergence(instanceId, sessionId, transcript, fit.key, event, fit.settlement)
}

/** Reduces a transcript's buffered content deltas in admission order, in one
 * Solid batch: subscribers of the reducer store observe a single write. */
function flushTranscriptContentBatch(instanceId: string, sessionId: string, transcript: TranscriptEntry): void {
  if (!transcript.contentBatch.length) return
  const events = transcript.contentBatch
  transcript.contentBatch = []
  const entry = transcript.entry
  batch(() => {
    for (const event of events) {
      try {
        entry.emit(event)
      } catch (error) {
        log.warn("Failed to reduce a buffered native transcript event", { instanceId, sessionId, type: event.type, error })
        noteTranscriptDivergence(instanceId, sessionId, transcript, REDUCE_FAILED_TARGET)
      }
    }
  })
}

/** A reducer page read merges its page against live rows: buffered content
 * deltas must reduce before each snapshot so the merge never rewinds or
 * duplicates them. An early reduction only moves the frame's work forward. */
function flushBatchedContentForRead(instanceId: string, sessionId: string): void {
  const transcript = transcriptEntries.get(messageRevisionKey(instanceId, sessionId))
  if (transcript) flushTranscriptContentBatch(instanceId, sessionId, transcript)
}

let cancelContentBatchWake: (() => void) | undefined

function armContentBatchWake(): void {
  if (cancelContentBatchWake) return
  if (typeof document !== "undefined" && document.hidden) {
    const timer = setTimeout(flushAllContentBatches, HIDDEN_CONTENT_BATCH_INTERVAL_MS)
    cancelContentBatchWake = () => clearTimeout(timer)
    return
  }
  if (typeof requestAnimationFrame === "function") {
    let frame: number | undefined
    let fallback: ReturnType<typeof setTimeout> | undefined
    let settled = false
    const settle = () => {
      if (settled) return
      settled = true
      if (frame !== undefined && typeof cancelAnimationFrame === "function") cancelAnimationFrame(frame)
      if (fallback !== undefined) clearTimeout(fallback)
      cancelContentBatchWake = undefined
      flushAllContentBatches()
    }
    const cancel = () => {
      if (settled) return
      settled = true
      if (frame !== undefined && typeof cancelAnimationFrame === "function") cancelAnimationFrame(frame)
      if (fallback !== undefined) clearTimeout(fallback)
      cancelContentBatchWake = undefined
    }
    frame = requestAnimationFrame(settle)
    fallback = setTimeout(settle, CONTENT_BATCH_FALLBACK_MS)
    cancelContentBatchWake = cancel
    return
  }
  // No frame scheduler exists (server-side/unit contexts): a plain timer
  // keeps the buffered reduction bounded-stale.
  const timer = setTimeout(flushAllContentBatches, 0)
  cancelContentBatchWake = () => clearTimeout(timer)
}

function flushAllContentBatches(): void {
  cancelContentBatchWake?.()
  cancelContentBatchWake = undefined
  for (const [key, transcript] of transcriptEntries) {
    if (!transcript.contentBatch.length) continue
    const separator = key.indexOf("\0")
    const instanceId = key.slice(0, separator)
    const sessionId = key.slice(separator + 1)
    try {
      flushTranscriptContentBatch(instanceId, sessionId, transcript)
    } catch (error) {
      log.error("Failed to reduce buffered transcript events", { instanceId, sessionId, error })
    }
  }
  // Deltas admitted while flushing need a wake (a no-op when none remain).
  for (const transcript of transcriptEntries.values()) {
    if (transcript.contentBatch.length) {
      armContentBatchWake()
      break
    }
  }
}

/** A reducer without rows whose session shows nothing yet: the first page
 * (still loading) seeds it, so it owes no read of its own. */
function awaitsFirstPage(instanceId: string, sessionId: string, transcript: TranscriptEntry): boolean {
  return !transcript.entry.data.session.message.list(sessionId).length
    && !messageStoreBus.getInstance(instanceId)?.getSessionMessageIds(sessionId).length
}

/** Authoritative recovery already owns reconnects, overflows and rotations.
 * An unwatched session defers its repair to its next page load, which reseeds
 * the reducer (`seedOpenCodeSessionMessages`); a watched one repairs now. */
function noteTranscriptDivergence(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
  target: string,
  event?: OpenCodeEvent,
  /** Owed only by settlement (`repairDivergedSettlement`), never read at once. */
  atSettlement = false,
): void {
  if (!isTranscriptCurrent(instanceId, sessionId, transcript) || transcript.reconnectResync
    || transcript.resyncing || transcript.needsAuthoritativeResync) return
  divergenceFor(transcript, transcript.entry).targets.set(target, event)
  if (atSettlement || !isTranscriptWatched(instanceId, sessionId) || awaitsFirstPage(instanceId, sessionId, transcript)) return
  repairDivergedTranscript(instanceId, sessionId, transcript, false)
}

/** One coalesced authoritative read reseeds the reducer with the latest page,
 * merged with the rows streamed during the fetch, and publishes it through
 * the frame gates, fenced like a settlement read. A burst of misses shares the
 * pending read; later misses start another within the execution's budget, and
 * a settlement of a still-diverged transcript owes one more. */
function repairDivergedTranscript(instanceId: string, sessionId: string, transcript: TranscriptEntry, settlement: boolean): void {
  const entry = transcript.entry
  const divergence = transcript.divergence
  if (divergence?.entry !== entry || !divergence.targets.size) return
  if (divergence.pending) {
    if (settlement) divergence.settlementOwed = true
    return
  }
  if (!settlement && divergence.repairs >= MAX_DIVERGENCE_REPAIRS) return
  divergence.repairs += 1
  divergence.pending = true
  entry.data.session.message.invalidate(sessionId)
  void completeSettlementRead(instanceId, sessionId, transcript, { publishGated: true }).finally(() => {
    if (transcript.divergence !== divergence) return
    divergence.pending = false
    if (transcript.entry !== entry || !isTranscriptCurrent(instanceId, sessionId, transcript)) return
    // Misses the page healed are settled (a missed part only once the page
    // holds that part, a fragment only once installed committed); the rest
    // wait for a later miss, their ending or settlement.
    settleInstalledPage(sessionId, transcript, entry)
    const owed = divergence.settlementOwed
    divergence.settlementOwed = false
    if (owed) repairDivergedTranscript(instanceId, sessionId, transcript, true)
    retireDrainedTranscript(instanceId, sessionId, transcript)
  })
}

/** Settlement evidence for a watched transcript that is still diverged, with
 * no tool settlement read of its own: the stale projection cannot be trusted. */
function repairDivergedSettlement(instanceId: string, sessionId: string, transcript: TranscriptEntry): boolean {
  if (!isDiverged(transcript, transcript.entry) || !isTranscriptWatched(instanceId, sessionId)
    || awaitsFirstPage(instanceId, sessionId, transcript)) return false
  repairDivergedTranscript(instanceId, sessionId, transcript, true)
  return true
}

// The reduce store mutates message rows in place (Solid `produce`), so list and
// row references stay stable across content changes; identity can never prove
// a session unchanged. Projections always run and rely on record reuse inside
// hydrateMessages to keep unchanged messages cheap.
export function projectOpenCodeMessages(
  instanceId: string,
  sessionId: string,
  data: Data,
  preserveOmitted = true,
  confirmPending = true,
): void {
  if (dataAuthorities.get(data)?.current() === false) return
  const transcript = transcriptEntries.get(messageRevisionKey(instanceId, sessionId))
  if (transcript && (transcript.entry.data !== data
    || transcript.needsAuthoritativeResync
    || (transcript.resyncing && !transcript.reconnectResync))) return
  if (transcript) flushTranscriptContentBatch(instanceId, sessionId, transcript)
  const source = data.session.message.list(sessionId).slice(-MESSAGE_WINDOW_PAGE_SIZE)
  const store = messageStoreBus.getOrCreate(instanceId)
  // During pruning reconciliation, only loadMessages owns native page
  // membership and pagination. The SDK seed may update resident messages, not
  // discard omitted history while retaining the larger page's cursor.
  if (transcript?.preserveNativePageOnResync && store.getMessageWindow(sessionId)) preserveOmitted = true
  if (source.length) {
    const normalized = source.map((item) => normalizeSessionMessage(sessionId, item))
    seedSessionMessagesV2(
      instanceId,
      { id: sessionId },
      normalized.map((item) => item.message),
      new Map(normalized.map((item) => [item.info.id, item.info])),
      undefined,
      preserveOmitted,
      confirmPending,
    )
  } else if (!preserveOmitted) {
    store.reconcileEmptyAuthoritativeSnapshot(sessionId)
  }
  const excess = store.getSessionMessageIds(sessionId).length - MESSAGE_WINDOW_PAGE_SIZE
  if (excess > 0) {
    for (const messageId of store.getSessionMessageIds(sessionId).slice(0, excess)) store.removeMessage(messageId, sessionId)
  }
}

function retireDrainedTranscript(instanceId: string, sessionId: string, transcript: TranscriptEntry): void {
  if (!transcript.retireWhenDrained || !isTranscriptCurrent(instanceId, sessionId, transcript)
    || transcript.rotating || transcript.resyncing || transcript.needsAuthoritativeResync
    || transcript.retryTimer || transcript.queue.length) return
  // Work that outlives the settlement still needs this reducer: prompts parked in
  // its inbox (e.g. after an interruption) are listed from it, unsettled rows
  // settle only in it, and an outstanding delivery repair or shared
  // reconciliation read publishes through it (a trailing read that superseded
  // a repair's read owns its publication, and its own completion retries this).
  const data = transcript.entry.data
  if (transcript.deliveryRepairPending > 0 || transcript.deliveryRepairOwed
    || (transcript.settlementReadPending && transcript.settlementReadEntry === transcript.entry)
    || (transcript.divergence?.pending && transcript.divergence.entry === transcript.entry)
    || data.session.pending.list(sessionId).length || data.session.message.list(sessionId).some(isUnsettledAtSettlement)) return
  // The reducer's final coalesced page — e.g. a tool that settled after the
  // execution did — publishes here, before normal retirement destroys the
  // entry; resets, eviction and destructive teardown cancel instead.
  flushTranscriptProjections(instanceId, sessionId, { final: true })
  destroyOpenCodeData(instanceId, sessionId)
}

/** A user shell still running, or tools whose terminal event never arrived: the reducer reconciles those itself. */
function isUnsettledAtSettlement(message: SessionMessageInfo): boolean {
  if (message.type === "shell") return message.status === "running"
  return message.type === "assistant"
    && message.content.some((part) => part.type === "tool" && (part.state.status === "streaming" || part.state.status === "running"))
}

export function finishOpenCodeDataEvent(instanceId: string, event: OpenCodeEvent): void {
  const sessionId = eventSessionId(event)
  if (sessionId === undefined) return
  if (event.type === "session.deleted") destroyOpenCodeData(instanceId, sessionId)
  const transcript = transcriptEntries.get(messageRevisionKey(instanceId, sessionId))
  if (!transcript) return
  // The caller has projected the synchronous page. Queued terminal updates and
  // overflow recovery must publish their final page before releasing its reducer.
  if (isExecutionTerminalEvent(event)) {
    transcript.retireWhenDrained = true
    // The SDK's own settlement refresh (a terminal event with a still streaming
    // or running tool invalidates and re-reads messages) is skipped while the
    // stream is not connected and never publishes its result. Finish it here:
    // this sync shares the SDK's in-flight read when connected and starts it
    // when not, then projects the reconciled page without touching the display
    // window's membership. A newer execution supersedes the publication;
    // same-round activity does not.
    if (hasUnsettledToolRow(transcript.entry.data.session.message.list(sessionId))) {
      completeSettlementRead(instanceId, sessionId, transcript)
    } else {
      repairDivergedSettlement(instanceId, sessionId, transcript)
    }
  }
  // A settlement deferred by parked or running work completes once that clears.
  retireDrainedTranscript(instanceId, sessionId, transcript)
}

/** Finish the SDK's own settlement read for this transcript: share its
 * in-flight read when connected, start it when not, then project the
 * reconciled page without touching the display window's membership. A newer
 * admitted execution supersedes the publication; same-round activity does
 * not. `publishGated` routes the publication through the instance layer's
 * frame gates instead of projecting directly. Returns the SDK read promise it
 * followed, so a caller holding obligations on the read settles with it. */
function completeSettlementRead(
  instanceId: string,
  sessionId: string,
  transcript: TranscriptEntry,
  options?: { publishGated?: boolean },
): Promise<unknown> {
  const signal = backendEvents.signalForInstance(instanceId)
  const entry = transcript.entry
  // A reconciliation read in flight against this reducer reconciles the same
  // rows: share its fetch instead of chaining a duplicate beneath it. The
  // demand still upgrades the recorded epoch, and publication follows the
  // SDK's current promise: a settlement that invalidated the message key
  // chained a trailing read, and the newest read's completion — not the one
  // already resolving — owns publishing the reconciled page.
  transcript.settlementReadPending = true
  transcript.settlementReadEntry = entry
  transcript.settlementReadEpoch = transcript.executionEpoch
  flushTranscriptContentBatch(instanceId, sessionId, transcript)
  const promise = entry.data.session.message.sync(sessionId)
  if (transcript.settlementReadPromise === promise) return transcript.settlementReadChain ?? promise
  transcript.settlementReadPromise = promise
  const followed = promise
  const chain = followed
    .catch(() => undefined)
    .then(() => {
      // A newer demand re-followed a later read, or a replaced reducer
      // abandoned this one: only the followed promise's owner publishes.
      if (transcript.settlementReadEntry !== entry || transcript.settlementReadPromise !== followed) return
      transcript.settlementReadPending = false
      transcript.settlementReadEntry = undefined
      transcript.settlementReadPromise = undefined
      transcript.settlementReadChain = undefined
      settleInstalledPage(sessionId, transcript, entry)
      // Publish unless an execution newer than every recorded demand
      // superseded this settlement: same-round activity (a late terminal tool
      // event) must not suppress the repair.
      if (signal?.aborted || !isTranscriptCurrent(instanceId, sessionId, transcript)
        || transcript.executionEpoch !== transcript.settlementReadEpoch) return
      if (options?.publishGated) {
        // The instance layer's gates own active-session and latest-window
        // admission exactly as live events' projections do; a registration-free
        // context (unit tests) keeps the direct projection.
        if (hasTranscriptProjectionGates()) scheduleTranscriptProjection(instanceId, sessionId, entry.data)
        else projectOpenCodeMessages(instanceId, sessionId, entry.data, true)
      } else {
        projectOpenCodeMessages(instanceId, sessionId, entry.data, true)
      }
      if (signal?.aborted) return
      retireDrainedTranscript(instanceId, sessionId, transcript)
    })
  transcript.settlementReadChain = chain
  return chain
}

/** Non-event settlement evidence: the liveness activity read observed a run
 * the UI still believed working has settled, so the terminal event may never
 * be delivered. The observation owes the same settlement read the terminal
 * event would have finished. */
export function observeNonEventSettlement(instanceId: string, sessionId: string): boolean {
  const transcript = transcriptEntries.get(messageRevisionKey(instanceId, sessionId))
  if (!transcript || !isTranscriptCurrent(instanceId, sessionId, transcript)) return false
  flushTranscriptContentBatch(instanceId, sessionId, transcript)
  if (hasUnsettledToolRow(transcript.entry.data.session.message.list(sessionId))) {
    // Unlike a terminal event, nothing invalidated the SDK's message key; a key
    // an earlier sync completed would make this read a no-op.
    transcript.entry.data.session.message.invalidate(sessionId)
    completeSettlementRead(instanceId, sessionId, transcript)
    return true
  }
  if (isDiverged(transcript, transcript.entry)) {
    return repairDivergedSettlement(instanceId, sessionId, transcript)
  }
  if (transcript.needsAuthoritativeResync || transcript.resyncing) return true
  // The run settled during an SSE gap without delivering a terminal event:
  // reply rows or tail deltas can be missing with no unsettled tool or divergence.
  if (!isTranscriptWatched(instanceId, sessionId)) return false
  transcript.entry.data.session.message.invalidate(sessionId)
  completeSettlementRead(instanceId, sessionId, transcript, { publishGated: true })
  return true
}

/** The SDK reducer's own settlement-refresh condition: an assistant tool whose
 * terminal event may still be owed (or was swallowed from `streaming`). */
function hasUnsettledToolRow(messages: SessionMessageInfo[]): boolean {
  return messages.some((message) => message.type === "assistant"
    && message.content.some((part) => part.type === "tool"
      && (part.state.status === "streaming" || part.state.status === "running")))
}

/** Streaming or running tool parts in assistant rounds the native loop already
 * completed; the active round's parallel tools are excluded. */
function hasStrandedFinishedRoundTool(messages: SessionMessageInfo[]): boolean {
  return messages.some((message) => message.type === "assistant" && message.time?.completed !== undefined
    && message.content.some((part) => part.type === "tool"
      && (part.state.status === "streaming" || part.state.status === "running")))
}

/** A finished round's tool still streaming or running once a later round
 * began: the loop feeds every tool result back before it continues, so the
 * terminal event was lost mid-execution. The settlement read that reconciles
 * it must not wait for the execution to end — later rounds keep its spinner
 * live, and a quickly following execution would suppress that repair.
 *
 * Re-reading is event-driven and bounded: an authoritative page that keeps
 * the tool running makes each later step boundary issue one further read,
 * never a loop — the daemon's own state is the progress guard. */
function reconcileStrandedRoundTools(instanceId: string, sessionId: string, transcript: TranscriptEntry): void {
  if (!isTranscriptCurrent(instanceId, sessionId, transcript)
    || transcript.needsAuthoritativeResync || transcript.resyncing) return
  // A settlement read already in flight against this reducer reconciles the
  // same rows; invalidating beneath it would only chain a duplicate fetch.
  // One started by a replaced reducer is abandoned with it and does not
  // suppress this demand.
  if (transcript.settlementReadPending && transcript.settlementReadEntry === transcript.entry) return
  if (!hasStrandedFinishedRoundTool(transcript.entry.data.session.message.list(sessionId))) return
  // Nothing invalidated the SDK's message key at a step boundary; a key an
  // earlier sync completed would make this read a no-op.
  transcript.entry.data.session.message.invalidate(sessionId)
  completeSettlementRead(instanceId, sessionId, transcript)
}

/** A `session.tool.called` whose newest matching part already settled. The
 * daemon never publishes `called` for a settled call (its runner dies on the
 * duplicate) and tool IDs are unique per step, so a `called` landing on a
 * completed or errored part is a stale re-delivery. */
function isStaleToolCalled(data: Data, event: OpenCodeEvent): boolean {
  const payload = (event as { data?: { sessionID?: unknown; assistantMessageID?: unknown; id?: unknown } }).data
  const sessionId = typeof payload?.sessionID === "string" ? payload.sessionID : undefined
  const messageId = typeof payload?.assistantMessageID === "string" ? payload.assistantMessageID : undefined
  const toolId = typeof payload?.id === "string" ? payload.id : undefined
  if (!sessionId || !messageId || !toolId) return false
  let row: SessionMessageInfo | undefined
  try {
    row = data.session.message.get(sessionId, messageId)
  } catch {
    return false
  }
  const content = (row as unknown as { content?: unknown } | undefined)?.content
  if (!Array.isArray(content)) return false
  const parts = content.filter((part): part is { type: string; id?: unknown; state?: { status?: unknown } } =>
    typeof part === "object" && part !== null && (part as { type?: unknown }).type === "tool")
  // Mirror the reducer's `findLast` targeting: only the newest part with the id.
  for (let index = parts.length - 1; index >= 0; index--) {
    const part = parts[index]
    if (part.id !== toolId) continue
    const status = part.state?.status
    return status === "completed" || status === "error"
  }
  return false
}

export function destroyOpenCodeData(instanceId: string, sessionId?: string): void {
  // The shared lifetime boundary for reducers, reconnect resets and instance
  // teardown: a coalesced frame holding this reducer's page must never publish
  // after the entry is gone (its guard cannot see a missing entry).
  cancelTranscriptProjections(instanceId, sessionId)
  if (sessionId !== undefined) {
    compactionDeltas.cancel(instanceId, sessionId)
    unobservedCompactions.delete(messageRevisionKey(instanceId, sessionId))
    const key = messageRevisionKey(instanceId, sessionId)
    const transcript = transcriptEntries.get(key)
    if (transcript) {
      invalidateTranscript(transcript)
      transcript.entry.dispose()
      transcriptEntries.delete(key)
    }
    // Payload lifetime is shorter than request authority: a pending native page
    // must never see a pre-mutation revision again after idle/eviction. These
    // scalar fences are released on deletion or a fenced instance-generation reset.
    fullDataRevisions.delete(key)
    instanceDataRevision(instanceId)[1]((current) => current + 1)
    return
  }
  compactionDeltas.clear(instanceId)
  for (const key of unobservedCompactions) {
    if (key.startsWith(`${instanceId}\0`)) unobservedCompactions.delete(key)
  }
  // Every destroy outside the reconnect handler (instance removal, client
  // replacement) forgets the observed daemon source.
  reconnect.forgetInstance(instanceId)
  instanceGenerations.set(instanceId, ++nextInstanceGeneration)
  entries.get(instanceId)?.dispose()
  entries.delete(instanceId)
  const prefix = `${instanceId}\0`
  for (const [key, transcript] of transcriptEntries) {
    if (!key.startsWith(prefix)) continue
    invalidateTranscript(transcript)
    transcript.entry.dispose()
    transcriptEntries.delete(key)
  }
  for (const key of messageRevisions.keys()) {
    if (key.startsWith(prefix)) messageRevisions.delete(key)
  }
  for (const key of fullDataRevisions.keys()) {
    if (key.startsWith(prefix)) fullDataRevisions.delete(key)
  }
  instanceDataRevision(instanceId)[1]((current) => current + 1)
  for (const key of mutationRevisions.keys()) {
    if (key.startsWith(prefix)) mutationRevisions.delete(key)
  }
}
