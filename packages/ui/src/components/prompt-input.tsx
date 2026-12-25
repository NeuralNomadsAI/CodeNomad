import { Suspense, createEffect, createSignal, lazy, on, onCleanup, onMount, Show, For } from "solid-js"
import { getQuickActionPrompt, clearQuickActionPrompt } from "../stores/quick-actions"
import { ArrowBigUp, ArrowBigDown, Loader2, MessageSquare, Mic, Paperclip, Terminal, Volume2, X } from "lucide-solid"
import ExpandButton from "./expand-button"
import { clearAttachments, removeAttachment } from "../stores/attachments"
import { createPastedPlaceholderRegex, pastedDisplayCounterRegex } from "./prompt-input/attachmentPlaceholders"
import { preparePromptSubmission } from "./prompt-input/submitPrompt"
import Kbd from "./kbd"
import { getDefaultWorktreeSlug, getWorktreeSlugForSession } from "../stores/worktrees"
import type { WorkspaceExecResponse } from '@codenomad/api-types'
import { getActiveInstance } from "../stores/instances"
import { agents, executeCustomCommand } from "../stores/sessions"
import { getCommands, getBuiltInCommands, registerBuiltInCommand, unregisterBuiltInCommand } from "../stores/commands"
import { showAlertDialog } from "../stores/alerts"
import { useI18n } from "../lib/i18n"
import { getLogger } from "../lib/logger"
import { serverApi } from "../lib/api-client"
import { isDesktopHost, isLocalWindow } from "../lib/runtime-env"
import { preferences } from "../stores/preferences"
import type { ExpandState, PromptInputApi, PromptInputProps, PromptInsertMode, PromptMode } from "./prompt-input/types"
import type { Attachment } from "../types/attachment"
import type { FileSystemEntry } from '@codenomad/api-types'
import DirectoryBrowserDialog from "./directory-browser-dialog"
import { usePromptState } from "./prompt-input/usePromptState"
import { usePromptAttachments } from "./prompt-input/usePromptAttachments"
import { usePromptPicker } from "./prompt-input/usePromptPicker"
import { usePromptKeyDown } from "./prompt-input/usePromptKeyDown"
import {
  clearConversationPlaybackForInstance,
  isConversationModeEnabled,
} from "../stores/conversation-speech"
import { useVoiceConversation } from "./voice-conversation/useVoiceConversation"
import { VoiceConversationButton } from "./voice-conversation/VoiceConversationButton"
import { voiceConversationStore } from "./voice-conversation/store"
import { openChannelMonitorTab } from "../stores/channel-monitor"
import { selectMonitorTab } from "../stores/app-tabs"
import ChoiceBar from "./choice-bar"
import PromptRecommendationBar from "./prompt-input/prompt-recommendation-bar"
import { sseManager } from "../lib/sse-manager"
import type { ChatChoiceAskedPayload, ChatChoiceRepliedPayload } from "../types/notify"
import {
  generateRecommendations,
  resetRecommendations,
} from "../stores/prompt-recommendations"
import { messageStoreBus } from "../stores/message-v2/bus"
const log = getLogger("actions")
const LazyUnifiedPicker = lazy(() => import("./unified-picker"))
const DEFAULT_PROMPT_FIELD_HEIGHT = 104
const DEFAULT_CLI_FIELD_HEIGHT = 280
const MIN_CLI_FIELD_HEIGHT = 200
const MAX_PROMPT_FIELD_HEIGHT_RATIO = 0.6
const CLI_STICK_TO_BOTTOM_PX = 56
type SessionCenterWidthStep = "narrow" | "medium" | "wide"

function getSessionCenterWidthStep(width: number): SessionCenterWidthStep {
  if (width < 768) return "narrow"
  if (width < 1280) return "medium"
  return "wide"
}

type ResizeDragState = {
  pointerId: number
  startY: number
  startHeight: number
  maxHeight: number
}

function getConsumedPastedTextAttachmentIds(text: string, attachments: Attachment[]): string[] {
  if (!text || attachments.length === 0) return []

  const usedCounters = new Set<string>()
  for (const match of text.matchAll(createPastedPlaceholderRegex())) {
    const counter = match?.[1]
    if (counter) usedCounters.add(counter)
  }

  if (usedCounters.size === 0) return []

  const consumed = new Set<string>()

  for (const attachment of attachments) {
    if (!attachment?.id) continue
    if (attachment?.source?.type !== "text") continue
    const display = attachment.display
    if (typeof display !== "string") continue
    const match = display.match(pastedDisplayCounterRegex)
    if (!match?.[1]) continue
    if (usedCounters.has(match[1])) {
      consumed.add(attachment.id)
    }
  }

  return Array.from(consumed)
}

