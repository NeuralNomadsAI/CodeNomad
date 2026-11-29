import { For, Index, Match, Show, Suspense, Switch, createEffect, createMemo, createSignal, lazy, onCleanup, untrack, type Accessor } from "solid-js"
import { ChevronRight, Copy, ExternalLink, FoldVertical, Layers3, Loader2, Trash2, XCircle } from "lucide-solid"
import MessageItem from "./message-item"
import SystemMessage from "./system-message"
import ShellMessageCard from "./shell-message"
import type { SessionInboxUser } from "@opencode/client"
import type { InstanceMessageStore } from "../stores/message-v2/instance-store"
import type { ClientPart, Message, MessageInfo, TextPart } from "../types/message"
import { isHiddenSyntheticTextPart, partHasRenderableText } from "../types/message"
import {
  buildRecordDisplayData,
  clearRecordDisplayCacheForInstance,
  markRecordPartSearchRevealed,
  MESSAGE_PART_REVEAL_STEP,
  revealHiddenRecordParts,
} from "../stores/message-v2/record-display-cache"
import type { MessageRecord } from "../stores/message-v2/types"
import { messageStoreBus } from "../stores/message-v2/bus"
import { ensureSessionAncestorsExpanded, sessions, selectSessionFromList } from "../stores/sessions"
import { selectInstanceTab } from "../stores/app-tabs"
import { openInstanceTabIds } from "../stores/app-tab-membership"
import { parseInstanceKey } from "../lib/backend-identity"
import { useI18n, type I18nContextValue } from "../lib/i18n"
import { captureBackendOperation } from "../lib/backend-operation"
import { withHotkey } from "../lib/hotkeys"
import { useSpeech } from "../lib/hooks/use-speech"
import { createFollowScroll } from "../lib/follow-scroll"
import { formatElapsedDuration, getPartEndedAt, getPartStartedAt, inferReasoningDurationMs } from "../lib/message-timing"
import { PartDuration } from "./part-duration"
import type { SessionSearchMatch } from "../lib/session-search"
import { applySearchHighlights, clearSearchHighlights, type SearchRevealRequest } from "./search-highlights"
import type { SearchHighlightQuery } from "../lib/ranked-search"
import type { AlignInTranscript } from "./search-highlight-ranges"
import { focusRevealedElement } from "./reveal-focus"
import { TranscriptAlignmentContext } from "./transcript-alignment"
import type { ActionOverflowMenuItem } from "./action-overflow-menu"
import { copyToClipboard } from "../lib/clipboard"
import SpeechActionButton from "./speech-action-button"
import type { VisibilityPreference } from "../stores/preferences"
import type { ToolState, ToolStateCompleted, ToolStateError, ToolStateRunning } from "../types/tool-state"
import {
  clearInstanceMessageRenderCaches,
  clearSessionMessageRenderCache,
  getSessionMessageRenderCache,
  peekSessionMessageRenderCache,
  purgeMessageRenderCache,
  extractReasoningTextForRender,
  extractWholeReasoningText,
  REASONING_RENDER_CHARACTER_LIMIT,
} from "../lib/message-render-cache"
import { STREAMING_INSTANT_RENDER_CHARACTER_LIMIT, STREAMING_RENDER_INTERVAL_MS } from "../lib/render-text-window"
import { createTextWindow, HiddenTextNotice } from "./hidden-text"
import type { RecordTextRevealTarget } from "../stores/message-v2/record-display-cache"
import { accountSessionTranscript } from "../stores/session-transcript-memory"
import { parseReasoningSummary } from "../lib/reasoning-summary"
import { assistantAgentMeta, assistantAgentMetaTooltip } from "../lib/assistant-meta"
import { getFormQueue } from "../stores/forms"
import { backgroundSession, deleteMessagePart, deleteTechnicalPartGroup } from "../stores/session-actions"
import { showAlertDialog } from "../stores/alerts"
import { resolveFormToolTarget } from "./form-request-tool-target"
import { Markdown } from "./markdown"
import { useTheme } from "../lib/theme"
import { groupTranscriptRows, isTechnicalGroupingVisiblePart, segmentExplorationItems, transcriptPartKind, sumMessageUsage, technicalPartKey, type TechnicalCleanupPart, type TranscriptTechnicalGroup } from "../lib/message-part-grouping"
import { MessageUsage } from "./message-usage"

const ASSISTANT_BORDER_COLOR = "var(--message-assistant-border)"
const BACKGROUNDABLE_TOOLS = new Set(["bash", "shell", "task", "subagent"])

const LazyToolCall = lazy(() => import("./tool-call"))

function ToolCallFallback() {
  return <div class="tool-call tool-call-loading" />
}

type ToolCallPart = Extract<ClientPart, { type: "tool" }>


function isToolStateRunning(state: ToolState | undefined): state is ToolStateRunning {
  return Boolean(state && state.status === "running")
}

function isToolStateCompleted(state: ToolState | undefined): state is ToolStateCompleted {
  return Boolean(state && state.status === "completed")
}

function isToolStateError(state: ToolState | undefined): state is ToolStateError {
  return Boolean(state && state.status === "error")
}

function isBackgroundableTool(part: ToolCallPart | undefined) {
  return Boolean(part && BACKGROUNDABLE_TOOLS.has(part.tool.toLowerCase()) && isToolStateRunning(part.state))
}

async function moveRunningWorkToBackground(instanceId: string, sessionId: string, t: I18nContextValue["t"]) {
  try {
    await backgroundSession(instanceId, sessionId)
  } catch {
    showAlertDialog(t("promptInput.background.error.message"), {
      title: t("promptInput.background.error.title"),
      variant: "error",
    })
  }
}

function extractTaskSessionId(state: ToolState | undefined): string {
  if (!state) return ""
  const metadata = (state as unknown as { metadata?: Record<string, unknown> }).metadata ?? {}
  const directId = metadata?.sessionId ?? metadata?.sessionID
  return typeof directId === "string" ? directId : ""
}

interface TaskSessionLocation {
  sessionId: string
  instanceId: string
  parentId: string | null
}

function findTaskSessionLocation(sessionId: string, preferredInstanceId?: string): TaskSessionLocation | null {
  if (!sessionId) return null

  if (preferredInstanceId && openInstanceTabIds().has(preferredInstanceId)) {
    const session = sessions().get(preferredInstanceId)?.get(sessionId)
    if (session) {
      return {
        sessionId: session.id,
        instanceId: preferredInstanceId,
        parentId: session.parentId ?? null,
      }
    }
  }

  const allSessions = sessions()
  for (const [instanceId, sessionMap] of allSessions) {
    if (!openInstanceTabIds().has(instanceId)
      || preferredInstanceId && parseInstanceKey(instanceId).backendId !== parseInstanceKey(preferredInstanceId).backendId) continue
    const session = sessionMap?.get(sessionId)
    if (session) {
      return {
        sessionId: session.id,
        instanceId,
        parentId: session.parentId ?? null,
      }
    }
  }
  return null
}

function navigateToTaskSession(location: TaskSessionLocation) {
  if (!openInstanceTabIds().has(location.instanceId)) return
  selectInstanceTab(location.instanceId)
  ensureSessionAncestorsExpanded(location.instanceId, location.sessionId)
  selectSessionFromList(location.instanceId, location.sessionId)
}

interface CachedBlockEntry {
  signature: string
  displayData: ReturnType<typeof buildRecordDisplayData>
  block: MessageDisplayBlock
  contentKeys: string[]
  toolKeys: string[]
}

export function clearSessionRenderCache(instanceId: string, sessionId: string) {
  clearSessionMessageRenderCache(instanceId, sessionId)
}

function clearMessageRenderCache(instanceId: string, sessionId: string, messageIds: readonly string[]) {
  const cache = peekSessionMessageRenderCache(instanceId, sessionId)
  if (!cache) return
  purgeMessageRenderCache(cache, messageIds)
  if (cache.messageBlocks.size === 0 && cache.messageItems.size === 0 && cache.toolItems.size === 0) {
    clearSessionMessageRenderCache(instanceId, sessionId)
  }
}

function clearInstanceCaches(instanceId: string) {
  clearRecordDisplayCacheForInstance(instanceId)
  clearInstanceMessageRenderCaches(instanceId)
}

messageStoreBus.onInstanceDestroyed(clearInstanceCaches)
messageStoreBus.onSessionCleared(clearSessionRenderCache)
messageStoreBus.onMessagesRemoved(clearMessageRenderCache)

interface ContentDisplayItem {
  type: "content"
  key: string
  messageId: string
  startPartId: string
  partIds: string[]
}

interface ToolDisplayItem {
  type: "tool"
  key: string
  messageId: string
  partId: string
}

interface MessageContentItemProps {
  instanceId: string
  sessionId: string
  store: () => InstanceMessageStore
  messageId: string
  startPartId: string
  partIds: string[]
  messageIndex: number
  onRevert?: (messageId: string) => void
  onFork?: (messageId?: string) => void
  pendingPrompt?: SessionInboxUser
  pendingPromptBusy?: boolean
  onPendingPromptDeliveryChange?: (item: SessionInboxUser) => void
  onPendingPromptEdit?: (item: SessionInboxUser) => void
  onPendingPromptRemove?: (item: SessionInboxUser) => void
  technicalCleanupParts: () => TechnicalCleanupPart[]
  onTechnicalCleanupHoverChange?: (hovered: boolean) => void
  usageVisibility: () => VisibilityPreference
  onContentRendered?: () => void
}

