import { For, Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js"
import { Portal } from "solid-js/web"
import { Bot, User, Copy, Eraser, Pencil, Play, Split, Trash2, Undo, Volume2 } from "lucide-solid"
import type { SessionInboxUser } from "@opencode/client"
import type { MessageInfo, ClientPart } from "../types/message"
import { isHiddenSyntheticTextPart, partHasRenderableText } from "../types/message"
import type { MessageRecord } from "../stores/message-v2/types"
import MessagePart from "./message-part"
import { copyToClipboard } from "../lib/clipboard"
import { useI18n } from "../lib/i18n"
import { captureBackendOperation } from "../lib/backend-operation"
import { backendOf } from "../lib/backend-client"
import { createMediaSource, fetchRemoteAttachment } from "../lib/media-source"
import { blockMediaInteraction } from "../lib/media-image-interaction"
import { isTauriHost } from "../lib/runtime-env"
import { useSpeech } from "../lib/hooks/use-speech"
import ActionOverflowMenu, { type ActionOverflowMenuItem } from "./action-overflow-menu"
import { observeActionOverflow } from "./measured-action-overflow"
import { getMessageDurationMs, getMessageStartedAt } from "../lib/message-timing"
import SpeechActionButton from "./speech-action-button"
import { getUserMessageBadge, getUserMessageMenuState, isMessageTextStreaming, shouldShowGeneratingPlaceholder } from "../stores/message-v2/message-status"
import { deleteMessageTechnicalParts } from "../stores/session-actions"
import { cancelHeldSend, chooseHeldSendDelivery, heldSendDelivery } from "../stores/held-sends"
import { assistantAgentMeta } from "../lib/assistant-meta"
import { showAlertDialog, showConfirmDialog } from "../stores/alerts"
import type { TechnicalCleanupPart } from "../lib/message-part-grouping"

interface MessageItemProps {
  record: MessageRecord
  messageInfo?: MessageInfo
  instanceId: string
  sessionId: string
  parts: ClientPart[]
  onRevert?: (messageId: string) => void
  onFork?: (messageId?: string) => void
  pendingPrompt?: SessionInboxUser
  pendingPromptBusy?: boolean
  onPendingPromptDeliveryChange?: (item: SessionInboxUser) => void
  onPendingPromptEdit?: (item: SessionInboxUser) => void
  onPendingPromptRemove?: (item: SessionInboxUser) => void
  showAgentMeta?: boolean
  contentStartPartId?: string
  showTechnicalCleanup?: boolean
  /** False on a record's content rows other than the one that carries its error. */
  showError?: boolean
  technicalCleanupParts: () => TechnicalCleanupPart[]
  onTechnicalCleanupHoverChange?: (hovered: boolean) => void
  onContentRendered?: () => void
}

export default function MessageItem(props: MessageItemProps) {
  const { t, locale } = useI18n()
  const [copied, setCopied] = createSignal(false)
  const [deletingTechnicalParts, setDeletingTechnicalParts] = createSignal(false)

  type ImagePreviewState = {
    url: () => string | undefined
    name: string
    anchor: HTMLElement
    restricted: () => boolean
  }

  const [imagePreview, setImagePreview] = createSignal<ImagePreviewState | null>(null)

  const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value))

  const getImagePreviewPosition = () => {
    const state = imagePreview()
    if (!state) return null

    const rect = state.anchor.getBoundingClientRect()

    // Outer box: 320px image + 8px padding on each side.
    const padding = 8
    const maxImage = 320
    const gap = 8
    const chrome = padding * 2
    const outerWidth = maxImage + chrome
    const outerHeight = maxImage + chrome

    const viewportW = window.innerWidth
    const viewportH = window.innerHeight

    const left = clamp(rect.left, 8, Math.max(8, viewportW - outerWidth - 8))

    const fitsAbove = rect.top >= outerHeight + gap + 8
    const preferredTop = fitsAbove ? rect.top - outerHeight - gap : rect.bottom + gap
    const top = clamp(preferredTop, 8, Math.max(8, viewportH - outerHeight - 8))

    return { left, top }
  }

  createEffect(() => {
    const active = imagePreview()
    if (!active) return

    // If the user scrolls (message stream scroll container) or resizes, the anchor moves.
    // Hide the popover to avoid showing it in the wrong place.
    const hide = () => setImagePreview(null)
    window.addEventListener("scroll", hide, true)
    window.addEventListener("resize", hide)
    onCleanup(() => {
      window.removeEventListener("scroll", hide, true)
      window.removeEventListener("resize", hide)
    })
  })

  let topRowEl: HTMLDivElement | undefined
  let actionsEl: HTMLDivElement | undefined
  let speakerPrimaryEl: HTMLDivElement | undefined
  let metaMeasureEl: HTMLSpanElement | undefined
  const [showMetaInline, setShowMetaInline] = createSignal(true)

  const metaText = () => ""

  const updateMetaLayout = () => {
    const text = metaText()
    if (!text) return
    if (!topRowEl || !actionsEl || !speakerPrimaryEl || !metaMeasureEl) return

    const rowWidth = topRowEl.getBoundingClientRect().width
    const actionsWidth = actionsEl.getBoundingClientRect().width
    const primaryWidth = speakerPrimaryEl.getBoundingClientRect().width
    const metaWidth = metaMeasureEl.getBoundingClientRect().width

    // Allow for the flex gap between left and actions.
    const availableLeft = Math.max(0, rowWidth - actionsWidth - 12)
    setShowMetaInline(primaryWidth + metaWidth + 8 <= availableLeft)
  }

  createEffect(() => {
    const text = metaText()
    if (!text || typeof ResizeObserver === "undefined") {
      setShowMetaInline(true)
      return
    }

    updateMetaLayout()
    const observer = new ResizeObserver(() => updateMetaLayout())
    if (topRowEl) observer.observe(topRowEl)
    if (actionsEl) observer.observe(actionsEl)
    if (speakerPrimaryEl) observer.observe(speakerPrimaryEl)
    onCleanup(() => observer.disconnect())
  })

  const isUser = () => props.record.role === "user"
  const userMenuState = () => getUserMessageMenuState(props.record.status, props.pendingPrompt?.delivery)
  // Boolean memos: their dependencies churn on every streamed delta in the
  // session, but their values do not, so downstream action-menu item arrays
  // (keyed by reference in <For>) are not rebuilt while nothing changed.
  const canUseHistoryActions = createMemo(() => !isUser() || userMenuState() === "history")
  // Value-stable: other rows' held sends do not rebuild this row's actions.
  const heldDelivery = createMemo(() => isUser() && !props.pendingPrompt ? heldSendDelivery(props.instanceId, props.record.id) : undefined)
  // OpenCode inbox items and sends CodeNomad still holds before dispatch share one set of queue actions.
  const queueActions = createMemo(() => {
    const pending = props.pendingPrompt
    if (pending) {
      return {
        delivery: pending.delivery,
        held: false,
        busy: props.pendingPromptBusy,
        toggle: () => props.onPendingPromptDeliveryChange?.(pending),
        edit: () => props.onPendingPromptEdit?.(pending),
        remove: () => props.onPendingPromptRemove?.(pending),
      }
    }
    const instanceId = props.instanceId
    const messageId = props.record.id
    const delivery = heldDelivery()
    if (!delivery) return undefined
    return {
      delivery,
      held: true,
      busy: false,
      toggle: () => chooseHeldSendDelivery(instanceId, messageId, delivery === "queue" ? "steer" : "queue"),
      edit: undefined,
      remove: () => cancelHeldSend(instanceId, messageId),
    }
  })
  const userBadge = createMemo(() => getUserMessageBadge(props.record.status, queueActions()?.delivery))
  const canCopyFromRow = () => canCopyMessage() && (canUseHistoryActions() || Boolean(queueActions()))
  const createdTimestamp = () => getMessageStartedAt(props.messageInfo, props.record.createdAt) ?? props.record.createdAt
  const totalDuration = () => getMessageDurationMs(props.messageInfo, props.record.status, props.record.createdAt)

  const timestamp = () => {
    const date = new Date(createdTimestamp())
    return date.toLocaleString(locale(), {
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
    })
  }

  const timestampIso = () => new Date(createdTimestamp()).toISOString()

  type FilePart = Extract<ClientPart, { type: "file" }> & {
    url?: string
    mime?: string
    filename?: string
  }

  const messageParts = () => props.parts
  const isAssistantTextBlock = () =>
    !isUser() &&
    messageParts().some(
      (part) => part.type === "text" && !isHiddenSyntheticTextPart(part) && partHasRenderableText(part),
    )

  // User messages can temporarily include synthetic helper parts (e.g. tool traces / file reads).
  // We only want to display the primary prompt text for the user message; other synthetic text
  // parts should be hidden.
  const primaryUserTextPartId = () => {
    if (!isUser()) return null
    const firstText = messageParts().find((part) => part?.type === "text") as { id?: string } | undefined
    return typeof firstText?.id === "string" ? firstText.id : null
  }

  const primaryUserPromptDisplayMetadata = () => {
    if (!isUser()) return undefined
    return props.record.clientPromptDisplayMetadata
  }

  const fileAttachments = () =>
    messageParts().filter((part): part is FilePart => part?.type === "file" && typeof (part as FilePart).url === "string")


  const getAttachmentName = (part: FilePart) => {
    if (part.filename && part.filename.trim().length > 0) {
      return part.filename
    }
    const url = part.url || ""
    if (url.startsWith("data:")) {
      return t("messageItem.attachment.defaultName")
    }
    try {
      const parsed = new URL(url)
      const segments = parsed.pathname.split("/")
      return segments.pop() || t("messageItem.attachment.defaultName")
    } catch (error) {
      const fallback = url.split("/").pop()
      return fallback && fallback.length > 0 ? fallback : t("messageItem.attachment.defaultName")
    }
  }

  const isImageAttachment = (part: FilePart) => {
    if (part.mime && typeof part.mime === "string" && part.mime.startsWith("image/")) {
      return true
    }
    return typeof part.url === "string" && part.url.startsWith("data:image/")
  }

  const handleAttachmentDownload = async (part: FilePart, resolvedSource: () => string | undefined, signal: AbortSignal) => {
    const url = part.url
    if (!url) return

    const filename = getAttachmentName(part)
    const directDownload = (href: string) => {
      const anchor = document.createElement("a")
      anchor.href = href
      anchor.download = filename
      anchor.target = "_blank"
      anchor.rel = "noopener"
      document.body.appendChild(anchor)
      anchor.click()
      document.body.removeChild(anchor)
    }
    const downloadBlob = (blob: Blob) => {
      const objectUrl = URL.createObjectURL(blob)
      try { directDownload(objectUrl) } finally { URL.revokeObjectURL(objectUrl) }
    }

    let backend
    try { backend = backendOf(props.instanceId) } catch { return }
    if (backend.id !== "local") {
      const operation = captureBackendOperation(props.instanceId, signal)
      if (!operation.current()) return
      const source = resolvedSource()
      if (source) { directDownload(source); return }
      try {
        const blob = await fetchRemoteAttachment(backend, url, operation.signal)
        if (blob && operation.current()) downloadBlob(blob)
      } catch { /* The owner or attachment is unavailable. */ }
      return
    }

    if (url.startsWith("data:")) {
      directDownload(url)
      return
    }

    if (url.startsWith("file://")) {
      // Local filesystem URLs are not reliably downloadable from the message stream.
      // We hide the download action for these chips.
      return
    }

    try {
      const response = await fetch(url)
      if (!response.ok) throw new Error(`Failed to fetch attachment: ${response.status}`)
      downloadBlob(await response.blob())
    } catch (error) {
      directDownload(url)
    }
  }

  const showImagePreview = (anchor: HTMLElement, url: ReturnType<typeof createMediaSource>, name: string) => {
    if (!url()) return
    setImagePreview({ anchor, url, name, restricted: url.restricted })
  }

  const errorMessage = () => {
    const info = props.messageInfo
    if (!info || info.role !== "assistant" || !info.error || props.showError === false) return null

    const error = info.error
    if (error.name === "ProviderAuthError") {
      return error.data?.message || t("messageItem.errors.authenticationFallback")
    }
    if (error.name === "MessageOutputLengthError") {
      return t("messageItem.errors.outputLengthExceeded")
    }
    if (error.name === "MessageAbortedError") {
      return t("messageItem.errors.requestAborted")
    }
    // Native V2 structured errors (provider.quota, provider errors, run failures)
    // carry their own display message under any type name.
    const message = error.data?.message
    return typeof message === "string" && message.trim() ? message : t("messageItem.errors.unknownFallback")
  }

  const hasContent = () => {
    if (errorMessage() !== null) {
      return true
    }

    return messageParts().some((part) => partHasRenderableText(part))
  }

  const isGenerating = () => {
    return shouldShowGeneratingPlaceholder(hasContent(), isUser() ? "user" : "assistant", props.record.status)
  }

  const handleRevert = () => {
    if (props.onRevert && isUser()) {
      props.onRevert(props.record.id)
    }
  }

  const copyLabel = () => (copied() ? t("messageItem.actions.copied") : t("messageItem.actions.copy"))

  const getRawContent = () => {
    return props.parts
      .filter((part) => part.type === "text" && !isHiddenSyntheticTextPart(part))
      .map((part) => (part as { text?: string }).text || "")
      .filter((text) => text.trim().length > 0)
      .join("\n\n")
  }

  const speech = useSpeech({
    id: () => `${props.instanceId}:${props.sessionId}:${props.record?.id ?? ""}`,
    text: getRawContent,
  })

  // Error-only rows have no text of their own to copy. Value-stable memos: the
  // growing text re-evaluates them per delta without notifying subscribers.
  const canCopyMessage = createMemo(() => getRawContent().length > 0)
  const canSpeakMessage = createMemo(() => getRawContent().trim().length > 0 && speech.canUseSpeech())

  const handleCopy = async () => {
    const content = getRawContent()
    if (!content) return
    const success = await copyToClipboard(content)
    setCopied(success)
    setTimeout(() => setCopied(false), 2000)
  }

  const technicalPartCounts = () => {
    let tools = 0
    let reasoning = 0
    for (const part of props.technicalCleanupParts()) {
      if (part.type === "tool") tools += 1
      if (part.type === "reasoning") reasoning += 1
    }
    return { tools, reasoning }
  }

  // Counts only notify when a count changes, not when the parts array does.
  const technicalCounts = createMemo(technicalPartCounts, undefined,
    { equals: (a, b) => a.tools === b.tools && a.reasoning === b.reasoning })

  // Fork eligibility is value-stable across record replacements: streaming
  // deltas replace the record object without changing these fields.
  const recordForkReadiness = createMemo(() => ({
    isEphemeral: props.record.isEphemeral === true,
    allowed: isUser() || props.record.status === "complete"
      || (props.record.status === "error" && Boolean(props.messageInfo?.time?.completed)),
  }), undefined, { equals: (a, b) => a.isEphemeral === b.isEphemeral && a.allowed === b.allowed })
  const recordSettled = createMemo(() => props.record.status === "complete" || props.record.status === "error")

  const handleDeleteTechnicalParts = async () => {
    const operation = captureBackendOperation(props.instanceId)
    if (!operation.current()) return
    if (deletingTechnicalParts() || (props.record.status !== "complete" && props.record.status !== "error")) return
    const counts = technicalPartCounts()
    if (counts.tools + counts.reasoning === 0) return
    const confirmed = await showConfirmDialog(t("messageItem.actions.deleteTechnicalParts.confirmMessage", {
      toolCount: counts.tools,
      reasoningCount: counts.reasoning,
    }), {
      title: t("messageItem.actions.deleteTechnicalParts.confirmTitle"),
      confirmLabel: t("messageItem.actions.deleteTechnicalParts.confirmLabel"),
      variant: "warning",
    })
    if (!confirmed || !operation.current()) return
    setDeletingTechnicalParts(true)
    try {
      const byMessage = new Map<string, TechnicalCleanupPart[]>()
      for (const part of props.technicalCleanupParts()) {
        byMessage.set(part.messageId, [...(byMessage.get(part.messageId) ?? []), part])
      }
      for (const [messageId, parts] of byMessage) {
        if (!operation.current()) return
        await deleteMessageTechnicalParts(props.instanceId, props.sessionId, messageId, parts.map((part) => part.partId))
      }
    } catch (error) {
      if (!operation.current()) return
      showAlertDialog(t("messageItem.actions.deleteTechnicalParts.failedMessage"), {
        title: t("messageItem.actions.deleteTechnicalParts.failedTitle"),
        detail: error instanceof Error ? error.message : String(error),
        variant: "error",
      })
    } finally {
      setDeletingTechnicalParts(false)
    }
  }

  if (!hasContent() && !isGenerating()) {
    return null
  }

  const containerClass = () =>
    isUser()
      ? "message-item-base bg-[var(--message-user-bg)] border-l border-[var(--message-user-border)]"
      : "message-item-base assistant-message border-l border-[var(--message-assistant-border)]"

  const agentMeta = () => {
    if (isUser() || !props.showAgentMeta) return ""
    return assistantAgentMeta(props.instanceId, props.messageInfo)
  }

  const speakerLabel = () => {
    if (isUser()) return t("messageItem.speaker.you")
    return agentMeta() || t("messageItem.speaker.assistant")
  }

  const workedDurationTooltip = () => {
    if (isUser()) return ""
    const duration = totalDuration()
    if (typeof duration !== "number" || !Number.isFinite(duration) || duration <= 0) return ""

    const formatWorkedFor = (count: number, unit: "seconds" | "minutes" | "hours") =>
      t(`messageItem.duration.workedFor.${unit}.${count === 1 ? "one" : "other"}`, { count })

    const seconds = Math.max(1, Math.round(duration / 1000))
    if (seconds < 60) {
      return formatWorkedFor(seconds, "seconds")
    }

    const minutes = Math.max(1, Math.round(seconds / 60))
    if (minutes < 60) {
      return formatWorkedFor(minutes, "minutes")
    }

    const hours = Math.max(1, Math.round(minutes / 60))
    return formatWorkedFor(hours, "hours")
  }

  const buildActionMenuItems = (includePrimaryActions = false): ActionOverflowMenuItem[] => {
    const items: ActionOverflowMenuItem[] = []

    const queue = queueActions()
    if (includePrimaryActions && canCopyFromRow()) {
      items.push({
        key: "copy",
        label: copyLabel(),
        icon: <Copy class="w-3.5 h-3.5" aria-hidden="true" />,
        onSelect: handleCopy,
      })
    }
    if (includePrimaryActions && queue) {
      items.push({
        key: "pending-delivery",
        label: t(`promptQueue.actions.${queue.delivery === "queue" ? "steer" : "queue"}`),
        disabled: queue.busy,
        icon: queue.delivery === "queue"
          ? <Play class="w-3.5 h-3.5" aria-hidden="true" />
          : <Undo class="w-3.5 h-3.5" aria-hidden="true" />,
        onSelect: queue.toggle,
        // A held send can dispatch while the menu closes: act at selection.
        selectBeforeClose: queue.held,
      })
      if (queue.edit) {
        items.push({
          key: "pending-edit",
          label: t("promptQueue.actions.edit"),
          disabled: queue.busy,
          icon: <Pencil class="w-3.5 h-3.5" aria-hidden="true" />,
          onSelect: queue.edit,
        })
      }
      items.push({
        key: "pending-remove",
        label: t("promptQueue.actions.remove"),
        disabled: queue.busy,
        icon: <Trash2 class="w-3.5 h-3.5" aria-hidden="true" />,
        onSelect: queue.remove,
        selectBeforeClose: queue.held,
      })
    } else if (includePrimaryActions && canUseHistoryActions()) {
      if (canSpeakMessage()) {
        items.push({
          key: "speak",
          label: speech.buttonTitle(),
          icon: <Volume2 class="w-3.5 h-3.5" aria-hidden="true" />,
          onSelect: () => void speech.toggle(),
        })
      }

    }

    const recordAllowsFork = recordForkReadiness()
    if (
      canUseHistoryActions() && !recordAllowsFork.isEphemeral &&
      recordAllowsFork.allowed && props.onFork
    ) {
      items.push({
        key: "fork",
        label: t("messageItem.actions.forkTitle"),
        icon: <Split class="w-3.5 h-3.5" aria-hidden="true" />,
        onSelect: () => props.onFork?.(props.record.id),
      })
    }

    if (isUser() && canUseHistoryActions() && props.onRevert) {
      items.push({
        key: "revert",
        label: t("messageItem.actions.revertTitle"),
        icon: <Undo class="w-3.5 h-3.5" aria-hidden="true" />,
        onSelect: handleRevert,
      })
    }

    const counts = technicalCounts()
    if (!isUser() && props.showTechnicalCleanup && recordSettled() && counts.tools + counts.reasoning > 0) {
      items.push({
        key: "delete-technical-parts",
        label: deletingTechnicalParts()
          ? t("messagePart.actions.deleting")
          : t("messageItem.actions.deleteTechnicalParts"),
        icon: <Eraser class="w-3.5 h-3.5" aria-hidden="true" />,
        disabled: deletingTechnicalParts(),
        onMouseEnter: () => props.onTechnicalCleanupHoverChange?.(true),
        onMouseLeave: () => props.onTechnicalCleanupHoverChange?.(false),
        onSelect: handleDeleteTechnicalParts,
      })
    }

    return items
  }

  // Memoized so an identical re-projection of the message does not rebuild the
  // item array (and its icon DOM) for every subscriber: re-evaluating on each
  // store update would remount every action button through <For>.
  const secondaryActionItems = createMemo(() => buildActionMenuItems(false))
  const overflowEligibleItems = createMemo(() => buildActionMenuItems(true))

  const renderSecondaryActions = () => (
    <For each={secondaryActionItems()}>
      {(item) => (
        <button
          class="message-action-button"
          disabled={item.disabled}
          onClick={() => void item.onSelect()}
          onPointerEnter={() => item.onMouseEnter?.()}
          onPointerLeave={() => item.onMouseLeave?.()}
          title={item.label}
          aria-label={item.label}
        >
          {item.icon}
        </button>
      )}
    </For>
  )


  return (
    <div
      class={containerClass()}
      data-view="message-item"
      data-instance-id={props.instanceId}
      data-session-id={props.sessionId}
      data-message-id={props.record.id}
      data-message-role={isUser() ? "user" : "assistant"}
      data-message-status={props.record.status}
      data-message-content-start-part-id={props.contentStartPartId}
      data-assistant-text-block={isAssistantTextBlock() ? "true" : undefined}
    >
      <header class="message-item-header pb-0">
        <div class="message-item-header-row message-item-header-row--top" ref={(el) => { topRowEl = el; observeActionOverflow(el) }}>
          <div class="message-header-left">
            <div class="message-speaker-primary" ref={(el) => (speakerPrimaryEl = el)}>
              <span class="message-speaker-label" data-role={isUser() ? "user" : "assistant"} title={workedDurationTooltip() || undefined}>
                <Show when={isUser()} fallback={
                  <span class="inline-flex items-center gap-1">
                    <Bot class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
                    {speakerLabel()}
                  </span>
                }>
                  <span class="inline-flex items-center gap-1">
                    <User class="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
                    {speakerLabel()}
                  </span>
                </Show>
              </span>
              <time class="message-timestamp message-timestamp-inline" dateTime={timestampIso()}>{timestamp()}</time>
            </div>

            <Show when={metaText() && showMetaInline()}>
              <span class="message-agent-meta-inline">{metaText()}</span>
            </Show>

            <Show when={metaText()}>
              <span
                ref={(el) => (metaMeasureEl = el)}
                class="message-agent-meta-inline message-agent-meta-inline--measure"
              >
                {metaText()}
              </span>
            </Show>
          </div>

          <Show when={isUser() && userBadge()}>
            {(badge) => (
              <span class="message-queued-badge">
                {badge() === "queued" ? t("messageItem.status.queued") : t("messageItem.status.sending")}
              </span>
            )}
          </Show>

          <div
            class="message-item-actions"
            data-action-overflow={overflowEligibleItems().length >= 2 ? "true" : undefined}
            ref={(el) => (actionsEl = el)}
          >
            <Show when={isUser()}>
              <div class="message-action-group">
                <Show when={canCopyFromRow()}>
                  <button
                    class="message-action-button"
                    onClick={handleCopy}
                    title={copyLabel()}
                    aria-label={copyLabel()}
                  >
                    <Copy class="w-3.5 h-3.5" aria-hidden="true" />
                  </button>
                </Show>

                <Show when={canUseHistoryActions() && canSpeakMessage()}>
                  <SpeechActionButton
                    class="message-action-button"
                    onClick={() => void speech.toggle()}
                    title={speech.buttonTitle()}
                    isLoading={speech.isLoading()}
                    isPlaying={speech.isPlaying()}
                  />
                </Show>

                <Show when={queueActions()}>
                  {(queue) => (
                    <>
                      <button
                        class="message-action-button"
                        disabled={queue().busy}
                        onClick={() => queue().toggle()}
                        title={t(`promptQueue.actions.${queue().delivery === "queue" ? "steer" : "queue"}`)}
                        aria-label={t(`promptQueue.actions.${queue().delivery === "queue" ? "steer" : "queue"}`)}
                      >
                        <Show when={queue().delivery === "queue"} fallback={<Undo class="w-3.5 h-3.5" aria-hidden="true" />}>
                          <Play class="w-3.5 h-3.5" aria-hidden="true" />
                        </Show>
                      </button>
                      <Show when={queue().edit}>
                        {(edit) => (
                          <button
                            class="message-action-button"
                            disabled={queue().busy}
                            onClick={() => edit()()}
                            title={t("promptQueue.actions.edit")}
                            aria-label={t("promptQueue.actions.edit")}
                          >
                            <Pencil class="w-3.5 h-3.5" aria-hidden="true" />
                          </button>
                        )}
                      </Show>
                      <button
                        class="message-action-button"
                        disabled={queue().busy}
                        onClick={() => queue().remove()}
                        title={t("promptQueue.actions.remove")}
                        aria-label={t("promptQueue.actions.remove")}
                      >
                        <Trash2 class="w-3.5 h-3.5" aria-hidden="true" />
                      </button>
                    </>
                  )}
                </Show>

                {renderSecondaryActions()}
              </div>
              <ActionOverflowMenu
                items={overflowEligibleItems()}
                label={t("messageItem.actions.more")}
                triggerClass="message-action-button action-overflow-narrow"
                minItems={2}
              />
            </Show>
            <Show when={!isUser()}>
              <div class="message-action-group">
                <Show when={canCopyMessage()}>
                  <button
                    class="message-action-button"
                    onClick={handleCopy}
                    title={copyLabel()}
                    aria-label={copyLabel()}
                  >
                    <Copy class="w-3.5 h-3.5" aria-hidden="true" />
                  </button>
                </Show>

                <Show when={canSpeakMessage()}>
                  <SpeechActionButton
                    class="message-action-button"
                    onClick={() => void speech.toggle()}
                    title={speech.buttonTitle()}
                    isLoading={speech.isLoading()}
                    isPlaying={speech.isPlaying()}
                  />
                </Show>

                {renderSecondaryActions()}
              </div>
              <ActionOverflowMenu
                items={overflowEligibleItems()}
                label={t("messageItem.actions.more")}
                triggerClass="message-action-button action-overflow-narrow"
                minItems={2}
              />
            </Show>
          </div>
        </div>

        <Show when={metaText() && !showMetaInline()}>
          <div class="message-item-header-row message-item-header-row--meta">
            <span class="message-agent-meta-block">{metaText()}</span>
          </div>
        </Show>

      </header>

      <div class="pt-0 whitespace-pre-wrap break-words leading-[1.1]" dir="auto">

        <Show when={errorMessage()}>
          <div class="message-error-block" dir="auto">⚠️ {errorMessage()}</div>
        </Show>

        <Show when={isGenerating()}>
          <div class="message-generating">
            <span class="generating-spinner">⏳</span> {t("messageItem.status.generating")}
          </div>
        </Show>

        <For each={messageParts()}>
          {(part) => {
            return (
              <div class="message-part-shell">
                <MessagePart
                  part={part}
                  messageType={props.record.role}
                  instanceId={props.instanceId}
                  sessionId={props.sessionId}
                  messageId={props.record.id}
                  streaming={isMessageTextStreaming(props.record.status, props.messageInfo?.time as { streamed?: number } | undefined)}
                  primaryUserTextPartId={primaryUserTextPartId()}
                  displayMetadataOverride={part.id === primaryUserTextPartId() ? primaryUserPromptDisplayMetadata() : undefined}
                  onRendered={props.onContentRendered}
                />
              </div>
            )
          }}
        </For>

        <Show when={fileAttachments().length > 0}>
          <div class="message-attachments mt-1">
            <For each={fileAttachments()}>
              {(attachment) => {
                const name = getAttachmentName(attachment)
                const isImage = isImageAttachment(attachment)
                const source = createMediaSource(() => props.instanceId, () => isImage ? attachment.url : undefined, false)
                const lifetime = new AbortController()
                onCleanup(() => lifetime.abort())
                return (
                  <div
                    class={`attachment-chip ${isImage ? "attachment-chip-image" : ""}`}
                    title={name}
                    onContextMenu={event => { if (source.restricted()) blockMediaInteraction(event) }}
                    onAuxClick={event => { if (source.restricted()) blockMediaInteraction(event) }}
                    onMouseEnter={(e) => {
                      if (!isImage) return
                      const el = e.currentTarget as HTMLElement
                      showImagePreview(el, source, name)
                    }}
                    onMouseLeave={() => setImagePreview(null)}
                  >
                    <Show when={isImage} fallback={
                      <svg class="h-3 w-3" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                        <path
                          stroke-linecap="round"
                          stroke-linejoin="round"
                          stroke-width="2"
                          d="M9 5H7a2 2 0 00-2 2v12a2 2 0 002 2h10a2 2 0 002-2V7a2 2 0 00-2-2h-2M9 5a2 2 0 002 2h2a2 2 0 002-2M9 5a2 2 0 012-2h2a2 2 0 012 2"
                        />
                      </svg>
                    }>
                      <img src={source()} alt={name} class="h-5 w-5 object-cover"
                        style={source.restricted() ? { "pointer-events": "none" } : undefined} draggable={source.restricted() ? false : undefined} />
                    </Show>
                    <span class="truncate max-w-[180px]">{name}</span>
                    <Show when={!attachment.url?.startsWith("file://")}>
                      <button
                        type="button"
                        onClick={() => void handleAttachmentDownload(attachment, source, lifetime.signal)}
                        class="attachment-download"
                        aria-label={t("messageItem.attachment.downloadAriaLabel", { name })}
                        title={t("messageItem.attachment.downloadAriaLabel", { name })}
                      >
                        <svg class="h-3 w-3" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                          <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M4 16v2a2 2 0 002 2h12a2 2 0 002-2v-2" />
                          <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M8 12l4 4 4-4m-4-8v12" />
                        </svg>
                      </button>
                    </Show>
                  </div>
                )
              }}
            </For>
          </div>
        </Show>

        <Show when={imagePreview()}>
          {(stateAccessor) => {
            const state = stateAccessor()
            const pos = () => getImagePreviewPosition()
            return (
              <Portal>
                <Show when={pos()}>
                  {(posAccessor) => {
                    const coords = posAccessor()
                    return (
                      <div
                        class="attachment-image-popover"
                        style={{ left: `${coords.left}px`, top: `${coords.top}px` }}
                        aria-hidden="true"
                        onContextMenu={event => { if (state.restricted()) blockMediaInteraction(event) }}
                        onAuxClick={event => { if (state.restricted()) blockMediaInteraction(event) }}
                      >
                        <img src={state.url()} alt={state.name}
                          style={state.restricted() ? { "pointer-events": "none" } : undefined} draggable={state.restricted() ? false : undefined} />
                      </div>
                    )
                  }}
                </Show>
              </Portal>
            )
          }}
        </Show>

        <Show when={props.record.status === "error"}>
          <div class="message-error">⚠ {t("messageItem.status.failedToSend")}</div>
        </Show>
      </div>
    </div>
  )
}