export default function PromptInput(props: PromptInputProps) {
  const { t } = useI18n()
  const [, setIsFocused] = createSignal(false)
  const [mode, setMode] = createSignal<PromptMode>("normal")
  const [expandState, setExpandState] = createSignal<ExpandState>("normal")
  const [inputHeight, setInputHeight] = createSignal<number | null>(null)
  const [autoInputHeight, setAutoInputHeight] = createSignal<number | null>(null)
  const [isResizing, setIsResizing] = createSignal(false)
  const [sessionCenterWidthStep, setSessionCenterWidthStep] = createSignal<SessionCenterWidthStep | null>(null)
  const [isFileBrowserOpen, setIsFileBrowserOpen] = createSignal(false)
  const [activeChoice, setActiveChoice] = createSignal<ChatChoiceAskedPayload | null>(null)
  const [cliEntries, setCliEntries] = createSignal<WorkspaceExecResponse[]>([])
  const [cliRunning, setCliRunning] = createSignal(false)
  const SELECTION_INSERT_MAX_LENGTH = 2000
  const MAX_READABLE_PICKED_FILE_BYTES = 5 * 1024 * 1024
  let textareaRef: HTMLTextAreaElement | undefined
  let fileInputRef: HTMLInputElement | undefined
  let wrapperRef: HTMLDivElement | undefined
  let fieldContainerRef: HTMLDivElement | undefined
  let cliOutputRef: HTMLDivElement | undefined
  let cliStickToBottom = true
  let resizeDragState: ResizeDragState | undefined

  const worktreeForExec = () => {
    const sessionId = props.sessionId
    if (sessionId && sessionId !== "__no_session_draft__") {
      return getWorktreeSlugForSession(props.instanceId, sessionId)
    }
    return getDefaultWorktreeSlug(props.instanceId)
  }

  const toggleComposerMode = (next: PromptMode) => {
    setMode(next)
    if (next === "shell") {
      const current = inputHeight()
      if (current === null || current < MIN_CLI_FIELD_HEIGHT) {
        setInputHeight(Math.min(computeMaxFieldHeight(), DEFAULT_CLI_FIELD_HEIGHT))
      }
      cliStickToBottom = true
    }
    queueMicrotask(() => textareaRef?.focus())
  }

  const getPlaceholder = () => {
    if (mode() === "shell") {
      return t("promptInput.placeholder.shell")
    }
    return t("promptInput.placeholder.default")
  }

  const compactAutosizeEnabled = () => {
    const widthStep = sessionCenterWidthStep()
    return (
      mode() !== "shell" &&
      props.compactLayout &&
      expandState() === "normal" &&
      inputHeight() === null &&
      widthStep === "narrow"
    )
  }

  const effectiveInputHeight = () => inputHeight() ?? autoInputHeight()

  const fieldHeightStyle = () => {
    if (mode() === "shell" && expandState() !== "expanded") {
      const height = effectiveInputHeight() ?? DEFAULT_CLI_FIELD_HEIGHT
      const next = Math.max(MIN_CLI_FIELD_HEIGHT, height)
      return { height: `${next}px`, "min-height": `${MIN_CLI_FIELD_HEIGHT}px` }
    }
    const height = effectiveInputHeight()
    if (height === null) return undefined
    if (inputHeight() !== null) return { height: `${height}px`, "min-height": `${height}px` }
    return { height: `${height}px` }
  }

  const textareaHeightStyle = () => {
    if (mode() === "shell") {
      return {
        height: "auto",
        "min-height": "48px",
        "max-height": "6rem",
        "overflow-y": "auto" as const,
      }
    }
    const height = effectiveInputHeight()
    if (height === null) return undefined
    const overflowY: "auto" | "hidden" = inputHeight() !== null || height >= DEFAULT_PROMPT_FIELD_HEIGHT ? "auto" : "hidden"
    if (inputHeight() !== null) {
      return {
        height: `${height}px`,
        "min-height": `${height}px`,
        "overflow-y": overflowY,
      }
    }
    return { height: `${height}px`, "overflow-y": overflowY }
  }

  const textareaRows = () => {
    if (mode() === "shell") return 1
    if (expandState() === "expanded") return props.compactLayout ? 10 : 15
    return compactAutosizeEnabled() ? 2 : 3
  }

  const syncCliOutputScroll = () => {
    const el = cliOutputRef
    if (!el || !cliStickToBottom) return
    el.scrollTop = el.scrollHeight
  }

  const handleCliOutputScroll = () => {
    const el = cliOutputRef
    if (!el) return
    cliStickToBottom = el.scrollHeight - el.scrollTop - el.clientHeight <= CLI_STICK_TO_BOTTOM_PX
  }

  const stopCliScrollBleed = (event: WheelEvent | TouchEvent) => {
    event.stopPropagation()
  }

  const syncCompactAutoHeight = () => {
    const textarea = textareaRef
    if (!textarea || !compactAutosizeEnabled()) {
      setAutoInputHeight(null)
      return
    }

    const previousHeight = textarea.style.height
    textarea.style.height = "auto"
    const measuredHeight = textarea.scrollHeight
    textarea.style.height = previousHeight
    const nextHeight = Math.min(DEFAULT_PROMPT_FIELD_HEIGHT, measuredHeight)
    setAutoInputHeight(nextHeight)
  }

  const promptState = usePromptState({
    instanceId: () => props.instanceId,
    sessionId: () => props.sessionId,
    instanceFolder: () => props.instanceFolder,
  })

  const {
    prompt,
    setPrompt,
    clearPrompt,
    draftLoadedNonce,
    history,
    historyIndex,
    recordHistoryEntry,
    clearHistoryDraft,
    resetHistoryNavigation,
    selectPreviousHistory,
    selectNextHistory,
  } = promptState

  onMount(() => {
    const sessionCenter = wrapperRef?.closest("[data-session-center-width]") as HTMLElement | null
    if (!sessionCenter) return

    const syncWidthStep = () => {
      setSessionCenterWidthStep(getSessionCenterWidthStep(sessionCenter.getBoundingClientRect().width))
    }

    syncWidthStep()

    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver(syncWidthStep)
    observer.observe(sessionCenter)
    onCleanup(() => observer.disconnect())
  })

  createEffect(() => {
    prompt()
    expandState()
    inputHeight()
    props.compactLayout
    sessionCenterWidthStep()
    queueMicrotask(syncCompactAutoHeight)
  })

  const {
    attachments,
    isDragging,
    handlePaste,
    handleDragOver,
    handleDragLeave,
    handleDrop,
    handleFileSelection,
    handleFilePathAttachment,
    syncAttachmentCounters,
    handleExpandTextAttachment,
    handleRemoveAttachment,
  } = usePromptAttachments({
    instanceId: () => props.instanceId,
    sessionId: () => props.sessionId,
    instanceFolder: () => props.instanceFolder,
    prompt,
    setPrompt,
    getTextarea: () => textareaRef ?? null,
    disabled: () => Boolean(props.disabled),
  })

  createEffect(() => {
    if (!props.registerPromptInputApi) return
    const api: PromptInputApi = {
      insertSelection: (text: string, mode: PromptInsertMode) => {
        if (mode === "code") {
          insertCodeSelection(text)
        } else {
          insertQuotedSelection(text)
        }
      },
      insertComment: (text: string) => {
        const normalized = (text ?? "").replace(/\r/g, "").trim()
        if (!normalized) return
        insertBlockContent(`${normalized}\n\n`)
      },
      expandTextAttachment: (attachmentId: string) => {
        const attachment = attachments().find((a) => a.id === attachmentId)
        if (!attachment) return
        handleExpandTextAttachment(attachment)
      },
      removeAttachment: (attachmentId: string) => {
        handleRemoveAttachment(attachmentId)
      },
      setPromptText: (text: string, opts?: { focus?: boolean }) => {
        const textarea = textareaRef
        if (textarea) {
          textarea.value = text
          textarea.dispatchEvent(new Event("input", { bubbles: true }))
          if (opts?.focus) {
            try {
              textarea.focus({ preventScroll: true } as any)
            } catch {
              textarea.focus()
            }
          }
          return
        }

        setPrompt(text)
        if (opts?.focus) {
          setTimeout(() => {
            api.focus()
          }, 0)
        }
      },
      focus: () => {
        const textarea = textareaRef
        if (!textarea || textarea.disabled) return
        try {
          textarea.focus({ preventScroll: true } as any)
        } catch {
          textarea.focus()
        }
      },
    }
    const cleanup = props.registerPromptInputApi(api)
    onCleanup(() => {
      if (typeof cleanup === "function") {
        cleanup()
      }
    })
  })

  const instanceAgents = () => agents().get(props.instanceId) || []

  const promptPicker = usePromptPicker({
    instanceId: () => props.instanceId,
    sessionId: () => props.sessionId,
    instanceFolder: () => props.instanceFolder,
    prompt,
    setPrompt,
    getTextarea: () => textareaRef ?? null,
    instanceAgents,
    commands: () => [...getCommands(props.instanceId), ...Array.from(getBuiltInCommands().entries()).map(([name, cmd]) => ({ name, description: cmd.description } as any))],
  })

  const {
    showPicker,
    pickerMode,
    searchQuery,
    ignoredAtPositions,
    setShowPicker,
    setPickerMode,
    setSearchQuery,
    setAtPosition,
    setIgnoredAtPositions,
    handleInput,
    handlePickerSelect,
    handlePickerClose,
  } = promptPicker

  createEffect(
    on(
      draftLoadedNonce,
      () => {
        // Session switch resets (picker/counters/ignored positions) stay in the component.
        setInputHeight(null)
        setIgnoredAtPositions(new Set<number>())
        setShowPicker(false)
        setPickerMode("mention")
        setAtPosition(null)
        setSearchQuery("")

        syncAttachmentCounters(prompt())
      },
      { defer: true },
    ),
  )

  // SSE choice event listeners
  createEffect(() => {
    const instanceId = props.instanceId

    const choiceAskedHandler: typeof sseManager.onChoiceAsked = (id, event) => {
      if (id !== instanceId) return
      const payload = event.properties?.payload
      if (payload) {
        setActiveChoice(payload)
      }
    }

    const choiceRepliedHandler: typeof sseManager.onChoiceReplied = (id) => {
      if (id !== instanceId) return
      setActiveChoice(null)
    }

    const choiceExpiredHandler: typeof sseManager.onChoiceExpired = (id) => {
      if (id !== instanceId) return
      setActiveChoice(null)
    }

    sseManager.onChoiceAsked = choiceAskedHandler
    sseManager.onChoiceReplied = choiceRepliedHandler
    sseManager.onChoiceExpired = choiceExpiredHandler

    onCleanup(() => {
      if (sseManager.onChoiceAsked === choiceAskedHandler) {
        sseManager.onChoiceAsked = undefined
      }
      if (sseManager.onChoiceReplied === choiceRepliedHandler) {
        sseManager.onChoiceReplied = undefined
      }
      if (sseManager.onChoiceExpired === choiceExpiredHandler) {
        sseManager.onChoiceExpired = undefined
      }
    })
  })

  // ── Quick action prompt pickup ─────────────────────────────────
  // When a quick-action card is selected, the shared signal is set.
  // We detect the change, populate the textarea, select all text so the
  // user can quickly replace bracketed placeholders, then clear the
  // signal so it doesn't re-fire.
  createEffect(() => {
    const qaPrompt = getQuickActionPrompt()
    if (!qaPrompt || qaPrompt === prompt()) return
    clearQuickActionPrompt()

    // Read the ref fresh inside the effect and after the microtask,
    // since the textarea is always mounted by the time this fires.
    const ta = textareaRef
    if (!ta) {
      // Textarea not yet mounted — fall back to signal-based set.
      setPrompt(qaPrompt)
      return
    }

    ta.value = qaPrompt
    ta.dispatchEvent(new Event("input", { bubbles: true }))

    // Defer focus + select-all so the DOM has settled after the
    // input event. Read the ref again to satisfy TypeScript narrowing.
    queueMicrotask(() => {
      const el = textareaRef
      if (!el) return
      try {
        el.focus({ preventScroll: true } as any)
      } catch {
        el.focus()
      }
      el.setSelectionRange(0, el.value.length)
    })
  })

  const isCoarsePointer = () => {
    if (typeof window === "undefined") return false
    return Boolean(window.matchMedia?.("(pointer: coarse)")?.matches)
  }

  const isTouchOnlyPointer = () => {
    if (typeof window === "undefined") return false
    return Boolean(window.matchMedia?.("(pointer: coarse)")?.matches && !window.matchMedia?.("(any-pointer: fine)")?.matches)
  }

  createEffect(() => {
    // Scope global "type-to-focus" behavior to the active, visible prompt only.
    if (typeof document === "undefined") return
    if (isCoarsePointer()) return
    if (props.isActive === false) return
    if (props.disabled) return

    const handleGlobalKeyDown = (e: KeyboardEvent) => {
      const activeElement = document.activeElement as HTMLElement | null
      const targetElement = e.target instanceof HTMLElement ? e.target : null

      const isEditableElement = (element: HTMLElement | null) =>
        element?.tagName === "INPUT" ||
        element?.tagName === "TEXTAREA" ||
        element?.tagName === "SELECT" ||
        Boolean(element?.isContentEditable)

      const isInteractiveElement = (element: HTMLElement | null) =>
        Boolean(
          element?.closest(
            'button, a[href], summary, [role="button"], [role="link"], [role="menuitem"], [role="option"], [role="tab"], [tabindex]:not([tabindex="-1"])',
          ),
        )

      if (
        isEditableElement(activeElement) ||
        isEditableElement(targetElement) ||
        isInteractiveElement(activeElement) ||
        isInteractiveElement(targetElement)
      ) {
        return
      }

      const isModifierKey = e.ctrlKey || e.metaKey || e.altKey
      if (isModifierKey) return

      const isSpecialKey =
        e.key === "Tab" ||
        e.key === "Enter" ||
        e.key.startsWith("Arrow") ||
        e.key === "Backspace" ||
        e.key === "Delete"
      if (isSpecialKey) return

      const textarea = textareaRef
      if (!textarea || textarea.disabled) return

      // In session cache mode inactive panes are display:none; avoid stealing focus.
      if (textarea.offsetParent === null) return

      if (e.key.length === 1) {
        textarea.focus()
      }
    }

    document.addEventListener("keydown", handleGlobalKeyDown)
    onCleanup(() => {
      document.removeEventListener("keydown", handleGlobalKeyDown)
    })
  })

  function computeMaxFieldHeight(): number {
    if (typeof window === "undefined") {
      return mode() === "shell" ? DEFAULT_CLI_FIELD_HEIGHT : DEFAULT_PROMPT_FIELD_HEIGHT
    }

    const sessionCenter = wrapperRef?.closest("[data-session-center-width]")
    const availableHeight = sessionCenter?.getBoundingClientRect().height ?? window.innerHeight
    const maxHeight = Math.floor(availableHeight * MAX_PROMPT_FIELD_HEIGHT_RATIO)
    const floor = mode() === "shell" ? MIN_CLI_FIELD_HEIGHT : DEFAULT_PROMPT_FIELD_HEIGHT
    return Math.max(floor, maxHeight)
  }

  function handleResizeStart(event: PointerEvent) {
    event.preventDefault()
    const target = event.currentTarget as HTMLElement

    resizeDragState = {
      pointerId: event.pointerId,
      startY: event.clientY,
      startHeight: fieldContainerRef?.getBoundingClientRect().height ?? DEFAULT_PROMPT_FIELD_HEIGHT,
      maxHeight: computeMaxFieldHeight(),
    }

    setIsResizing(true)

    try {
      target.setPointerCapture(event.pointerId)
    } catch {
      resizeDragState = undefined
      setIsResizing(false)
    }
  }

  function handleResizeMove(event: PointerEvent) {
    if (!resizeDragState || resizeDragState.pointerId !== event.pointerId) return

    event.preventDefault()
    const deltaY = resizeDragState.startY - event.clientY
    const minHeight = mode() === "shell" ? MIN_CLI_FIELD_HEIGHT : DEFAULT_PROMPT_FIELD_HEIGHT
    const nextHeight = Math.max(
      minHeight,
      Math.min(resizeDragState.maxHeight, resizeDragState.startHeight + deltaY),
    )
    setInputHeight(nextHeight)
  }

  function handleResizeEnd(event: PointerEvent) {
    if (!resizeDragState || resizeDragState.pointerId !== event.pointerId) return

    event.preventDefault()
    resizeDragState = undefined
    setIsResizing(false)
    textareaRef?.focus()
  }

  onCleanup(() => {
    resizeDragState = undefined
  })

  async function runWorkspaceCli(command: string, historyEntry: string) {
    recordHistoryEntry(historyEntry)
    clearPrompt()
    clearHistoryDraft()
    setCliRunning(true)
    try {
      const result = await serverApi.execWorkspaceCommand(props.instanceId, command, {
        worktree: worktreeForExec(),
      })
      setCliEntries((prev) => [...prev, result].slice(-40))
    } catch (error) {
      log.error("Failed to run workspace command:", error)
      setPrompt(command)
      showAlertDialog(t("promptInput.cli.errorFallback"), {
        title: t("promptInput.cli.errorTitle"),
        detail: error instanceof Error ? error.message : String(error),
      })
    } finally {
      setCliRunning(false)
      queueMicrotask(() => {
        syncCliOutputScroll()
        textareaRef?.focus()
      })
    }
  }

  createEffect(() => {
    cliEntries()
    cliRunning()
    queueMicrotask(syncCliOutputScroll)
  })

  async function handleSend() {
    const text = prompt().trim()
    const currentAttachments = attachments()
    if (props.disabled || cliRunning() || (!text && currentAttachments.length === 0)) return

    const isShellMode = mode() === "shell"

    // Slash command routing (match OpenCode TUI): only run if the command exists.
    const isSlashCandidate = !isShellMode && text.startsWith("/")
    const firstSpace = isSlashCandidate ? text.indexOf(" ") : -1
    const commandToken = isSlashCandidate ? (firstSpace === -1 ? text : text.slice(0, firstSpace)) : ""
    const commandName = isSlashCandidate ? commandToken.slice(1) : ""
    const commandArgs = isSlashCandidate ? (firstSpace === -1 ? "" : text.slice(firstSpace + 1).trimStart()) : ""

    const isKnownSlashCommand =
      isSlashCandidate &&
      commandName.length > 0 &&
      (getCommands(props.instanceId).some((cmd) => cmd.name === commandName) ||
        getBuiltInCommands().has(commandName))

    const submission = preparePromptSubmission({
      mode: isKnownSlashCommand ? "slash" : isShellMode ? "shell" : "message",
      text,
      attachments: currentAttachments,
      commandToken,
      commandArgs,
    })
    const resolvedCommandArgs = submission.resolvedCommandArgs
    const submitPrompt = submission.submitPrompt
    const historyEntry = submission.historyEntry

    const refreshHistory = () => recordHistoryEntry(historyEntry)

    if (isShellMode) {
      await runWorkspaceCli(submitPrompt, historyEntry)
      return
    }

    setExpandState("normal")
    setInputHeight(null)
    clearPrompt()
    clearHistoryDraft()
    setMode("normal")

    // Ignore attachments for slash commands, but keep them for next prompt.
    if (!isKnownSlashCommand) {
      clearAttachments(props.instanceId, props.sessionId)
      syncAttachmentCounters("")
      setIgnoredAtPositions(new Set<number>())
    } else {
      const consumedIds = getConsumedPastedTextAttachmentIds(commandArgs, currentAttachments)
      for (const attachmentId of consumedIds) {
        removeAttachment(props.instanceId, props.sessionId, attachmentId)
      }
      syncAttachmentCounters("")
      setIgnoredAtPositions(new Set<number>())
    }

    clearHistoryDraft()

    if (isKnownSlashCommand) {
      // Record attempted slash commands even if execution fails.
      void refreshHistory()
    }

    try {
      if (isKnownSlashCommand) {
        if (props.onCommand) {
          await props.onCommand(commandName, resolvedCommandArgs)
        } else if (getBuiltInCommands().has(commandName)) {
          // Execute built-in slash command action
          const builtIn = getBuiltInCommands().get(commandName)
          if (builtIn) {
            await builtIn.action()
          }
        } else {
          await executeCustomCommand(props.instanceId, props.sessionId, commandName, resolvedCommandArgs)
        }
      } else {
        await props.onSend(submitPrompt, currentAttachments)
      }
      if (!isKnownSlashCommand) {
        void refreshHistory()
      }
    } catch (error) {
      log.error("Failed to send message:", error)
      showAlertDialog(t("promptInput.send.errorFallback"), {
        title: t("promptInput.send.errorTitle"),
        detail: error instanceof Error ? error.message : String(error),
        variant: "error",
      })
    } finally {
      if (!isTouchOnlyPointer()) {
        textareaRef?.focus()
      }
    }
  }

  function handleAbort() {
    if (!props.onAbortSession || !props.isSessionBusy) return
    void props.onAbortSession()
  }

  function handleExpandToggle(nextState: "normal" | "expanded") {
    setInputHeight(null)
    setExpandState(nextState)
    // Keep focus on textarea
    textareaRef?.focus()
  }

  function clearTextareaWithUndo() {
    const textarea = textareaRef
    if (!textarea || textarea.disabled) return false

    textarea.focus()
    textarea.setSelectionRange(0, textarea.value.length)

    let cleared = false
    try {
      cleared = typeof document !== "undefined" && typeof document.execCommand === "function" && document.execCommand("delete")
    } catch {
      cleared = false
    }
    if (!cleared || textarea.value.length > 0) {
      textarea.value = ""
    }

    textarea.dispatchEvent(new Event("input", { bubbles: true }))
    return cleared
  }

  function handleClearPrompt() {
    resetHistoryNavigation()
    if (!clearTextareaWithUndo()) {
      clearPrompt()
    }
    clearHistoryDraft()
    setShowPicker(false)
    setPickerMode("mention")
    setAtPosition(null)
    setSearchQuery("")
    setIgnoredAtPositions(new Set<number>())
    syncAttachmentCounters("")
    textareaRef?.focus()
  }

  async function handleAttachFiles() {
    if (props.disabled) return
    if (isDesktopHost() && isLocalWindow()) {
      fileInputRef?.click()
      return
    }
    setIsFileBrowserOpen(true)
  }

  async function handleFileBrowserSelect(path: string, entry?: FileSystemEntry) {
    if (props.disabled) return
    if (typeof entry?.size === "number" && entry.size > MAX_READABLE_PICKED_FILE_BYTES) {
      showAlertDialog(t("promptInput.attachFiles.tooLarge.one"), {
        title: t("promptInput.attachFiles.skipped.title"),
        variant: "warning",
      })
      textareaRef?.focus()
      return
    }
    try {
      const filePath = entry?.path ?? path
      const displayPath = entry?.absolutePath ?? path
      const response = await serverApi.readFileSystemFile(filePath, { encoding: "base64" })
      handleFilePathAttachment(displayPath, response.contents, { encoding: response.encoding })
      setIsFileBrowserOpen(false)
    } catch (error) {
      log.error("Failed to attach selected file:", error)
      showAlertDialog(error instanceof Error ? error.message : String(error), {
        title: t("promptInput.attachFiles.errorTitle"),
        variant: "error",
      })
    } finally {
      textareaRef?.focus()
    }
  }

  function handleFileInputChange(event: Event) {
    const input = event.currentTarget as HTMLInputElement
    if (props.disabled) {
      input.value = ""
      return
    }
    handleFileSelection(input.files)
    input.value = ""
  }

  function insertBlockContent(block: string) {
    const textarea = textareaRef
    const current = prompt()
    const start = textarea ? textarea.selectionStart : current.length
    const end = textarea ? textarea.selectionEnd : current.length
    const before = current.substring(0, start)
    const after = current.substring(end)
    const needsLeading = before.length > 0 && !before.endsWith("\n") ? "\n" : ""
    const insertion = `${needsLeading}${block}`
    const nextValue = before + insertion + after

    setPrompt(nextValue)
    setShowPicker(false)
    setAtPosition(null)

    if (textarea) {
      setTimeout(() => {
        const cursor = before.length + insertion.length
        textarea.focus()
        textarea.setSelectionRange(cursor, cursor)
      }, 0)
    }
  }

  function insertQuotedSelection(rawText: string) {
    const normalized = (rawText ?? "").replace(/\r/g, "").trim()
    if (!normalized) return
    const limited =
      normalized.length > SELECTION_INSERT_MAX_LENGTH
        ? normalized.slice(0, SELECTION_INSERT_MAX_LENGTH).trimEnd()
        : normalized
    const lines = limited
      .split(/\n/)
      .map((line) => line.trim())
      .filter((line) => line.length > 0)
    if (lines.length === 0) return

    const blockquote = lines.map((line) => `> ${line}`).join("\n")
    if (!blockquote) return

    // End the blockquote with a blank line so the user's next line
    // doesn't get parsed as a lazy continuation of the quote.
    insertBlockContent(`${blockquote}\n\n`)
  }

  function insertCodeSelection(rawText: string) {
    const normalized = (rawText ?? "").replace(/\r/g, "")
    const limited =
      normalized.length > SELECTION_INSERT_MAX_LENGTH
        ? normalized.slice(0, SELECTION_INSERT_MAX_LENGTH)
        : normalized
    const trimmed = limited.replace(/^\n+/, "").replace(/\n+$/, "")
    if (!trimmed) return

    const block = "```\n" + trimmed + "\n```\n\n"
    insertBlockContent(block)
  }

  const canStop = () => Boolean(props.isSessionBusy && props.onAbortSession)

  const hasHistory = () => history().length > 0
  const canHistoryGoPrevious = () => hasHistory() && (historyIndex() === -1 || historyIndex() < history().length - 1)
  const canHistoryGoNext = () => historyIndex() >= 0

  const canSend = () => {
    if (props.disabled || cliRunning()) return false
    const hasText = prompt().trim().length > 0
    if (mode() === "shell") return hasText
    return hasText || attachments().length > 0
  }

  const canClearPrompt = () => prompt().length > 0

  const shellHint = () =>
    mode() === "shell"
      ? { key: "Esc", text: t("promptInput.hints.shell.exit") }
      : { key: "!", text: t("promptInput.hints.shell.enable") }
  const commandHint = () => ({ key: "/", text: t("promptInput.hints.commands") })

  const submitOnEnter = () => preferences().promptSubmitOnEnter

  const handleKeyDown = usePromptKeyDown({
    getTextarea: () => textareaRef ?? null,
    prompt,
    setPrompt,
    mode,
    setMode: toggleComposerMode,
    isPickerOpen: showPicker,
    closePicker: handlePickerClose,
    ignoredAtPositions,
    setIgnoredAtPositions,
    getAttachments: attachments,
    removeAttachment: (attachmentId) => removeAttachment(props.instanceId, props.sessionId, attachmentId),
    submitOnEnter,
    onSend: () => void handleSend(),
    selectPreviousHistory: (force) =>
      selectPreviousHistory({ force, isPickerOpen: showPicker(), getTextarea: () => textareaRef ?? null }),
    selectNextHistory: (force) =>
      selectNextHistory({ force, isPickerOpen: showPicker(), getTextarea: () => textareaRef ?? null }),
  })

  const shouldShowOverlay = () => prompt().length === 0

  const showToolbarModeToggle = () => {
    const step = sessionCenterWidthStep()
    if (step === "narrow") return false
    if (step === "medium" || step === "wide") return true
    if (typeof window !== "undefined") return window.innerWidth >= 768
    return true
  }

  const ModeToggle = () => (
    <div class="prompt-mode-toggle" role="group" aria-label={t("promptInput.modeToggle.ariaLabel")}>
      <button
        type="button"
        class={`prompt-mode-toggle-button ${mode() === "normal" ? "is-active" : ""}`}
        onClick={() => toggleComposerMode("normal")}
        aria-pressed={mode() === "normal"}
        title={t("promptInput.modeToggle.chat")}
      >
        <MessageSquare class="h-4 w-4" aria-hidden="true" />
        <span class="prompt-mode-toggle-label">{t("promptInput.modeToggle.chat")}</span>
      </button>
      <button
        type="button"
        class={`prompt-mode-toggle-button ${mode() === "shell" ? "is-active" : ""}`}
        onClick={() => toggleComposerMode("shell")}
        aria-pressed={mode() === "shell"}
        title={t("promptInput.modeToggle.cli")}
      >
        <Terminal class="h-4 w-4" aria-hidden="true" />
        <span class="prompt-mode-toggle-label">{t("promptInput.modeToggle.cli")}</span>
      </button>
    </div>
  )

  const voiceConversation = useVoiceConversation({
    instanceId: props.instanceId,
    sessionId: props.sessionId,
    voice: () => preferences().conversationVoice,
    onTranscript: (entry) => {
      if ((preferences().showPromptVoiceInput ?? true) && entry.text.trim()) {
        void props.onSend(entry.text, [])
      }
    },
  })
  const showVoiceConversation = () =>
    preferences().showPromptVoiceInput
  const conversationModeEnabled = () => isConversationModeEnabled(props.instanceId)
  const showConversationToggle = () => showVoiceConversation() || conversationModeEnabled()
  const conversationModeButtonTitle = () =>
    conversationModeEnabled()
      ? t("promptInput.conversationMode.disable.title")
      : t("promptInput.conversationMode.enable.title")

  const instance = () => getActiveInstance()

  // ── Prompt Recommendations ──────────────────────────────────────
  // When the user clicks a recommendation, populate the textarea with
  // the suggested prompt text and focus the input so they can edit or send.
  const handleRecommendationSelect = (recommendationPrompt: string) => {
    const textarea = textareaRef
    if (textarea) {
      textarea.value = recommendationPrompt
      textarea.dispatchEvent(new Event("input", { bubbles: true }))
      queueMicrotask(() => {
        try {
          textarea.focus({ preventScroll: true } as any)
        } catch {
          textarea.focus()
        }
        // Auto-scroll to end so the user sees the full prompt
        textarea.scrollTop = textarea.scrollHeight
      })
    } else {
      setPrompt(recommendationPrompt)
    }
  }

  // Auto-restore previous voice conversation session on mount
  createEffect(() => {
    const sid = props.sessionId
    // Skip draft/placeholder session IDs — they have no real recordings
    if (sid && sid !== "__no_session_draft__" && (preferences().showPromptVoiceInput ?? false)) {
      if (preferences().showPromptVoiceInput) {
        void voiceConversation.restoreSession(sid)
      }
    }
  })

  // ── Recommendation trigger: agent finished responding ───────────
  // Watch for busy → idle transitions. When the agent finishes responding,
  // pull the last assistant message and generate predictive suggestions.
  let prevBusy = false
  createEffect(() => {
    const busy = props.isSessionBusy
    const wasJustBusy = prevBusy && !busy
    prevBusy = Boolean(busy)

    if (!wasJustBusy) return

    // Small delay to let the final message render in the store
    const timer = setTimeout(() => {
      try {
        const store = messageStoreBus.getOrCreate(props.instanceId)
        const messageIds = store.getSessionMessageIds(props.sessionId)
        if (!messageIds || messageIds.length === 0) return

        // Walk backwards to find the last assistant message
        for (let i = messageIds.length - 1; i >= 0; i--) {
          const msg = store.getMessage(messageIds[i])
          if (msg && msg.role === "assistant") {
            // Extract text from message parts
            const textParts: string[] = []
            for (const partId of msg.partIds) {
              const partRecord = msg.parts[partId]
              if (!partRecord?.data) continue
              const data = partRecord.data as any
              if (data.type === "text" && typeof data.text === "string") {
                textParts.push(data.text)
              }
            }
            const fullText = textParts.join("\n")
            if (fullText.trim().length > 0) {
              generateRecommendations(fullText)
            }
            return
          }
        }
      } catch (err) {
        log.log("Failed to generate prompt recommendations:", err)
      }
    }, 500)

    onCleanup(() => clearTimeout(timer))
  })

  // Reset recommendations when session changes
  createEffect(() => {
    const sid = props.sessionId
    if (sid) {
      resetRecommendations()
    }
  })

  return (
    <div class="prompt-input-container">
      <Show when={showToolbarModeToggle()}>
        <div class="prompt-composer-toolbar">
          <ModeToggle />
        </div>
      </Show>
      <PromptRecommendationBar onSelect={handleRecommendationSelect} />
      <div
        ref={wrapperRef}
        class={`prompt-input-wrapper relative ${isDragging() ? "border-2" : ""}`}
        data-compact-layout={props.compactLayout ? "true" : undefined}
        style={
          isDragging()
            ? "border-color: var(--accent-primary); background-color: color-mix(in oklab, var(--accent-primary) 8%, transparent);"
            : ""
        }
        onDragOver={handleDragOver}
        onDragLeave={handleDragLeave}
        onDrop={handleDrop}
      >
        <Show when={showPicker() && instance()}>
          <Suspense fallback={null}>
            <LazyUnifiedPicker
              open={showPicker()}
              mode={pickerMode()}
              onClose={handlePickerClose}
              onSelect={handlePickerSelect}
              onSubmitWithoutSelection={() => {
                handlePickerClose()
                void handleSend()
              }}
              agents={instanceAgents()}
              commands={[...getCommands(props.instanceId), ...Array.from(getBuiltInCommands().entries()).map(([name, cmd]) => ({ name, description: cmd.description } as any))]}
              instanceClient={instance()!.client}
              searchQuery={searchQuery()}
              textareaRef={textareaRef}
              workspaceId={props.instanceId}
            />
          </Suspense>
        </Show>

        <div class="prompt-input-main flex flex-1 flex-col">
          <div
            ref={fieldContainerRef}
            class={`prompt-input-field-container ${expandState() === "expanded" ? "is-expanded" : ""} ${effectiveInputHeight() !== null || mode() === "shell" ? "is-resized" : ""} ${mode() === "shell" ? "is-cli" : ""}`}
            style={fieldHeightStyle()}
          >
            <div
              class={`prompt-resize-handle ${isResizing() ? "is-resizing" : ""}`}
              onPointerDown={handleResizeStart}
              onPointerMove={handleResizeMove}
              onPointerUp={handleResizeEnd}
              onPointerCancel={handleResizeEnd}
              aria-hidden="true"
              role="presentation"
              title={t("promptInput.resizeHandle.title")}
            />

            <div
              class={`prompt-input-field ${expandState() === "expanded" ? "is-expanded" : ""} ${mode() === "shell" ? "is-cli" : ""}`}
              style={fieldHeightStyle()}
            >
              <Show when={mode() === "shell"}>
                <div class="local-cli-panel">
                  <div class="local-cli-cwd" title={props.instanceFolder}>
                    {t("promptInput.cli.cwdLabel")}: {props.instanceFolder}
                  </div>
                  <div
                    ref={cliOutputRef}
                    class="local-cli-output"
                    role="log"
                    tabindex="0"
                    aria-live="polite"
                    aria-relevant="additions"
                    onScroll={handleCliOutputScroll}
                    onWheel={stopCliScrollBleed}
                    onTouchMove={stopCliScrollBleed}
                  >
                    <Show
                      when={cliEntries().length > 0}
                      fallback={
                        <div class="local-cli-empty">{t("promptInput.cli.empty")}</div>
                      }
                    >
                      <For each={cliEntries()}>
                        {(entry) => (
                          <div class={`local-cli-block ${entry.timedOut || (entry.exitCode ?? 0) !== 0 ? "is-error" : ""}`}>
                            <div class="local-cli-command">$ {entry.command}</div>
                            <Show when={entry.stdout}>
                              <pre class="local-cli-stream">{entry.stdout}</pre>
                            </Show>
                            <Show when={entry.stderr}>
                              <pre class="local-cli-stream local-cli-stderr">{entry.stderr}</pre>
                            </Show>
                            <div class="local-cli-meta">
                              {entry.timedOut
                                ? t("promptInput.cli.timedOut")
                                : t("promptInput.cli.exitCode", { code: entry.exitCode ?? 0 })}
                            </div>
                          </div>
                        )}
                      </For>
                    </Show>
                    <Show when={cliRunning()}>
                      <div class="local-cli-running">{t("promptInput.cli.running")}</div>
                    </Show>
                  </div>
                </div>
              </Show>
              <textarea
                ref={textareaRef}
                class={`prompt-input ${mode() === "shell" ? "shell-mode" : ""} ${expandState() === "expanded" ? "is-expanded" : ""}`}
                dir="auto"
                placeholder={getPlaceholder()}
                value={prompt()}
                onInput={handleInput}
                onKeyDown={handleKeyDown}
                onPaste={handlePaste}
                onFocus={() => setIsFocused(true)}
                onBlur={() => setIsFocused(false)}
                disabled={props.disabled || cliRunning()}
                rows={textareaRows()}
                spellcheck={false}
                autocorrect="off"
                autoCapitalize="off"
                autocomplete="off"
                enterkeyhint={mode() === "shell" ? "go" : "enter"}
                inputMode={mode() === "shell" ? "text" : undefined}
                style={textareaHeightStyle()}
              />
              <div class="prompt-expand-button-inline">
                <ExpandButton
                  expandState={expandState}
                  onToggleExpand={handleExpandToggle}
                />
              </div>
              <button
                type="button"
                class="prompt-clear-button prompt-clear-button-inline"
                onClick={handleClearPrompt}
                disabled={!canClearPrompt()}
                aria-label={t("promptInput.clear.ariaLabel")}
                title={t("promptInput.clear.title")}
              >
                <X class="h-4 w-4" aria-hidden="true" />
              </button>
              <Show when={shouldShowOverlay()}>
                <div class={`prompt-input-overlay keyboard-hints ${mode() === "shell" ? "shell-mode" : ""}`}>
                  <Show
                    when={props.escapeInDebounce}
                    fallback={
                      <>
                        <span class="prompt-overlay-text">
                          <Show
                            when={submitOnEnter()}
                            fallback={
                              <>
                                <Kbd>Enter</Kbd> {t("promptInput.overlay.newLine")} • <Kbd shortcut="cmd+enter" /> {t("promptInput.overlay.send")}
                              </>
                            }
                          >
                            <>
                              <Kbd>Enter</Kbd> {t("promptInput.overlay.send")} • <Kbd shortcut="cmd+enter" /> {t("promptInput.overlay.newLine")}
                            </>
                          </Show>
                          {" "}• <Kbd>↑↓</Kbd> {t("promptInput.overlay.history")}
                        </span>
                        <Show when={attachments().length > 0}>
                          <span class="prompt-overlay-text prompt-overlay-muted">{t("promptInput.overlay.attachments", { count: attachments().length })}</span>
                        </Show>
                        <span class="prompt-overlay-text">
                          • <Kbd>{shellHint().key}</Kbd> {shellHint().text}
                        </span>
                        <Show when={mode() !== "shell"}>
                          <span class="prompt-overlay-text">
                            • <Kbd>{commandHint().key}</Kbd> {commandHint().text}
                          </span>
                        </Show>
                        <Show when={mode() === "shell"}>
                          <span class="prompt-overlay-shell-active">{t("promptInput.overlay.shellModeActive")}</span>
                        </Show>
                      </>
                    }
                  >
                    <>
                      <span class="prompt-overlay-text prompt-overlay-warning">
                        {t("promptInput.overlay.press")} <Kbd>Esc</Kbd> {t("promptInput.overlay.againToAbort")}
                      </span>
                      <Show when={mode() === "shell"}>
                        <span class="prompt-overlay-shell-active">{t("promptInput.overlay.shellModeActive")}</span>
                      </Show>
                    </>
                  </Show>
                </div>
              </Show>
            </div>
          </div>
          <Show when={activeChoice()}>
            <ChoiceBar
              choice={activeChoice()}
              onSelect={(value) => {
                setActiveChoice(null)
              }}
              onDismiss={() => setActiveChoice(null)}
            />
          </Show>
        </div>

        <div class="prompt-input-actions">
          <div class="prompt-nav-buttons">
            <div class="prompt-nav-column prompt-nav-column-left">
              <Show when={!showToolbarModeToggle()}>
                <ModeToggle />
              </Show>
              <Show when={showVoiceConversation()}>
                <VoiceConversationButton
                  instanceId={props.instanceId}
                  onStart={() => void voiceConversation.startConversation()}
                  onPause={voiceConversation.pauseConversation}
                  onResume={voiceConversation.resumeConversation}
                  onStop={() => void voiceConversation.stopConversation()}
                  onOpenMonitor={() => {
                    openChannelMonitorTab()
                    selectMonitorTab()
                  }}
                  disabled={Boolean(props.disabled)}
                />
              </Show>
              <input
                ref={fileInputRef}
                type="file"
                multiple
                class="sr-only"
                tabindex="-1"
                disabled={props.disabled}
                onChange={handleFileInputChange}
              />
              <button
                type="button"
                class="prompt-attach-button"
                onClick={handleAttachFiles}
                disabled={props.disabled}
                aria-label={t("promptInput.attachFiles.ariaLabel")}
                title={t("promptInput.attachFiles.title")}
              >
                <Paperclip class="h-4 w-4" aria-hidden="true" />
              </button>
            </div>
            <div class="prompt-nav-column prompt-nav-column-right">
              <Show when={hasHistory()}>
                <button
                  type="button"
                  class="prompt-history-button"
                  onClick={() =>
                    selectPreviousHistory({
                      force: true,
                      isPickerOpen: showPicker(),
                      getTextarea: () => textareaRef,
                    })
                  }
                  disabled={!canHistoryGoPrevious()}
                  aria-label={t("promptInput.history.previousAriaLabel")}
                >
                  <ArrowBigUp class="h-5 w-5" aria-hidden="true" />
                </button>
                <button
                  type="button"
                  class="prompt-history-button"
                  onClick={() =>
                    selectNextHistory({
                      force: true,
                      isPickerOpen: showPicker(),
                      getTextarea: () => textareaRef,
                    })
                  }
                  disabled={!canHistoryGoNext()}
                  aria-label={t("promptInput.history.nextAriaLabel")}
                >
                  <ArrowBigDown class="h-5 w-5" aria-hidden="true" />
                </button>
              </Show>
            </div>
          </div>
        </div>

        <div class="prompt-input-primary-actions">
          <button
            type="button"
            class="stop-button"
            classList={{ "pause-button": Boolean(props.isSubagentSession) }}
            onClick={handleAbort}
            disabled={!canStop()}
            aria-label={props.isSubagentSession ? t("promptInput.pauseSession.ariaLabel") : t("promptInput.stopSession.ariaLabel")}
            title={props.isSubagentSession ? t("promptInput.pauseSession.title") : t("promptInput.stopSession.title")}
          >
            <Show
              when={props.isSubagentSession}
              fallback={
                <svg class="stop-icon" viewBox="0 0 20 20" fill="currentColor" aria-hidden="true">
                  <rect x="4" y="4" width="12" height="12" rx="2" />
                </svg>
              }
            >
              <svg class="stop-icon pause-icon" viewBox="0 0 20 20" fill="currentColor" aria-hidden="true">
                <rect x="4" y="3" width="4" height="14" rx="1" />
                <rect x="12" y="3" width="4" height="14" rx="1" />
              </svg>
            </Show>
          </button>
          <button
            type="button"
            class={`send-button ${mode() === "shell" ? "shell-mode" : ""}`}
            onClick={handleSend}
            disabled={!canSend()}
            aria-label={mode() === "shell" ? t("promptInput.cli.runAriaLabel") : t("promptInput.send.ariaLabel")}
          >
            <Show
              when={mode() === "shell"}
              fallback={<span class="send-icon">▶</span>}
            >
              <svg class="shell-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <path stroke-linecap="round" stroke-linejoin="round" d="M5 8l5 4-5 4" />
                <path stroke-linecap="round" stroke-linejoin="round" d="M13 16h6" />
              </svg>
            </Show>
          </button>
        </div>
      </div>

      <DirectoryBrowserDialog
        open={isFileBrowserOpen()}
        mode="files"
        title={t("promptInput.attachFiles.dialogTitle")}
        onClose={() => {
          setIsFileBrowserOpen(false)
          textareaRef?.focus()
        }}
        onSelect={(path, entry) => void handleFileBrowserSelect(path, entry)}
        maxFileBytes={MAX_READABLE_PICKED_FILE_BYTES}
        initialPath={props.instanceFolder}
      />

    </div>
  )
}