function isContentPartType(type: unknown): boolean {
  return type === "text" || type === "file" || type === "skill"
}

function isVisibleContentPart(part: ClientPart): boolean {
  if (!part || !isContentPartType((part as any).type)) return false
  if (isHiddenSyntheticTextPart(part)) return false
  return partHasRenderableText(part)
}

function MessageContentItem(props: MessageContentItemProps) {
  const record = createMemo(() => props.store().getMessage(props.messageId))
  const messageInfo = createMemo(() => props.store().getMessageInfo(props.messageId))

  const parts = createMemo<ClientPart[]>(() => {
    const current = record()
    if (!current) return []
    const resolved: ClientPart[] = []
    for (const partId of props.partIds) {
      const part = current.parts[partId]?.data
      if (!part) continue
      if (!isContentPartType((part as any).type)) continue
      resolved.push(part)
    }

    return resolved
  })

  const visibleParts = createMemo(() => parts().filter((part) => isVisibleContentPart(part)))

  const isFinalAssistantTextBlock = createMemo(() => {
    const current = record()
    if (current?.role !== "assistant") return false
    const lastTextPartId = [...current.partIds].reverse().find((partId) => {
      const part = current.parts[partId]?.data
      return part?.type === "text" && isVisibleContentPart(part)
    })
    return Boolean(lastTextPartId && visibleParts().some((part) => part.id === lastTextPartId))
  })

  // One token line under each agent message: its own usage plus that of every
  // message holding the tools and reasoning its "delete tools and reasoning"
  // selects. It renders inside this row, so it never moves the tools after it.
  const usage = createMemo(() => {
    const own = messageInfo()
    if (!own?.tokens || !isFinalAssistantTextBlock() || props.usageVisibility() === "hidden") return
    const ids = new Set([props.messageId, ...props.technicalCleanupParts().map((part) => part.messageId)])
    return sumMessageUsage(own, [...ids].map((id) => props.store().getMessageInfo(id)))
  })

  // A record's error renders once: in the row with its last displayed content,
  // or in the error-only placeholder row when it has no renderable content.
  const showsRecordError = createMemo(() => {
    const current = record()
    if (current?.role !== "assistant" || !messageInfo()?.error) return false
    const reversed = [...buildRecordDisplayData(props.instanceId, current).orderedParts].reverse()
    const last = reversed.find((part) => isVisibleContentPart(part)) ?? reversed.find((part) => isContentPartType(part.type))
    return Boolean(last?.id && props.partIds.includes(last.id))
  })

  const showAgentMeta = createMemo(() => {
    const current = record()
    if (!current) return false
    if (current.role !== "assistant") return false

    const currentParts = parts()
    if (visibleParts().length === 0) {
      return false
    }

    const ids = current.partIds
    const startIndex = ids.indexOf(props.startPartId)
    if (startIndex === -1) return false

    // Only show agent meta on the first content segment that contains renderable content.
    for (let idx = 0; idx < startIndex; idx++) {
      const partId = ids[idx]
      const part = current.parts[partId]?.data
      if (!part) continue
      if (!isContentPartType((part as any).type)) continue
        if (isVisibleContentPart(part)) {
          return false
        }
      }

    return true
  })

  return (
    <Show when={Boolean(record())}>
      <MessageItem
        record={record()!}
        messageInfo={messageInfo()}
        parts={visibleParts()}
        instanceId={props.instanceId}
        sessionId={props.sessionId}
        contentStartPartId={props.startPartId}
        showTechnicalCleanup={isFinalAssistantTextBlock()}
        showError={showsRecordError()}
        showAgentMeta={showAgentMeta()}
        onRevert={props.onRevert}
        onFork={props.onFork}
        pendingPrompt={props.pendingPrompt}
        pendingPromptBusy={props.pendingPromptBusy}
        onPendingPromptDeliveryChange={props.onPendingPromptDeliveryChange}
        onPendingPromptEdit={props.onPendingPromptEdit}
        onPendingPromptRemove={props.onPendingPromptRemove}
        technicalCleanupParts={props.technicalCleanupParts}
        onTechnicalCleanupHoverChange={props.onTechnicalCleanupHoverChange}
        onContentRendered={props.onContentRendered}
      />
      <Show when={usage()}>
        {(info) => (
          <MessageUsage messageInfo={info()} usageVisibility={props.usageVisibility()} borderColor={ASSISTANT_BORDER_COLOR}
            onContentRendered={props.onContentRendered} />
        )}
      </Show>
    </Show>
  )
}

interface ToolCallItemProps {
  instanceId: string
  sessionId: string
  isActive?: Accessor<boolean>
  store: () => InstanceMessageStore
  messageId: string
  partId: string
  onContentRendered?: () => void
}

function ToolCallItem(props: ToolCallItemProps) {
  const { t } = useI18n()
  const [deleting, setDeleting] = createSignal(false)
  const [deleteHovered, setDeleteHovered] = createSignal(false)

  const record = createMemo(() => props.store().getMessage(props.messageId))
  const messageInfo = createMemo(() => props.store().getMessageInfo(props.messageId))
  const partEntry = createMemo(() => record()?.parts?.[props.partId])

  const toolPart = createMemo(() => {
    const part = partEntry()?.data as ClientPart | undefined
    if (!part || part.type !== "tool") return undefined
    return part as ToolCallPart
  })

  const toolState = createMemo(() => toolPart()?.state as ToolState | undefined)
  const messageVersion = createMemo(() => record()?.revision ?? 0)
  const partVersion = createMemo(() => partEntry()?.revision ?? 0)

  const taskSessionId = createMemo(() => {
    const state = toolState()
    if (!state) return ""
    if (!(isToolStateRunning(state) || isToolStateCompleted(state) || isToolStateError(state))) {
      return ""
    }
    return extractTaskSessionId(state)
  })

  const taskLocation = createMemo(() => {
    const id = taskSessionId()
    if (!id) return null
    return findTaskSessionLocation(id, props.instanceId)
  })

  const goToTaskSession = () => {
    const location = taskLocation()
    if (!location) return
    navigateToTaskSession(location)
  }

  const handleDelete = async () => {
    const operation = captureBackendOperation(props.instanceId)
    if (!operation.current()) return
    if (deleting() || (record()?.status !== "complete" && record()?.status !== "error")) return
    setDeleting(true)
    try {
      await deleteMessagePart(props.instanceId, props.sessionId, props.messageId, props.partId)
    } catch (error) {
      if (!operation.current()) return
      showAlertDialog(t("messagePart.actions.deleteFailedMessage"), {
        title: t("messagePart.actions.deleteFailedTitle"),
        detail: error instanceof Error ? error.message : String(error),
        variant: "error",
      })
    } finally {
      setDeleting(false)
    }
  }

  // Not memoized: ToolCall memoizes the arrays that embed these items, once
  // for its header buttons and once for its overflow menu. Each call must
  // return fresh icon elements, because one DOM node cannot be in both places.
  const actionMenuItems = (): ActionOverflowMenuItem[] => {
    const items: ActionOverflowMenuItem[] = []

    if (taskSessionId()) {
      items.push({
        key: "go-to-session",
        label: t("messageBlock.tool.goToSession.label"),
        icon: <ExternalLink class="w-3.5 h-3.5" aria-hidden="true" />,
        disabled: !taskLocation(),
        onSelect: goToTaskSession,
      })
    }

    items.push({
      key: "delete-part",
      label: deleting() ? t("messagePart.actions.deleting") : t("messagePart.actions.delete"),
      icon: <Trash2 class="w-3.5 h-3.5" aria-hidden="true" />,
      disabled: deleting() || (record()?.status !== "complete" && record()?.status !== "error"),
      onMouseEnter: () => setDeleteHovered(true),
      onMouseLeave: () => setDeleteHovered(false),
      onSelect: handleDelete,
    })

    return items
  }

  return (
    <Show when={Boolean(toolPart())}>
      <div class="delete-hover-scope" data-delete-part-hover={deleteHovered() ? "true" : undefined}>
        <Suspense fallback={<ToolCallFallback />}>
          <LazyToolCall
            toolCall={toolPart()!}
            toolCallId={props.partId}
            messageId={props.messageId}
            messageVersion={messageVersion()}
            partVersion={partVersion()}
            instanceId={props.instanceId}
            sessionId={props.sessionId}
            isActive={props.isActive}
            onContentRendered={props.onContentRendered}
            headerAction={isBackgroundableTool(toolPart()) ? (
              <button
                type="button"
                class="tool-call-header-icon-button"
                onClick={(event) => {
                  event.stopPropagation()
                  void moveRunningWorkToBackground(props.instanceId, props.sessionId, t)
                }}
                aria-label={t("promptInput.background.title")}
                title={withHotkey(t("promptInput.background.title"), "session-background")}
              >
                <Layers3 class="w-3.5 h-3.5" aria-hidden="true" />
              </button>
            ) : undefined}
            headerMenuItems={actionMenuItems}
          />
        </Suspense>
      </div>
    </Show>
  )
}

interface ReasoningDisplayPart {
  part: ClientPart
  messageInfo?: MessageInfo
  durationMs?: number
  messageId: string
  partId: string
}

type ReasoningDisplayItem = {
  type: "reasoning"
  key: string
  parts: ReasoningDisplayPart[]
  completed: boolean
  showAgentMeta?: boolean
  defaultExpanded: boolean
  technicalGroup?: TranscriptTechnicalGroup
}

type ExplorationDisplayItem = {
  type: "exploration"
  kind: "exploration" | "shell"
  key: string
  tools: ToolDisplayItem[]
  completed: boolean
  technicalGroup?: TranscriptTechnicalGroup
}

type CompactionDisplayItem = {
  type: "compaction"
  key: string
  part: ClientPart
  messageInfo?: MessageInfo
  accentColor?: string
  messageId: string
  partId: string
}

type SystemDisplayItem = { type: "system"; key: string; part: Extract<ClientPart, { type: "system" }> }
type ShellDisplayItem = { type: "shell"; key: string; part: Extract<ClientPart, { type: "shell" }> }
type HiddenPartsDisplayItem = { type: "hidden-parts"; key: string; messageId: string; count: number; start: number }
type MessageBlockItem = ContentDisplayItem | ToolDisplayItem | ExplorationDisplayItem | ReasoningDisplayItem | CompactionDisplayItem | SystemDisplayItem | ShellDisplayItem | HiddenPartsDisplayItem

interface MessageDisplayBlock {
  messageId: string
  status: MessageRecord["status"]
  items: MessageBlockItem[]
  truncated: boolean
}

interface MessageBlockProps {
  messageId: string
  instanceId: string
  sessionId: string
  isActive?: Accessor<boolean>
  store: () => InstanceMessageStore
  messageIndex: number
  showThinking: () => boolean
  thinkingDefaultExpanded: () => boolean
  usageMetricsVisibility: () => VisibilityPreference
  systemMessagesVisibility?: () => VisibilityPreference
  toolGroupVisibility?: () => VisibilityPreference
  toolVisibility: (toolName: string) => VisibilityPreference
  onRevert?: (messageId: string) => void
  onFork?: (messageId?: string) => void
  pendingPrompt?: SessionInboxUser
  pendingPromptBusy?: boolean
  onPendingPromptDeliveryChange?: (item: SessionInboxUser) => void
  onPendingPromptEdit?: (item: SessionInboxUser) => void
  onPendingPromptRemove?: (item: SessionInboxUser) => void
  onContentRendered?: () => void
  searchQuery?: Accessor<SearchHighlightQuery>
  searchResultMessageIds?: Accessor<Set<string>>
  activeSearchMatch?: Accessor<SessionSearchMatch | null>
  /** The navigation's one-shot reveal of the active occurrence; mounting alone never reveals. */
  searchReveal?: Accessor<SearchRevealRequest | null>
  pendingFormToolTargets?: Accessor<ReadonlySet<string>>
  technicalGroupForPart?: (messageId: string, partId: string) => TranscriptTechnicalGroup | undefined
  technicalGroupingSignature?: Accessor<string>
  technicalCleanupParts?: (messageId: string, partId: string) => TechnicalCleanupPart[]
  technicalCleanupPartKeys?: Accessor<ReadonlySet<string>>
  onTechnicalCleanupHoverChange?: (messageId: string, partId: string, hovered: boolean) => void
  isTechnicalGroupExpanded?: (groupId: string, defaultExpanded: boolean) => boolean
  setTechnicalGroupExpanded?: (groupId: string, expanded: boolean) => void
  /**
   * Leaves bottom-following and holds `target` `viewportOffset` px below the
   * transcript top; used by hidden-part and search-occurrence reveals.
   */
  alignInTranscript?: AlignInTranscript
}

export default function MessageBlock(props: MessageBlockProps) {
  const { t } = useI18n()
  const record = createMemo(() => props.store().getMessage(props.messageId))
  const messageInfo = createMemo(() => props.store().getMessageInfo(props.messageId))
  const sessionCache = getSessionMessageRenderCache(props.instanceId, props.sessionId) as {
    messageItems: Map<string, ContentDisplayItem>
    toolItems: Map<string, ToolDisplayItem>
    messageBlocks: Map<string, CachedBlockEntry>
    releasedToolBodies: Set<string>
  }
  const [blockRef, setBlockRef] = createSignal<HTMLDivElement>()
  const [systemDisclosureRevision, setSystemDisclosureRevision] = createSignal(0)
  const isSearchResult = () => Boolean(props.searchResultMessageIds?.().has(props.messageId))
  const activeSearchMatch = () => props.activeSearchMatch?.() ?? null
  const isActiveSearchResult = () => activeSearchMatch()?.messageId === props.messageId
  const localPendingFormToolTargets = createMemo(() => new Set(getFormQueue(props.instanceId)
    .filter((form) => form.sessionID === props.sessionId)
    .flatMap((form) => {
      const target = resolveFormToolTarget(form, props.store())
      return target ? [technicalPartKey(target.messageId, target.partId)] : []
    })))
  const pendingFormToolTargets = () => props.pendingFormToolTargets?.() ?? localPendingFormToolTargets()
  const technicalCleanupPartKeys = () => props.technicalCleanupPartKeys?.() ?? new Set<string>()
  onCleanup(() => accountSessionTranscript(props.instanceId, props.sessionId))

  createEffect(() => {
    const query = props.searchQuery?.() ?? ""
    systemDisclosureRevision()
    const active = activeSearchMatch()
    const relevantActiveMatch = active?.messageId === props.messageId ? active : null
    const request = props.searchReveal?.()
    const reveal = relevantActiveMatch && request?.matchId === relevantActiveMatch.id ? request : undefined
    const current = record()
    if (current) void current.revision
    const element = blockRef()
    if (!element) return

    // The active match can land in text beyond a block's rendered window; reveal
    // its part wholesale so the highlight pass finds (and scrolls to) the hit.
    const activePartId = relevantActiveMatch
      ? relevantActiveMatch.partId ?? (relevantActiveMatch.partIndex !== undefined ? current?.partIds[relevantActiveMatch.partIndex] : undefined)
      : undefined
    if (activePartId) {
      markRecordPartSearchRevealed(props.instanceId, relevantActiveMatch!.messageId, activePartId)
    }

    const frame = requestAnimationFrame(() => applySearchHighlights(element, query, relevantActiveMatch, reveal, props.alignInTranscript))
    onCleanup(() => {
      cancelAnimationFrame(frame)
      clearSearchHighlights(element)
    })
  })

  const block = createMemo<MessageDisplayBlock | null>(() => {
    const current = record()
    if (!current) return null

    const messageInfoVersion = props.store().state.messageInfoVersion[current.id] ?? 0
    const groupTools = props.toolGroupVisibility?.() !== "hidden"

    const cacheSignature = [
      current.id,
      current.revision,
      messageInfoVersion,
      props.showThinking() ? 1 : 0,
      props.thinkingDefaultExpanded() ? 1 : 0,
      props.usageMetricsVisibility(),
      props.systemMessagesVisibility?.() ?? "hidden",
      groupTools,
      props.technicalGroupingSignature?.() ?? "",
    ].join("|")

    // Removing and rehydrating a record can reuse revision/info version zero.
    // Its display data is invalidated by the store on removal, so also bind
    // this derived cache to that identity, not just to the numeric signature.
    const displayData = buildRecordDisplayData(props.instanceId, current)
    const cachedBlock = sessionCache.messageBlocks.get(current.id)
    if (cachedBlock && cachedBlock.signature === cacheSignature && cachedBlock.displayData === displayData) {
      return cachedBlock.block
    }

    // Only capture info after cache check fails - ensures fresh data on version bump
    const info = untrack(messageInfo)

    const { orderedParts } = displayData
    const items: MessageBlockItem[] = []
    const blockContentKeys: string[] = []
    const blockToolKeys: string[] = []
    let agentMetaAttached = current.role !== "assistant"

    const pushContent = (parts: ClientPart[]) => {
      const startPartId = typeof (parts[0] as any)?.id === "string" ? ((parts[0] as any).id as string) : ""
      if (!startPartId) return

      if (!agentMetaAttached && parts.some((part) => partHasRenderableText(part))) {
        agentMetaAttached = true
      }

      const segmentKey = `${current.id}:content:${startPartId}`
      let cached = sessionCache.messageItems.get(segmentKey)
      const partIds = parts.flatMap((part) => typeof part.id === "string" ? [part.id] : [])
      // Index rows observe item identity, not mutations to this plain cached
      // object. Publish changed selections so appended/tail parts reach the row.
      if (!cached || cached.partIds.length !== partIds.length || cached.partIds.some((id, index) => id !== partIds[index])) {
        cached = {
          type: "content",
          key: segmentKey,
          messageId: current.id,
          startPartId,
          partIds,
        }
        sessionCache.messageItems.set(segmentKey, cached)
      }

      items.push(cached)
      blockContentKeys.push(segmentKey)
    }

    const toolItem = (part: ToolCallPart) => {
      const partId = part.id
      if (!partId) return
      const key = `${current.id}:${partId}`
      let item = sessionCache.toolItems.get(key)
      if (!item) {
        item = { type: "tool", key, messageId: current.id, partId }
        sessionCache.toolItems.set(key, item)
      }
      blockToolKeys.push(key)
      return item
    }

    const isDisplayPart = (part: ClientPart) => {
      if (!isTechnicalGroupingVisiblePart(part)) return false
      if (part.type !== "tool" || !props.technicalGroupForPart || props.toolVisibility(part.tool) !== "hidden") return true
      return Boolean(
        part.pendingPermission?.active
        || (part.id && props.store().getPermissionState(current.id, part.id)?.active)
        || (part.id && pendingFormToolTargets().has(technicalPartKey(current.id, part.id)))
      )
    }
    const shown = (parts: ClientPart[]) => parts.filter(isDisplayPart)
    // `null` marks omitted parts; no row spans them.
    const rows = groupTranscriptRows(displayData.hiddenCount > 0
      ? [...shown(orderedParts.slice(0, displayData.gapIndex)), null, ...shown(orderedParts.slice(displayData.gapIndex))]
      : shown(orderedParts), (part) => {
      const kind = transcriptPartKind(part, groupTools)
      if (kind === "content" || kind === "part") return { kind }
      const partId = typeof part.id === "string" ? part.id : ""
      return { kind, groupId: partId ? props.technicalGroupForPart?.(current.id, partId)?.id : undefined }
    })

    rows.forEach((group, groupIndex) => {
      if (!group) {
        items.push({
          type: "hidden-parts", key: `${current.id}:hidden-parts`, messageId: current.id,
          count: displayData.hiddenCount, start: displayData.hiddenStart,
        })
        return
      }
      if (group.kind === "content") {
        pushContent(group.items)
        return
      }
      if (group.kind === "exploration" || group.kind === "shell") {
        const tools = group.items.flatMap((part) => {
          const item = toolItem(part as ToolCallPart)
          return item ? [item] : []
        })
        if (tools.length > 0) {
          const technicalGroup = group.groupId ? props.technicalGroupForPart?.(current.id, tools[0].partId) : undefined
          items.push({
            type: "exploration",
            kind: group.kind,
            key: `${tools[0].key}:${group.kind}`,
            tools,
            completed: technicalGroup?.completed ?? (groupIndex < rows.length - 1 || current.status === "complete" || current.status === "error"),
            technicalGroup,
          })
        }
        return
      }

      if (group.kind === "reasoning") {
        if (props.showThinking()) {
          const reasoningParts = group.items.flatMap((part) => {
            const partId = part.id ?? ""
            return partId ? [{
              part,
              messageInfo: info,
              durationMs: inferReasoningDurationMs(orderedParts, part, info, current.status),
              messageId: current.id,
              partId,
            }] : []
          })
          if (reasoningParts.length > 0) {
            const technicalGroup = group.groupId ? props.technicalGroupForPart?.(current.id, reasoningParts[0].partId) : undefined
            const showAgentMeta = current.role === "assistant" && !agentMetaAttached
            if (showAgentMeta) agentMetaAttached = true
            items.push({
              type: "reasoning",
              key: `${current.id}:${reasoningParts[0].partId}:reasoning`,
              parts: reasoningParts,
              completed: technicalGroup?.completed ?? (groupIndex < rows.length - 1 || current.status === "complete" || current.status === "error"),
              showAgentMeta,
              defaultExpanded: props.thinkingDefaultExpanded(),
              technicalGroup,
            })
          }
        }
        return
      }

      const part = group.item
      const partIndex = orderedParts.indexOf(part)
      if (part.type === "system") {
        if (props.systemMessagesVisibility?.() && props.systemMessagesVisibility() !== "hidden") {
          items.push({ type: "system", key: `${current.id}:system`, part })
        }
        return
      }
      if (part.type === "shell") {
        items.push({ type: "shell", key: `${current.id}:shell`, part })
        return
      }
      if (part.type === "tool") {
        const item = toolItem(part as ToolCallPart)
        if (item) items.push(item)
        return
      }

      if (part.type === "compaction") {
        const partId = part.id ?? ""
        const key = `${current.id}:${partId || partIndex}:compaction`
        items.push({
          type: "compaction",
          key,
          part,
          messageInfo: info,
          accentColor: "var(--session-status-compacting-fg)",
          messageId: current.id,
          partId,
        })
      }
    })

    // Error-only records (a failed step or a run that failed outside model steps)
    // have no renderable part; keep one content row so their error is shown.
    if (blockContentKeys.length === 0 && info?.role === "assistant" && info.error) {
      const placeholder = orderedParts.find((part) => typeof part.id === "string" && part.type === "text")
      if (placeholder) pushContent([placeholder])
    }

    const resultBlock: MessageDisplayBlock = { messageId: current.id, status: current.status, items, truncated: displayData.hiddenCount > 0 }
    sessionCache.messageBlocks.set(current.id, {
      signature: cacheSignature,
      displayData,
      block: resultBlock,
      contentKeys: blockContentKeys.slice(),
      toolKeys: blockToolKeys.slice(),
    })
    accountSessionTranscript(props.instanceId, props.sessionId)

    const messagePrefix = `${current.id}:`
    for (const [key] of sessionCache.messageItems) {
      if (key.startsWith(messagePrefix) && !blockContentKeys.includes(key)) {
        sessionCache.messageItems.delete(key)
      }
    }
    for (const [key] of sessionCache.toolItems) {
      if (key.startsWith(messagePrefix) && !blockToolKeys.includes(key)) {
        sessionCache.toolItems.delete(key)
      }
    }

    return resultBlock
  })

  const isToolDisplayItemVisible = (item: ToolDisplayItem) => {
    const part = props.store().getMessage(item.messageId)?.parts[item.partId]?.data
    if (part?.type !== "tool" || props.toolVisibility(part.tool || "") !== "hidden") return true
    if (
      part.pendingPermission?.active ||
      props.store().getPermissionState(item.messageId, item.partId)?.active
    ) return true
    return pendingFormToolTargets().has(`${item.messageId}:${item.partId}`)
  }

  const technicalGroupStartsHere = (group: TranscriptTechnicalGroup | undefined) => !group || group.parts[0]?.messageId === props.messageId
  const technicalGroupTools = (group: TranscriptTechnicalGroup | undefined) => group?.parts.flatMap((item) => item.part.type === "tool"
    ? [{ type: "tool" as const, key: technicalPartKey(item.messageId, item.partId), messageId: item.messageId, partId: item.partId }]
    : []) ?? []
  const technicalGroupReasoning = (group: TranscriptTechnicalGroup | undefined) => group?.parts.flatMap((item) => {
    if (item.part.type !== "reasoning") return []
    const sourceRecord = props.store().getMessage(item.messageId)
    const sourceInfo = props.store().getMessageInfo(item.messageId)
    const orderedParts = sourceRecord ? buildRecordDisplayData(props.instanceId, sourceRecord).orderedParts : []
    return [{
      part: item.part,
      messageInfo: sourceInfo,
      durationMs: inferReasoningDurationMs(orderedParts, item.part, sourceInfo, sourceRecord?.status),
      messageId: item.messageId,
      partId: item.partId,
    }]
  }) ?? []

  const isDisplayItemVisible = (item: MessageBlockItem) => {
    if (item.type === "tool") return isToolDisplayItemVisible(item)
    if (item.type === "exploration") return (item.technicalGroup ? technicalGroupTools(item.technicalGroup) : item.tools).some(isToolDisplayItemVisible)
    return true
  }

  // Reveal in place: keep the reveal point where it was activated and move keyboard
  // focus there, since the placeholder unmounts or ends up below the revealed parts.
  const revealInPlace = (button: HTMLButtonElement, item: HiddenPartsDisplayItem) => {
    const revealCount = Math.min(item.count, MESSAGE_PART_REVEAL_STEP)
    const revealedIds = props.store().getMessage(item.messageId)?.partIds.slice(item.start, item.start + revealCount) ?? []
    const stream = button.closest<HTMLElement>(".message-stream")
    const activationTop = button.getBoundingClientRect().top
    const hadFocus = document.activeElement === button
    revealHiddenRecordParts(props.instanceId, item.messageId)
    requestAnimationFrame(() => {
      const element = blockRef()
      if (!element) return
      // Revealed parts may merge into an earlier row or a collapsed group that renders
      // no member elements; group roots list their members for this lookup. A rendered
      // member wins over its group so an expanded group does not focus its header.
      const found = revealedIds.reduce<HTMLElement | null>((match, partId) => {
        if (match) return match
        const id = CSS.escape(partId)
        return element.querySelector<HTMLElement>(`[data-part-id="${id}"]`)
          ?? element.querySelector<HTMLElement>(`[data-group-part-ids~="${id}"]`)
      }, null)
      const groupToggle = found?.matches("[data-group-part-ids]")
        ? found.querySelector<HTMLElement>(".message-technical-group-toggle")
        : null
      const revealPoint = groupToggle ?? found
      // The virtualizer and bottom-following keep the message end fixed while a partly
      // scrolled row grows, which can push the revealed parts far above the viewport.
      if (revealPoint && stream?.isConnected) {
        props.alignInTranscript?.(revealPoint, activationTop - stream.getBoundingClientRect().top)
      }
      if (!hadFocus) return
      // Respect focus moved elsewhere meanwhile. The clicked button may stay mounted when
      // revealed parts merge into the row above it, so it does not mark the reveal point.
      const active = document.activeElement
      if (active && active !== document.body && active !== button) return
      // Nothing revealed rendered (hidden tools/thinking): stay at the next placeholder if any.
      const target = revealPoint ?? element.querySelector<HTMLElement>(".message-hidden-parts-button") ?? element
      if (target === groupToggle || target.matches(".message-hidden-parts-button")) {
        target.focus({ preventScroll: true })
        return
      }
      focusRevealedElement(target)
    })
  }

  const visibleItemKeys = createMemo(() => new Set((block()?.items ?? [])
    .filter(isDisplayItemVisible)
    .map((item) => item.key)))
  const alignInTranscript: AlignInTranscript = (target, viewportOffset) => props.alignInTranscript?.(target, viewportOffset)
  return (
    <TranscriptAlignmentContext.Provider value={alignInTranscript}>
    <Show when={block()}>
      {(resolvedBlock) => (
        <Show when={resolvedBlock().truncated || resolvedBlock().items.some(isDisplayItemVisible)}>
          <div
            ref={(element) => {
              setBlockRef(element)
              onCleanup(() => setBlockRef(undefined))
            }}
            class="message-stream-block"
            data-message-id={resolvedBlock().messageId}
            data-search-result={isSearchResult() ? "true" : undefined}
            data-search-active={isActiveSearchResult() ? "true" : undefined}
          >
            <Index each={resolvedBlock().items}>
              {(item) => (
              <Switch>
                <Match when={item().type === "content"}>
                  <MessageContentItem
                    instanceId={props.instanceId}
                    sessionId={props.sessionId}
                    store={props.store}
                    messageId={(item() as ContentDisplayItem).messageId}
                    startPartId={(item() as ContentDisplayItem).startPartId}
                    partIds={(item() as ContentDisplayItem).partIds}
                    messageIndex={props.messageIndex}
                    onRevert={props.onRevert}
                    onFork={props.onFork}
                    pendingPrompt={props.pendingPrompt}
                    pendingPromptBusy={props.pendingPromptBusy}
                    onPendingPromptDeliveryChange={props.onPendingPromptDeliveryChange}
                    onPendingPromptEdit={props.onPendingPromptEdit}
                    onPendingPromptRemove={props.onPendingPromptRemove}
                    technicalCleanupParts={() => props.technicalCleanupParts?.(
                      (item() as ContentDisplayItem).messageId,
                      (item() as ContentDisplayItem).startPartId,
                    ) ?? []}
                    onTechnicalCleanupHoverChange={(hovered) => props.onTechnicalCleanupHoverChange?.(
                      (item() as ContentDisplayItem).messageId,
                      (item() as ContentDisplayItem).startPartId,
                      hovered,
                    )}
                    usageVisibility={props.usageMetricsVisibility}
                    onContentRendered={props.onContentRendered}
                  />
                </Match>
                <Match when={item().type === "tool"}>
                  <Show keyed when={visibleItemKeys().has((item() as ToolDisplayItem).key) && item() as ToolDisplayItem}>
                    {tool => (
                      <div
                        class="tool-call-message"
                        data-key={tool.key}
                        data-part-id={tool.partId}
                        data-delete-technical-selected={technicalCleanupPartKeys().has(tool.key) ? "true" : undefined}
                      >
                        <ToolCallItem
                          instanceId={props.instanceId}
                          sessionId={props.sessionId}
                          isActive={props.isActive}
                          store={props.store}
                          messageId={tool.messageId}
                          partId={tool.partId}
                          onContentRendered={props.onContentRendered}
                        />
                      </div>
                    )}
                  </Show>
                </Match>
                <Match when={item().type === "exploration"}>
                  <Show when={visibleItemKeys().has((item() as ExplorationDisplayItem).key)}>
                    <ExplorationGroup
                      kind={(item() as ExplorationDisplayItem).kind}
                      tools={(item() as ExplorationDisplayItem).tools.filter(isToolDisplayItemVisible)}
                      summaryTools={(item() as ExplorationDisplayItem).technicalGroup
                        ? technicalGroupTools((item() as ExplorationDisplayItem).technicalGroup).filter(isToolDisplayItemVisible)
                        : undefined}
                      completed={(item() as ExplorationDisplayItem).completed}
                      instanceId={props.instanceId}
                      sessionId={props.sessionId}
                      isActive={props.isActive}
                      store={props.store}
                      pendingFormToolTargets={pendingFormToolTargets()}
                      activePartId={activeSearchMatch()?.partId}
                      showHeader={technicalGroupStartsHere((item() as ExplorationDisplayItem).technicalGroup)}
                      expanded={(item() as ExplorationDisplayItem).technicalGroup
                        ? () => props.isTechnicalGroupExpanded?.((item() as ExplorationDisplayItem).technicalGroup!.id, props.toolGroupVisibility?.() === "expanded") ?? false
                        : undefined}
                      onExpandedChange={(item() as ExplorationDisplayItem).technicalGroup
                        ? (expanded) => props.setTechnicalGroupExpanded?.((item() as ExplorationDisplayItem).technicalGroup!.id, expanded)
                        : undefined}
                      technicalCleanupPartKeys={technicalCleanupPartKeys}
                      onContentRendered={props.onContentRendered}
                    />
                  </Show>
                </Match>
                <Match when={item().type === "system"}>
                  <SystemMessage part={(item() as SystemDisplayItem).part} visibility={props.systemMessagesVisibility?.() ?? "hidden"}
                    activeSearchMatch={isActiveSearchResult()}
                    onDisclosureChange={() => setSystemDisclosureRevision(value => value + 1)} />
                </Match>
                <Match when={item().type === "shell"}>
                  <div class="tool-call-message" data-key={(item() as ShellDisplayItem).key} data-part-id={(item() as ShellDisplayItem).part.id}>
                    <ShellMessageCard part={(item() as ShellDisplayItem).part}
                      instanceId={props.instanceId}
                      sessionId={props.sessionId}
                      messageId={resolvedBlock().messageId}
                      isActive={props.isActive}
                      onContentRendered={props.onContentRendered} />
                  </div>
                </Match>
                <Match when={item().type === "compaction"}>
                  <CompactionCard
                    part={(item() as CompactionDisplayItem).part}
                    messageInfo={(item() as CompactionDisplayItem).messageInfo}
                    status={resolvedBlock().status}
                    borderColor={(item() as CompactionDisplayItem).accentColor}
                    instanceId={props.instanceId}
                    sessionId={props.sessionId}
                    messageId={(item() as CompactionDisplayItem).messageId}
                    onContentRendered={props.onContentRendered}
                  />
                </Match>
                <Match when={item().type === "reasoning"}>
                  <ReasoningGroupCard
                    parts={(item() as ReasoningDisplayItem).parts}
                    summaryParts={(item() as ReasoningDisplayItem).technicalGroup
                      ? technicalGroupReasoning((item() as ReasoningDisplayItem).technicalGroup)
                      : undefined}
                    completed={(item() as ReasoningDisplayItem).completed}
                    instanceId={props.instanceId}
                    sessionId={props.sessionId}
                    status={resolvedBlock().status}
                    showAgentMeta={(item() as ReasoningDisplayItem).showAgentMeta}
                    defaultExpanded={(item() as ReasoningDisplayItem).defaultExpanded}
                    activePartId={activeSearchMatch()?.partId}
                    showHeader={technicalGroupStartsHere((item() as ReasoningDisplayItem).technicalGroup)}
                    expanded={(item() as ReasoningDisplayItem).technicalGroup
                      ? () => props.isTechnicalGroupExpanded?.(
                          (item() as ReasoningDisplayItem).technicalGroup!.id,
                          (item() as ReasoningDisplayItem).defaultExpanded,
                        ) ?? false
                      : undefined}
                    onExpandedChange={(item() as ReasoningDisplayItem).technicalGroup
                      ? (expanded) => props.setTechnicalGroupExpanded?.((item() as ReasoningDisplayItem).technicalGroup!.id, expanded)
                      : undefined}
                    technicalCleanupPartKeys={technicalCleanupPartKeys}
                  />
                </Match>
                <Match when={item().type === "hidden-parts"}>
                  <div class="message-hidden-parts">
                    <span class="message-hidden-parts-label">
                      {t((item() as HiddenPartsDisplayItem).count === 1 ? "messageBlock.hiddenParts.one" : "messageBlock.hiddenParts.other", {
                        count: (item() as HiddenPartsDisplayItem).count,
                      })}
                    </span>
                    <button
                      type="button"
                      class="button-secondary message-hidden-parts-button"
                      onClick={(event) => revealInPlace(event.currentTarget, item() as HiddenPartsDisplayItem)}
                    >
                      {t("messageBlock.hiddenParts.show", {
                        count: Math.min((item() as HiddenPartsDisplayItem).count, MESSAGE_PART_REVEAL_STEP),
                      })}
                    </button>
                  </div>
                </Match>
              </Switch>
              )}
            </Index>
          </div>
        </Show>
      )}
    </Show>
    </TranscriptAlignmentContext.Provider>
  )
}

interface ExplorationGroupProps {
  kind: "exploration" | "shell"
  tools: ToolDisplayItem[]
  summaryTools?: ToolDisplayItem[]
  completed: boolean
  instanceId: string
  sessionId: string
  isActive?: Accessor<boolean>
  store: () => InstanceMessageStore
  pendingFormToolTargets: ReadonlySet<string>
  activePartId?: string
  showHeader?: boolean
  expanded?: Accessor<boolean>
  onExpandedChange?: (expanded: boolean) => void
  technicalCleanupPartKeys: Accessor<ReadonlySet<string>>
  onContentRendered?: () => void
}

function ExplorationGroup(props: ExplorationGroupProps) {
  const { t } = useI18n()
  const [localExpanded, setLocalExpanded] = createSignal(new Set<string>())
  const [deletingGroup, setDeletingGroup] = createSignal(false)
  const [deleteGroupHovered, setDeleteGroupHovered] = createSignal(false)

  const isPending = (item: ToolDisplayItem) => {
    const part = props.store().getMessage(item.messageId)?.parts[item.partId]?.data
    return Boolean(
      part?.pendingPermission?.active ||
      props.store().getPermissionState(item.messageId, item.partId)?.active ||
      props.pendingFormToolTargets.has(`${item.messageId}:${item.partId}`),
    )
  }
  const segments = createMemo(() => segmentExplorationItems(props.tools, isPending))
  const completed = (items: ToolDisplayItem[]) => props.completed || items.every((item) => {
    const part = props.store().getMessage(item.messageId)?.parts[item.partId]?.data
    const status = part?.type === "tool" ? part.state?.status : undefined
    return status === "completed" || status === "error"
  })
  const label = (items: ToolDisplayItem[]) => {
    if (props.kind === "shell") {
      return t(completed(items) ? "messageBlock.shell.completed" : "messageBlock.shell.active", { count: String(items.length) })
    }
    const counts = items.reduce((result, item) => {
      const part = props.store().getMessage(item.messageId)?.parts[item.partId]?.data
      const name = part?.type === "tool" && part.tool.toLowerCase() === "read" ? "read" : "search"
      result[name] += 1
      return result
    }, { read: 0, search: 0 })
    const names = (["read", "search"] as const).flatMap((name) => counts[name] > 0
      ? [t(`messageBlock.exploration.${name}.${counts[name] === 1 ? "one" : "other"}`, { count: String(counts[name]) })]
      : [])
    return t(completed(items) ? "messageBlock.exploration.completed" : "messageBlock.exploration.active", { tools: names.join(", ") })
  }

  const expanded = (key: string) => props.expanded?.() ?? localExpanded().has(key)
  const setExpanded = (key: string, value: boolean) => {
    if (props.onExpandedChange) {
      props.onExpandedChange(value)
      return
    }
    setLocalExpanded((current) => {
      const next = new Set(current)
      if (value) next.add(key)
      else next.delete(key)
      return next
    })
  }
  const toggle = (key: string) => setExpanded(key, !expanded(key))
  const groupTools = () => props.summaryTools ?? props.tools
  const canBackgroundGroup = () => props.kind === "shell" && groupTools().some((item) => {
    const part = props.store().getMessage(item.messageId)?.parts[item.partId]?.data
    return part?.type === "tool" && isBackgroundableTool(part)
  })
  const canDeleteGroup = () => props.completed && groupTools().length > 1 && groupTools().every((item) => {
    const status = props.store().getMessage(item.messageId)?.status
    return status === "complete" || status === "error"
  })
  const handleDeleteGroup = async () => {
    const operation = captureBackendOperation(props.instanceId)
    if (!operation.current()) return
    if (deletingGroup() || !canDeleteGroup()) return
    setDeletingGroup(true)
    try {
      await deleteTechnicalPartGroup(props.instanceId, props.sessionId, groupTools())
    } catch (error) {
      if (!operation.current()) return
      showAlertDialog(t("messagePart.actions.deleteFailedMessage"), {
        title: t("messagePart.actions.deleteFailedTitle"),
        detail: error instanceof Error ? error.message : String(error),
        variant: "error",
      })
    } finally {
      setDeletingGroup(false)
    }
  }

  createEffect(() => {
    const segment = segments().find((item) => item.kind === "group" && item.items.some((tool) => tool.partId === props.activePartId))
    const key = segment?.kind === "group" ? segment.items[0]?.key : undefined
    if (key && !expanded(key)) setExpanded(key, true)
  })

  const renderTool = (item: ToolDisplayItem) => (
    <div
      class="tool-call-message"
      data-key={item.key}
      data-part-id={item.partId}
      data-delete-technical-selected={props.technicalCleanupPartKeys().has(item.key) ? "true" : undefined}
    >
      <ToolCallItem
        instanceId={props.instanceId}
        sessionId={props.sessionId}
        isActive={props.isActive}
        store={props.store}
        messageId={item.messageId}
        partId={item.partId}
        onContentRendered={props.onContentRendered}
      />
    </div>
  )
  const singleton = () => (props.summaryTools ?? props.tools).length <= 1

  return (
    <Show when={!singleton()} fallback={<For each={props.tools}>{renderTool}</For>}>
    <div
      class="message-technical-group message-exploration-group"
      data-group-part-ids={props.tools.map((item) => item.partId).join(" ")}
      data-delete-technical-selected={deleteGroupHovered() || groupTools().some((item) => props.technicalCleanupPartKeys().has(item.key)) ? "true" : undefined}
    >
      <Show when={props.showHeader !== false && props.summaryTools?.length}>
        <div class="message-technical-group-header tool-call-header">
          <button
            type="button"
            class="message-technical-group-toggle tool-call-header-toggle"
            aria-expanded={expanded(props.summaryTools![0].key)}
            onClick={() => toggle(props.summaryTools![0].key)}
          >
            <ChevronRight class="message-technical-group-disclosure disclosure-chevron" aria-hidden="true" />
            <Show when={!completed(props.summaryTools!)}><span class="inline-flex animate-spin"><Loader2 class="message-technical-group-spinner w-3.5 h-3.5" aria-hidden="true" /></span></Show>
            <span class="message-technical-group-title">{label(props.summaryTools!)}</span>
          </button>
          <Show when={canBackgroundGroup()}>
            <button
              type="button"
              class="tool-call-header-icon-button"
              onClick={(event) => {
                event.stopPropagation()
                void moveRunningWorkToBackground(props.instanceId, props.sessionId, t)
              }}
              aria-label={t("promptInput.background.title")}
              title={withHotkey(t("promptInput.background.title"), "session-background")}
            >
              <Layers3 class="w-3.5 h-3.5" aria-hidden="true" />
            </button>
          </Show>
          <Show when={!expanded(props.summaryTools![0].key) && canDeleteGroup()}>
            <button
              type="button"
              class="tool-call-header-icon-button"
              disabled={deletingGroup()}
              onMouseEnter={() => setDeleteGroupHovered(true)}
              onMouseLeave={() => setDeleteGroupHovered(false)}
              onClick={(event) => { event.stopPropagation(); void handleDeleteGroup() }}
              aria-label={deletingGroup() ? t("messagePart.actions.deleting") : t("messagePart.actions.delete")}
              title={deletingGroup() ? t("messagePart.actions.deleting") : t("messagePart.actions.delete")}
            >
              <Trash2 class="w-3.5 h-3.5" aria-hidden="true" />
            </button>
          </Show>
        </div>
      </Show>
      <For each={segments()}>{(segment) => segment.kind === "pending"
        ? renderTool(segment.item)
        : (() => {
          const key = segment.items[0].key
          return <>
            <Show when={props.showHeader !== false && !props.summaryTools}>
              <button
                type="button"
                class="message-technical-group-toggle"
                aria-expanded={expanded(key)}
                onClick={() => toggle(key)}
              >
                <ChevronRight class="message-technical-group-disclosure disclosure-chevron" aria-hidden="true" />
                <Show when={!completed(props.summaryTools ?? segment.items)}><span class="inline-flex animate-spin"><Loader2 class="message-technical-group-spinner w-3.5 h-3.5" aria-hidden="true" /></span></Show>
                <span class="message-technical-group-title">{label(props.summaryTools ?? segment.items)}</span>
              </button>
            </Show>
            <Show when={expanded(key)}>
              <div class="message-technical-group-parts">
                <For each={segment.items}>{renderTool}</For>
              </div>
            </Show>
          </>
        })()
      }</For>
    </div>
    </Show>
  )
}

interface CompactionCardProps {
  part: ClientPart
  messageInfo?: MessageInfo
  status: Message["status"]
  borderColor?: string
  instanceId: string
  sessionId: string
  messageId: string
  onContentRendered?: () => void
}

function CompactionCard(props: CompactionCardProps) {
  const { t } = useI18n()
  const { isDark } = useTheme()
  const isAuto = () => Boolean((props.part as any)?.auto)
  const isRunning = () => props.status === "sent" || props.status === "streaming"
  const isFailed = () => props.status === "error"
  const label = () => isRunning()
    ? t("sessionList.status.compacting")
    : isFailed()
      ? t("commands.compactSession.alert.title")
      : isAuto()
        ? t("messageBlock.compaction.autoLabel")
        : t("messageBlock.compaction.manualLabel")
  const borderColor = () => props.borderColor ?? "var(--session-status-compacting-fg)"
  const content = () => typeof (props.part as any)?.text === "string" ? (props.part as any).text.trim() : ""
  const markdownPart = createMemo<TextPart>(() => ({
    id: `${props.messageId}-compaction-summary`,
    type: "text",
    text: content(),
  }))

  const containerClass = () =>
    `message-compaction-card ${isAuto() ? "message-compaction-card--auto" : "message-compaction-card--manual"}${isFailed() ? " message-compaction-card--failed" : ""}`

  return (
    <div
      class={`delete-hover-scope ${containerClass()} relative`}
      style={{ "border-left": `1px solid ${borderColor()}` }}
      role={isFailed() ? "alert" : "status"}
      aria-label={t("messageBlock.compaction.ariaLabel")}
    >
      <div class="message-compaction-row">
        <Show when={!isRunning()} fallback={<span class="inline-flex animate-spin"><Loader2 class="message-compaction-icon w-4 h-4" aria-hidden="true" /></span>}>
          <Show when={!isFailed()} fallback={<XCircle class="message-compaction-icon w-4 h-4" aria-hidden="true" />}>
            <FoldVertical class="message-compaction-icon w-4 h-4" aria-hidden="true" />
          </Show>
        </Show>
        <span class="message-compaction-label">{label()}</span>
      </div>
      <Show when={content()}>
        <div class="message-compaction-content">
          <Markdown
            part={markdownPart()}
            instanceId={props.instanceId}
            sessionId={props.sessionId}
            isDark={isDark()}
            size="tight"
            escapeRawHtml
            revealTarget={{ instanceId: props.instanceId, messageId: props.messageId, partId: String((props.part as any)?.id ?? "compaction"), section: "compaction" }}
            onRendered={props.onContentRendered}
          />
        </div>
      </Show>
    </div>
  )
}

function getReasoningText(part: ClientPart) {
  return part.type === "reasoning" && part.text.trim() ? part.text : ""
}

function reasoningDurationTitle(t: I18nContextValue["t"], durationMs?: number) {
  // Like the header duration, sub-second steps show no duration.
  if (typeof durationMs !== "number" || !Number.isFinite(durationMs) || durationMs < 1000) {
    return t("messageBlock.reasoning.thoughtsFallback")
  }
  const seconds = Math.max(1, Math.round(durationMs / 1000))
  if (seconds < 60) return t(`messageBlock.reasoning.thoughtFor.seconds.${seconds === 1 ? "one" : "other"}`, { count: String(seconds) })
  // Whole units elapsed, like the header duration ("1m 30s" → "1 minute").
  const minutes = Math.floor(seconds / 60)
  if (minutes < 60) return t(`messageBlock.reasoning.thoughtFor.minutes.${minutes === 1 ? "one" : "other"}`, { count: String(minutes) })
  const hours = Math.floor(minutes / 60)
  return t(`messageBlock.reasoning.thoughtFor.hours.${hours === 1 ? "one" : "other"}`, { count: String(hours) })
}

function ReasoningGroupCard(props: {
  parts: ReasoningDisplayPart[]
  summaryParts?: ReasoningDisplayPart[]
  completed: boolean
  instanceId: string
  sessionId: string
  status: MessageRecord["status"]
  showAgentMeta?: boolean
  defaultExpanded?: boolean
  activePartId?: string
  showHeader?: boolean
  expanded?: Accessor<boolean>
  onExpandedChange?: (expanded: boolean) => void
  technicalCleanupPartKeys: Accessor<ReadonlySet<string>>
}) {
  const { t, locale } = useI18n()
  const [localExpanded, setLocalExpanded] = createSignal(Boolean(props.defaultExpanded))
  const [deletingGroup, setDeletingGroup] = createSignal(false)
  const [deleteGroupHovered, setDeleteGroupHovered] = createSignal(false)
  const expanded = () => props.expanded?.() ?? localExpanded()
  const setExpanded = (value: boolean) => props.onExpandedChange ? props.onExpandedChange(value) : setLocalExpanded(value)
  const summaryParts = () => props.summaryParts ?? props.parts
  const agentMeta = () => assistantAgentMeta(props.instanceId, props.parts[0]?.messageInfo)
  const agentMetaTooltip = () => assistantAgentMetaTooltip(props.instanceId, props.parts[0]?.messageInfo)
  /** The group header carries the meta itself, so its cards must not repeat it. */
  const headerShowsMeta = () => summaryParts().length > 1 && props.showHeader !== false && Boolean(props.showAgentMeta)
  const totalDuration = createMemo(() => summaryParts().reduce((total, item) => total + (item.durationMs ?? 0), 0))
  const latestTitle = createMemo(() => {
    const latest = summaryParts().at(-1)
    return latest ? parseReasoningSummary(getReasoningText(latest.part)).title ?? "" : ""
  })
  const canDeleteGroup = () => props.completed && summaryParts().length > 1 && summaryParts().every((item) => {
    const status = messageStoreBus.getOrCreate(props.instanceId).getMessage(item.messageId)?.status
    return status === "complete" || status === "error"
  })
  const handleDeleteGroup = async () => {
    if (deletingGroup() || !canDeleteGroup()) return
    const operation = captureBackendOperation(props.instanceId)
    if (!operation.current()) return
    setDeletingGroup(true)
    try {
      await deleteTechnicalPartGroup(props.instanceId, props.sessionId, summaryParts())
    } catch (error) {
      if (!operation.current()) return
      showAlertDialog(t("messagePart.actions.deleteFailedMessage"), {
        title: t("messagePart.actions.deleteFailedTitle"),
        detail: error instanceof Error ? error.message : String(error),
        variant: "error",
      })
    } finally {
      setDeletingGroup(false)
    }
  }

  createEffect(() => {
    if (!props.expanded) setExpanded(Boolean(props.defaultExpanded))
  })
  createEffect(() => {
    if (props.activePartId && props.parts.some((item) => item.partId === props.activePartId)) setExpanded(true)
  })

  // Keyed by part: each projection of a streaming part is a new object, and keying
  // by object would mount a new card (and its text) on every delta.
  const partKey = (item: ReasoningDisplayPart) => technicalPartKey(item.messageId, item.partId)
  // When the transcript item stops being reasoning (thinking hidden), its parts
  // are absent until this card is disposed.
  const partKeys = () => (props.parts ?? []).map(partKey)
  const renderCard = (key: string) => {
    let last: ReasoningDisplayPart | undefined
    const item = () => (last = props.parts?.find((candidate) => partKey(candidate) === key) ?? last)!
    return (
      <ReasoningCard
        part={item().part}
        copyText={() => extractWholeReasoningText(
          messageStoreBus.getOrCreate(props.instanceId).getMessage(item().messageId)?.parts[item().partId]?.data,
        )}
        messageInfo={item().messageInfo}
        durationMs={item().durationMs}
        instanceId={props.instanceId}
        sessionId={props.sessionId}
        messageId={item().messageId}
        status={props.status}
        showAgentMeta={props.showAgentMeta && !headerShowsMeta()}
        defaultExpanded={summaryParts().length > 1 || props.defaultExpanded}
        forceExpanded={props.activePartId === item().partId}
        technicalCleanupSelected={() => props.technicalCleanupPartKeys().has(key)}
      />
    )
  }

  return (
    <Show when={summaryParts().length > 1} fallback={<For each={partKeys()}>{renderCard}</For>}>
    <div
      class="message-technical-group message-reasoning-group"
      data-group-part-ids={props.parts.map((item) => item.partId).join(" ")}
      data-delete-technical-selected={deleteGroupHovered() || summaryParts().some((item) => props.technicalCleanupPartKeys().has(technicalPartKey(item.messageId, item.partId))) ? "true" : undefined}
    >
      <Show when={props.showHeader !== false}>
        <div class="message-technical-group-header tool-call-header">
          <button
            type="button"
            class="message-technical-group-toggle tool-call-header-toggle"
            aria-expanded={expanded()}
            aria-label={expanded() ? t("messageBlock.reasoning.collapseAriaLabel") : t("messageBlock.reasoning.expandAriaLabel")}
            onClick={() => setExpanded(!expanded())}
          >
            <ChevronRight class="message-technical-group-disclosure disclosure-chevron" aria-hidden="true" />
            <Show when={!props.completed}><span class="inline-flex animate-spin"><Loader2 class="message-technical-group-spinner w-3.5 h-3.5" aria-hidden="true" /></span></Show>
            <Show when={headerShowsMeta() && agentMeta()}>
              <span class="message-technical-group-meta message-technical-group-meta-agent" title={agentMetaTooltip()}>
                · {agentMeta()}
              </span>
            </Show>
            <span class="message-reasoning-type">
              {t(props.completed ? "messageBlock.reasoning.thoughtLabel" : "messageBlock.reasoning.thinkingLabel")}
            </span>
            <span class="message-technical-group-title">{latestTitle() || t("messageBlock.reasoning.thoughtsFallback")}</span>
            <span class="message-technical-group-meta">
              · {t(`messageBlock.reasoning.steps.${summaryParts().length === 1 ? "one" : "other"}`, { count: String(summaryParts().length) })}
            </span>
            <Show when={formatElapsedDuration(totalDuration(), locale())}>
              {(duration) => <span class="message-technical-group-meta">· {duration()}</span>}
            </Show>
          </button>
          <Show when={!expanded() && canDeleteGroup()}>
            <button
              type="button"
              class="tool-call-header-icon-button"
              disabled={deletingGroup()}
              onMouseEnter={() => setDeleteGroupHovered(true)}
              onMouseLeave={() => setDeleteGroupHovered(false)}
              onClick={(event) => { event.stopPropagation(); void handleDeleteGroup() }}
              aria-label={deletingGroup() ? t("messagePart.actions.deleting") : t("messagePart.actions.delete")}
              title={deletingGroup() ? t("messagePart.actions.deleting") : t("messagePart.actions.delete")}
            >
              <Trash2 class="w-3.5 h-3.5" aria-hidden="true" />
            </button>
          </Show>
        </div>
      </Show>
      <Show when={expanded()}>
        <div class="message-technical-group-parts message-reasoning-group-parts">
          <For each={partKeys()}>{renderCard}</For>
        </div>
      </Show>
    </div>
    </Show>
  )
}

interface ReasoningCardProps {
  part: ClientPart
  copyText: () => string
  messageInfo?: MessageInfo
  durationMs?: number
  instanceId: string
  sessionId: string
  messageId: string
  status: MessageRecord["status"]
  showAgentMeta?: boolean
  defaultExpanded?: boolean
  forceExpanded?: boolean
  technicalCleanupSelected: Accessor<boolean>
}

/**
 * The reasoning text's display window (`render-text-window`) with its exact
 * reveal line. While the part streams, a window longer than
 * STREAMING_INSTANT_RENDER_CHARACTER_LIMIT keeps its last render and re-renders
 * at most every STREAMING_RENDER_INTERVAL_MS (the streaming Markdown interval)
 * with the latest text, immediately on a reveal and once the stream ends.
 */
function ReasoningStreamOutput(props: {
  text: Accessor<string>
  streaming: Accessor<boolean>
  revealTarget: Accessor<RecordTextRevealTarget | undefined>
  scrollTopSnapshot: Accessor<number>
  setScrollTopSnapshot: (next: number) => void
  ariaLabel: string
}) {
  let preRef: HTMLPreElement | undefined

  const followScroll = createFollowScroll({
    getScrollTopSnapshot: props.scrollTopSnapshot,
    setScrollTopSnapshot: props.setScrollTopSnapshot,
    sentinelClassName: "reasoning-scroll-sentinel",
  })

  const bounded = createTextWindow({ source: props.text, limit: () => REASONING_RENDER_CHARACTER_LIMIT, target: props.revealTarget })
  const [shown, setShown] = createSignal(untrack(() => bounded.window().text))
  let pendingRender: ReturnType<typeof setTimeout> | undefined
  let lastRenderAt = 0
  let renderedSteps = untrack(bounded.steps)
  const renderLatest = () => {
    pendingRender = undefined
    lastRenderAt = performance.now()
    renderedSteps = untrack(bounded.steps)
    setShown(untrack(() => bounded.window().text))
  }
  createEffect(() => {
    const next = bounded.window().text
    // A reveal renders with its notice change: deferred, the block would shrink
    // by the removed reveal line and move the reader.
    if (bounded.steps() !== renderedSteps || !props.streaming() || next.length <= STREAMING_INSTANT_RENDER_CHARACTER_LIMIT) {
      clearTimeout(pendingRender)
      renderLatest()
      return
    }
    // A pending render reads the latest window when it runs.
    if (pendingRender === undefined) {
      pendingRender = setTimeout(renderLatest, Math.max(0, lastRenderAt + STREAMING_RENDER_INTERVAL_MS - performance.now()))
    }
  })
  onCleanup(() => clearTimeout(pendingRender))

  // The transcript's ResizeObserver handles any height change: a frame-delayed
  // notification always arrived after it.
  createEffect(() => {
    const nextText = shown()
    if (preRef && preRef.textContent !== nextText) {
      preRef.textContent = nextText
    }
    followScroll.restoreAfterRender()
  })

  return (
    <div
      ref={followScroll.registerContainer}
      class="message-reasoning-output"
      role="region"
      aria-label={props.ariaLabel}
      onScroll={followScroll.handleScroll}
    >
      <pre
        ref={(element) => {
          preRef = element || undefined
          if (preRef) {
            preRef.textContent = shown() || ""
          }
        }}
        class="message-reasoning-text"
        dir="auto"
      />
      <Show when={bounded.window().hidden > 0}>
        {/* The revealed text grows below the reader; following would skip past it. */}
        <HiddenTextNotice window={bounded.window()} onReveal={() => { followScroll.stopFollowing(); bounded.reveal() }} />
      </Show>
      {followScroll.renderSentinel()}
    </div>
  )
}

function ReasoningCard(props: ReasoningCardProps) {
  const { t } = useI18n()
  const [expanded, setExpanded] = createSignal(Boolean(props.defaultExpanded))
  const [scrollTopSnapshot, setScrollTopSnapshot] = createSignal(0)
  const [deleting, setDeleting] = createSignal(false)
  const [deleteHovered, setDeleteHovered] = createSignal(false)

  createEffect(() => {
    setExpanded(Boolean(props.defaultExpanded))
  })

  createEffect(() => {
    if (props.forceExpanded) {
      setExpanded(true)
    }
  })

  const agentMeta = () => assistantAgentMeta(props.instanceId, props.messageInfo)
  const agentMetaTooltip = () => assistantAgentMetaTooltip(props.instanceId, props.messageInfo)

  const reasoningText = () => getReasoningText(props.part)

  const reasoningSummary = createMemo(() => parseReasoningSummary(reasoningText()))
  const reasoningBody = () => reasoningSummary().body
  const extractedTitle = () => reasoningSummary().title ?? ""

  const thoughtDurationTitle = () => reasoningDurationTitle(t, props.durationMs)

  // The visible header duration already shows it; "Thought for…" stays in the tooltip.
  const reasoningTitle = () => extractedTitle() || t("messageBlock.reasoning.thoughtsFallback")

  const reasoningMetaTooltip = () => {
    const parts: string[] = [thoughtDurationTitle()]
    const meta = agentMetaTooltip()
    if (meta) parts.push(meta)
    return parts.join("\n")
  }

  const toggle = () => {
    if (reasoningBody()) setExpanded((prev) => !prev)
  }

  // Speech keeps its own bound; the card renders a window of the whole text.
  const speechText = () => extractReasoningTextForRender(props.part)
  const speech = useSpeech({
    id: () => `${props.instanceId}:${props.sessionId}:${props.messageId}:${props.part.id || "reasoning"}`,
    text: speechText,
  })

  const canSpeakReasoning = () => speechText().trim().length > 0 && speech.canUseSpeech()
  const partId = () => (typeof props.part.id === "string" ? props.part.id : "")
  const revealTarget = createMemo(() => partId()
    ? { instanceId: props.instanceId, messageId: props.messageId, partId: partId(), section: "reasoning" }
    : undefined)
  const streaming = () => (props.status === "streaming" || props.status === "sending") && !getPartEndedAt(props.part)

  const handleCopyReasoning = async () => {
    const text = props.copyText()
    if (!text.trim()) return
    await copyToClipboard(text)
  }

  const handleDelete = async () => {
    const partId = typeof props.part.id === "string" ? props.part.id : ""
    if (!partId || deleting() || (props.status !== "complete" && props.status !== "error")) return
    const operation = captureBackendOperation(props.instanceId)
    if (!operation.current()) return
    setDeleting(true)
    try {
      await deleteMessagePart(props.instanceId, props.sessionId, props.messageId, partId)
    } catch (error) {
      if (!operation.current()) return
      showAlertDialog(t("messagePart.actions.deleteFailedMessage"), {
        title: t("messagePart.actions.deleteFailedTitle"),
        detail: error instanceof Error ? error.message : String(error),
        variant: "error",
      })
    } finally {
      setDeleting(false)
    }
  }

  return (
    <div
      class="delete-hover-scope message-reasoning-card"
      data-part-id={typeof (props.part as any)?.id === "string" ? (props.part as any).id : undefined}
      data-delete-technical-selected={props.technicalCleanupSelected() ? "true" : undefined}
      data-delete-part-hover={deleteHovered() ? "true" : undefined}
    >
      <div class="message-reasoning-header">
        <button
          type="button"
          class="message-reasoning-toggle"
          onClick={toggle}
          disabled={!reasoningBody()}
          aria-expanded={Boolean(reasoningBody() && expanded())}
          aria-label={expanded() ? t("messageBlock.reasoning.collapseAriaLabel") : t("messageBlock.reasoning.expandAriaLabel")}
        >
          <Show when={reasoningBody()}>
            <ChevronRight class="message-reasoning-disclosure disclosure-chevron" aria-hidden="true" />
          </Show>
          <span class="message-reasoning-label">
            <span class="message-reasoning-type">{t("messageBlock.reasoning.thinkingLabel")}</span>
            <span class="message-reasoning-title" title={reasoningMetaTooltip() || undefined}>
              {reasoningTitle()}
            </span>
            <PartDuration
              startedAt={getPartStartedAt(props.part)}
              endedAt={getPartEndedAt(props.part)}
              running={props.status === "streaming" || props.status === "sending"}
            />
            <Show when={props.showAgentMeta && agentMeta()}>
              <span class="message-reasoning-model" title={agentMetaTooltip()}>{agentMeta()}</span>
            </Show>
          </span>
        </button>

        <div class="message-reasoning-actions">
          <button
            type="button"
            class="message-action-button"
            onClick={(event) => {
              event.preventDefault()
              event.stopPropagation()
              void handleCopyReasoning()
            }}
            aria-label={t("messageBlock.reasoning.copyAriaLabel")}
            title={t("messageBlock.reasoning.copyTitle")}
          >
            <Copy class="w-3.5 h-3.5" aria-hidden="true" />
          </button>

          <Show when={canSpeakReasoning()}>
            <SpeechActionButton
              class="message-action-button"
              onClick={(event) => {
                event.preventDefault()
                event.stopPropagation()
                void speech.toggle()
              }}
              title={speech.buttonTitle()}
              isLoading={speech.isLoading()}
              isPlaying={speech.isPlaying()}
            />
          </Show>

          <button
            type="button"
            class="message-action-button"
            disabled={deleting() || (props.status !== "complete" && props.status !== "error")}
            onMouseEnter={() => setDeleteHovered(true)}
            onMouseLeave={() => setDeleteHovered(false)}
            onClick={(event) => {
              event.preventDefault()
              event.stopPropagation()
              void handleDelete()
            }}
            aria-label={deleting() ? t("messagePart.actions.deleting") : t("messagePart.actions.delete")}
            title={deleting() ? t("messagePart.actions.deleting") : t("messagePart.actions.delete")}
          >
            <Trash2 class="w-3.5 h-3.5" aria-hidden="true" />
          </button>
        </div>
      </div>

      <Show when={reasoningBody() && expanded()}>
        <div class="message-reasoning-expanded">
          <div class="message-reasoning-body">
            <ReasoningStreamOutput
              text={reasoningBody}
              streaming={streaming}
              revealTarget={revealTarget}
              scrollTopSnapshot={scrollTopSnapshot}
              setScrollTopSnapshot={setScrollTopSnapshot}
              ariaLabel={t("messageBlock.reasoning.detailsAriaLabel")}
            />
          </div>
        </div>
      </Show>
    </div>
  )
}
