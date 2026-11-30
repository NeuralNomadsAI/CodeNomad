import { For, createSignal, Show, createEffect, createMemo, on, onCleanup, untrack, type Accessor, type JSXElement } from "solid-js"
import { createStore, reconcile, unwrap } from "solid-js/store"
import { ArrowRightSquare, Check, ChevronRight, Copy, Hourglass, Loader2, Volume2, WrapText, XCircle } from "lucide-solid"
import { stringify as stringifyYaml } from "yaml"
import { messageStoreBus } from "../stores/message-v2/bus"
import { useTheme } from "../lib/theme"
import { useGlobalCache } from "../lib/hooks/use-global-cache"
import { useConfig } from "../stores/preferences"
import { activeInterruption } from "../stores/instances"
import { getFormQueue } from "../stores/forms"
import { copyToClipboard } from "../lib/clipboard"
import { getSessionMessageRenderCache } from "../lib/message-render-cache"
import type { PermissionRequest } from "../types/permission"
import { useI18n } from "../lib/i18n"
import { resolveToolRenderer } from "./tool-call/renderers"
import { resolveToolExpansionDefault, resolveToolVisibility } from "./tool-call/tool-registry"
import { resolveFormToolTarget } from "./form-request-tool-target"
import { createDiffContentRenderer } from "./tool-call/diff-render"
import { createMarkdownContentRenderer } from "./tool-call/markdown-render"
import { extractDiagnosticsView, diagnosticFileName } from "./tool-call/diagnostics"
import { renderDiagnosticsSection } from "./tool-call/diagnostics-section"
import type {
  DiffPayload,
  ToolCallPart,
  ToolOutputChrome,
  ToolRendererContext,
  ToolScrollHelpers,
} from "./tool-call/types"
import {
  buildToolSpeechText,
  formatToolInputForCopy,
  formatToolInputForRender,
  getToolName,
  getToolTitleDetail,
  hasVisibleText,
  limitToolTitleForRender,
  TOOL_OUTPUT_RENDER_CHARACTER_LIMIT,
  getDefaultToolAction,
  readToolStatePayload,
} from "./tool-call/utils"
import { BoundedText } from "./hidden-text"
import type { RecordTextRevealTarget } from "../stores/message-v2/record-display-cache"
import { scheduleFrameBatchedMount } from "../lib/frame-batch-schedule"
import { getLogger } from "../lib/logger"
import { useSpeech } from "../lib/hooks/use-speech"
import { createFollowScroll } from "../lib/follow-scroll"
import ActionOverflowMenu, { type ActionOverflowMenuItem } from "./action-overflow-menu"
import { observeActionOverflow } from "./measured-action-overflow"
import { observeToolStatusCompaction } from "./tool-status-compaction"
import SpeechActionButton from "./speech-action-button"
import { ToolOutputImages } from "./tool-call/output-images"
import { PartDuration } from "./part-duration"
import { getPartEndedAt, getPartStartedAt } from "../lib/message-timing"
import { isToolImageContent } from "../lib/tool-content"

const log = getLogger("session")

import type { ToolState } from "../types/tool-state"

const TOOL_CALL_CACHE_SCOPE = "tool-call"

function makeRenderCacheKey(
  toolCallId?: string | null,
  messageId?: string,
  partId?: string | null,
  variant = "default",
) {
  const messageComponent = messageId ?? "unknown-message"
  const toolCallComponent = partId ?? toolCallId ?? "unknown-tool-call"
  return `${messageComponent}:${toolCallComponent}:${variant}`
}

function makeTextRevealTarget(instanceId: string, messageId: string | undefined, partId: string, section: string): RecordTextRevealTarget {
  return { instanceId, messageId: messageId ?? "", partId, section }
}


interface ToolCallProps {
  toolCall: ToolCallPart
  toolCallId?: string
  messageId?: string
  messageVersion?: number
  partVersion?: number
  instanceId: string
  sessionId: string
  isActive?: Accessor<boolean>
  onContentRendered?: () => void
  /**
   * When true, tool call starts collapsed regardless of user preferences.
   * Users can still expand/collapse manually.
   */
  forceCollapsed?: boolean
  /**
   * When true, the card ignores the per-tool Message content visibility and
   * stays visible: used by user-authored shell messages, which render through
   * this card but must not disappear when agent shell tool calls are hidden.
   */
  ignoreToolVisibility?: boolean
  headerAction?: JSXElement
  headerMenuItems?: () => ActionOverflowMenuItem[]
 }

function ToolStatusIndicator(props: { status: Accessor<string>; t: ReturnType<typeof useI18n>["t"] }) {
  const resolvedStatus = () => {
    const value = props.status()
    return value === "running" || value === "completed" || value === "error" ? value : "pending"
  }
  const isVisible = (value: string) => resolvedStatus() === value
  const label = () => props.t(`toolCall.status.${resolvedStatus()}`)

  return (
    <span class="tool-call-header-status" role="status" aria-label={label()} title={label()} data-status={resolvedStatus()}>
      <span class="tool-call-header-status-icon" aria-hidden="true" style={{ display: isVisible("pending") ? "inline-flex" : "none" }}>
        <Hourglass class="w-4 h-4" />
      </span>
      <span class="tool-call-header-status-icon" aria-hidden="true" style={{ display: isVisible("running") ? "inline-flex" : "none" }}>
        <span class="inline-flex animate-spin"><Loader2 class="w-4 h-4" /></span>
      </span>
      <span class="tool-call-header-status-icon" aria-hidden="true" style={{ display: isVisible("completed") ? "inline-flex" : "none" }}>
        <Check class="w-4 h-4" />
      </span>
      <span class="tool-call-header-status-icon" aria-hidden="true" style={{ display: isVisible("error") ? "inline-flex" : "none" }}>
        <XCircle class="w-4 h-4" />
      </span>
      <span class="tool-call-header-status-label">{label()}</span>
    </span>
  )
}

function ToolCallDetails(props: {
  toolCallMemo: () => ToolCallPart
  toolState: () => ToolState | undefined
  toolName: () => string
  toolCallIdentifier: () => string
  instanceId: string
  sessionId: string
  isActive?: Accessor<boolean>
  messageId?: string
  messageVersion?: number
  partVersion?: number
  onContentRendered?: () => void
  preferences: ReturnType<typeof useConfig>["preferences"]
  setDiffViewMode: ReturnType<typeof useConfig>["setDiffViewMode"]
  isDark: () => boolean
  t: ReturnType<typeof useI18n>["t"]
  store: () => ReturnType<typeof messageStoreBus.getOrCreate>
  pendingPermission: () => { permission: PermissionRequest; active: boolean } | undefined
  isPermissionActive: () => boolean
  hasToolInput: () => boolean
  isToolInputVisible: () => boolean
  toolInput: () => Record<string, any> | undefined
  inputSectionExpanded: () => boolean
  outputSectionExpanded: () => boolean
  outputWrapEnabled: Accessor<boolean>
  toggleOutputWrap: () => void
  toggleInputSection: () => void
  toggleOutputSection: () => void
  toolCallRootEl: () => HTMLDivElement | undefined
  scrollTopSnapshot: () => number
  setScrollTopSnapshot: (next: number) => void
}) {
  const messageVersionAccessor = createMemo(() => props.messageVersion)
  const partVersionAccessor = createMemo(() => props.partVersion)

  const cacheContext = createMemo(() => ({
    toolCallId: props.toolCallIdentifier(),
    messageId: props.messageId,
    partId: props.toolCallMemo()?.id ?? null,
  }))

  const cacheVersion = createMemo(() => {
    if (typeof props.partVersion === "number") {
      return String(props.partVersion)
    }
    if (typeof props.messageVersion === "number") {
      return String(props.messageVersion)
    }
    return "noversion"
  })

  const createVariantCache = (variant: string) =>
    useGlobalCache({
      instanceId: () => props.instanceId,
      sessionId: () => props.sessionId,
      scope: TOOL_CALL_CACHE_SCOPE,
      cacheId: () => {
        const context = cacheContext()
        return makeRenderCacheKey(context.toolCallId || undefined, context.messageId, context.partId, variant)
      },
      version: cacheVersion,
    })

  const diffCache = createVariantCache("diff")
  const permissionDiffCache = createVariantCache("permission-diff")
  const textRevealTarget = (section: string) => makeTextRevealTarget(props.instanceId, props.messageId, props.toolCallIdentifier(), section)


  const followScroll = createFollowScroll({
    getScrollTopSnapshot: props.scrollTopSnapshot,
    setScrollTopSnapshot: props.setScrollTopSnapshot,
    sentinelClassName: "tool-call-scroll-sentinel",
  })

  const scrollHelpers: ToolScrollHelpers = {
    registerContainer: (element, options) => {
      followScroll.registerContainer(element, options)
    },
    handleScroll: followScroll.handleScroll,
    renderSentinel: followScroll.renderSentinel,
    restoreAfterRender: followScroll.restoreAfterRender,
  }

  const handleScrollRendered = () => {
    scrollHelpers.restoreAfterRender()
  }


  const status = () => props.toolState()?.status || ""

  const toolInputDisplay = createMemo((): { content: string; language: string } | null => {
    const input = props.toolInput()
    if (!input) return null
    if (!props.inputSectionExpanded()) return { content: "", language: "json" }
    const formatted = formatToolInputForRender(input)
    if (!formatted || !hasVisibleText(formatted.text)) return null
    return { content: formatted.text, language: formatted.language ?? "text" }
  })

  const renderer = createMemo(() => resolveToolRenderer(props.toolName()))

  const { renderDiffContent } = createDiffContentRenderer({
    toolState: props.toolState,
    preferences: props.preferences,
    setDiffViewMode: props.setDiffViewMode,
    isDark: props.isDark,
    t: props.t,
    diffCache,
    permissionDiffCache,
    textRevealTarget,
    scrollHelpers,
    handleScrollRendered,
    onContentRendered: props.onContentRendered,
  })

  const { renderMarkdownContent } = createMarkdownContentRenderer({
    toolState: props.toolState,
    partId: props.toolCallIdentifier,
    partVersion: partVersionAccessor,
    instanceId: props.instanceId,
    sessionId: props.sessionId,
    textRevealTarget,
    isDark: props.isDark,
    scrollHelpers,
    handleScrollRendered,
    onContentRendered: props.onContentRendered,
  })

  const renderOutputMarkdownContent: ToolRendererContext["renderMarkdown"] = (options) =>
    renderMarkdownContent({ ...options, wrap: options.wrap ?? props.outputWrapEnabled() })

  const rendererContext: ToolRendererContext = {
    toolCall: props.toolCallMemo,
    toolState: props.toolState,
    toolName: props.toolName,
    get instanceId() { return props.instanceId },
    get sessionId() { return props.sessionId },
    isActive: () => props.isActive?.() ?? true,
    t: props.t,
    messageVersion: messageVersionAccessor,
    partVersion: partVersionAccessor,
    textRevealTarget,
    renderMarkdown: renderOutputMarkdownContent,
    renderDiff: renderDiffContent,
    renderToolCall: (options) => {
      if (!options?.toolCall) return null
      return (
        <ToolCall
          toolCall={options.toolCall}
          toolCallId={options.toolCall.id}
          messageId={options.messageId}
          messageVersion={options.messageVersion}
          partVersion={options.partVersion}
          instanceId={props.instanceId}
          sessionId={options.sessionId}
          isActive={rendererContext.isActive}
          onContentRendered={props.onContentRendered}
          forceCollapsed={options.forceCollapsed}
        />
      )
    },
    outputWrapEnabled: props.outputWrapEnabled,
    scrollHelpers,
    onContentRendered: props.onContentRendered,
  }

  let previousPartVersion: number | undefined
  createEffect(() => {
    const version = partVersionAccessor()
    if (version === undefined) {
      return
    }
    if (previousPartVersion !== undefined && version === previousPartVersion) {
      return
    }
    previousPartVersion = version
    scrollHelpers.restoreAfterRender()
  })

  createEffect(() => {
    if (followScroll.autoScroll()) {
      scrollHelpers.restoreAfterRender()
    }
  })

  const renderToolBody = () => {
    const body = renderer().renderBody(rendererContext)
    const state = props.toolState()
    if (state?.status !== "completed" || !state.content?.some(isToolImageContent)) return body
    return <>{body}<ToolOutputImages instanceId={props.instanceId} state={props.toolState()} onContentRendered={() => {
      scrollHelpers.restoreAfterRender()
      props.onContentRendered?.()
    }} /></>
  }

  const outputChrome = createMemo<ToolOutputChrome>(() => renderer().getOutputChrome?.(rendererContext) ?? {})
  const resolveOutputCopyText = () => outputChrome().copyText || outputChrome().getCopyText?.() || ""
  const canCopyOutput = () => outputChrome().hasCopyText ?? Boolean(outputChrome().copyText || outputChrome().getCopyText)

  const renderError = () => {
    const state = props.toolState()
    if (state?.status === "error" && state.error) {
      const error = renderer().getErrorText?.(rendererContext) ?? state.error
      const truncated = error.length > TOOL_OUTPUT_RENDER_CHARACTER_LIMIT
      return (
        <div class="tool-call-error-content">
          <BoundedText source={error} revealTarget={textRevealTarget("error")}>
            {(text) => (
              <div>
                <strong>{props.t("toolCall.error.label")}</strong> {text()}
                <Show when={truncated}>
                  <button type="button" class="tool-call-header-icon-button tool-call-io-copy" onClick={(event) => void copyIoText(event, error)} aria-label={props.t("toolCall.io.copyOutputAriaLabel")} title={props.t("toolCall.io.copyOutputTitle")}>
                    <Copy class="w-3.5 h-3.5" aria-hidden="true" />
                  </button>
                </Show>
              </div>
            )}
          </BoundedText>
        </div>
      )
    }
    return null
  }

  const shouldShowPendingMessage = () => {
    const tool = props.toolName()
    return status() === "pending" && !props.pendingPermission() && tool !== "todowrite"
  }

  const copyIoText = async (event: MouseEvent, text?: string | null) => {
    event.preventDefault()
    event.stopPropagation()
    if (!text) return
    await copyToClipboard(text)
  }

  const copyToolInput = async (event: MouseEvent) => {
    await copyIoText(event, formatToolInputForCopy(props.toolInput())?.text)
  }

  const outputWrapTitle = () =>
    props.outputWrapEnabled()
      ? props.t("toolCall.diff.disableWordWrap")
      : props.t("toolCall.diff.enableWordWrap")

  const renderIoHeader = (options: {
    title: () => string
    language?: () => string | null | undefined
    expanded: () => boolean
    onToggle: () => void
    copyText?: () => string | null | undefined
    copyTitle?: () => string
    copyAriaLabel?: () => string
    onCopy?: (event: MouseEvent) => void
    actions?: () => JSXElement
  }) => (
    <div class="tool-call-io-header">
      <button type="button" class="tool-call-io-toggle" aria-expanded={options.expanded()} onClick={options.onToggle}>
        <ChevronRight class="tool-call-io-disclosure disclosure-chevron" aria-hidden="true" />
        <span class="tool-call-io-title">{options.title()}</span>
        <Show when={options.language?.()}>
          {(language) => <span class="tool-call-io-language">{language()}</span>}
        </Show>
      </button>

      <Show when={options.actions?.()}>
        {(actions) => <span class="tool-call-io-actions">{actions()}</span>}
      </Show>

      <Show when={Boolean(options.copyText?.() || options.onCopy)}>
        <button
          type="button"
          class="tool-call-header-icon-button tool-call-io-copy"
          onClick={(event) => options.onCopy ? options.onCopy(event) : void copyIoText(event, options.copyText?.())}
          aria-label={options.copyAriaLabel?.() ?? props.t("toolCall.io.copyOutputAriaLabel")}
          title={options.copyTitle?.() ?? props.t("toolCall.io.copyOutputTitle")}
        >
          <Copy class="w-3.5 h-3.5" aria-hidden="true" />
        </button>
      </Show>
    </div>
  )

  const shouldUseToolHeaderOutputControls = () => Boolean(outputChrome().wrapToggle)

  const renderOutputRail = () => (
    <div class="tool-call-output-rail">
      <button
        type="button"
        class="tool-call-header-icon-button icon-toggle"
        onClick={props.toggleOutputWrap}
        aria-label={outputWrapTitle()}
        aria-pressed={props.outputWrapEnabled()}
        title={outputWrapTitle()}
      >
        <WrapText class="w-3.5 h-3.5" aria-hidden="true" />
      </button>
    </div>
  )

  const renderOutputIoBody = (body: JSXElement, error: JSXElement, showPending: boolean) => (
    <div class="tool-call-io-body" data-suppress-inner-header={outputChrome().suppressInnerHeader === false ? undefined : "true"}>
      {body}
      {error}

      <Show when={showPending}>
        <div class="tool-call-pending-message">
          <span class="spinner-small"></span>
          <span>{props.t("toolCall.pending.waitingToRun")}</span>
        </div>
      </Show>
    </div>
  )

  const renderCurrentOutputIoBody = () => renderOutputIoBody(renderToolBody(), renderError(), shouldShowPendingMessage())

  const renderToolOutputBody = () => {
    const body = renderToolBody()
    const error = renderError()
    const showPending = shouldShowPendingMessage()
    const chrome = outputChrome()

    if (!body && !error && !showPending) {
      return null
    }

    if (chrome.wrapToggle) {
      return (
        <div class="tool-call-body tool-call-output-shell">
          {renderOutputRail()}
          {renderOutputIoBody(body, error, showPending)}
        </div>
      )
    }

    return (
      <div class="tool-call-body">
        {body}
        {error}

        <Show when={showPending}>
          <div class="tool-call-pending-message">
            <span class="spinner-small"></span>
            <span>{props.t("toolCall.pending.waitingToRun")}</span>
          </div>
        </Show>
      </div>
    )
  }

  return (
    <div class="tool-call-details">
      <Show
        when={props.isToolInputVisible() && props.hasToolInput()}
        fallback={renderToolOutputBody()}
      >
        <div class="tool-call-body">
          <div class="tool-call-io-sections">
            <div class="tool-call-io-section">
              {(() => {
                return renderIoHeader({
                  title: () => props.t("toolCall.io.input"),
                  language: () => toolInputDisplay()?.language,
                  expanded: props.inputSectionExpanded,
                  onToggle: props.toggleInputSection,
                  onCopy: copyToolInput,
                  copyTitle: () => props.t("toolCall.io.copyInputTitle"),
                  copyAriaLabel: () => props.t("toolCall.io.copyInputAriaLabel"),
                })
              })()}

              <Show when={props.inputSectionExpanded()}>
                <div class="tool-call-io-body" data-suppress-inner-header="true">
                  {(() => {
                    const input = toolInputDisplay()
                    if (!input) return null
                    return renderMarkdownContent({ content: input.content, codeLanguage: input.language, cacheKey: "input" })
                  })()}
                </div>
              </Show>
            </div>

            <div class="tool-call-io-section">
              <Show when={!shouldUseToolHeaderOutputControls()}>
                {renderIoHeader({
                    title: () => outputChrome().title || props.t("toolCall.io.output"),
                    language: () => outputChrome().language,
                    expanded: props.outputSectionExpanded,
                    onToggle: props.toggleOutputSection,
                    copyText: () => outputChrome().copyText,
                    onCopy: canCopyOutput() ? (event) => void copyIoText(event, resolveOutputCopyText()) : undefined,
                    copyTitle: () => props.t("toolCall.io.copyOutputTitle"),
                    copyAriaLabel: () => props.t("toolCall.io.copyOutputAriaLabel"),
                    actions: () => outputChrome().actions,
                  })}
              </Show>

              <Show when={shouldUseToolHeaderOutputControls() || props.outputSectionExpanded()}>
                {shouldUseToolHeaderOutputControls() ? (
                  <div class="tool-call-output-shell">
                    {renderOutputRail()}
                    {renderCurrentOutputIoBody()}
                  </div>
                ) : renderCurrentOutputIoBody()}
              </Show>
            </div>
          </div>
        </div>
      </Show>

    </div>
  )
}





export default function ToolCall(props: ToolCallProps) {
  const { preferences, setDiffViewMode } = useConfig()
  const { isDark } = useTheme()
  const { t } = useI18n()
  // Native page reprojections allocate fresh objects even for completed tools.
  // Reconcile their fields so unchanged output does not recreate its scroller
  // (and discard a held native gesture) when another message arrives.
  // Own the reconciled snapshot: reconcile must never mutate a record borrowed
  // from the shared message store, including nested input/metadata objects.
  const snapshotPart = () => structuredClone(unwrap(props.toolCall))
  const [renderPart, setRenderPart] = createStore({ part: snapshotPart() })
  createEffect(on(
    () => [props.toolCall, props.partVersion, props.messageVersion] as const,
    () => setRenderPart("part", reconcile(snapshotPart())),
    { defer: true },
  ))
  const toolCallMemo = () => renderPart.part
  const toolName = createMemo(() => toolCallMemo()?.tool || "")
  const toolCallIdentifier = createMemo(() => {
    const partId = toolCallMemo()?.id
    if (!partId) {
      throw new Error("Tool call requires a part id")
    }
    return partId
  })
  const toolState = createMemo(() => toolCallMemo()?.state)

  const store = createMemo(() => messageStoreBus.getOrCreate(props.instanceId))
  const activeRequest = createMemo(() => activeInterruption().get(props.instanceId) ?? null)

  const permissionState = createMemo(() => store().getPermissionState(props.messageId, toolCallIdentifier()))
  const pendingPermission = createMemo(() => {
    const state = permissionState()
    if (state) {
      return { permission: state.entry.permission, active: state.active }
    }
    return toolCallMemo()?.pendingPermission
  })

  const pendingForm = createMemo(() => getFormQueue(props.instanceId).find((form) => {
    if (form.sessionID !== props.sessionId || !props.messageId) return false
    const target = resolveFormToolTarget(form, store())
    return target?.messageId === props.messageId && target.partId === toolCallIdentifier()
  }))

  const diagnosticsVisibility = createMemo(() => preferences().diagnosticsExpansion || "expanded")
  const diagnosticsDefaultExpanded = createMemo(() => diagnosticsVisibility() === "expanded")
  const toolVisibility = createMemo(() => resolveToolVisibility(preferences(), toolCallMemo()?.tool || ""))

  const defaultExpandedForTool = createMemo(() => {
    if (props.forceCollapsed) {
      return false
    }
    const state = toolState()
    if (state?.status === "error") {
      return true
    }
    return resolveToolExpansionDefault(preferences(), toolCallMemo()?.tool || "")
  })

  const [userExpanded, setUserExpanded] = createSignal<boolean | null>(null)
  const [outputWrapEnabled, setOutputWrapEnabled] = createSignal(true)
  const toolInputsVisibility = createMemo(() => preferences().toolInputsVisibility || "collapsed")
  const [toolInputVisibilityOverride, setToolInputVisibilityOverride] = createSignal<"hidden" | "expanded" | null>(null)
  const effectiveToolInputsVisibility = createMemo(() => toolInputVisibilityOverride() ?? toolInputsVisibility())
  const isToolInputVisible = createMemo(() => effectiveToolInputsVisibility() !== "hidden")
  const inputDefaultExpanded = createMemo(() => effectiveToolInputsVisibility() === "expanded")
  const [inputSectionOverride, setInputSectionOverride] = createSignal<boolean | null>(null)
  const [outputSectionOverride, setOutputSectionOverride] = createSignal<boolean | null>(null)
  const inputSectionExpanded = () => {
    const override = inputSectionOverride()
    if (override !== null) return override
    return inputDefaultExpanded()
  }
  const outputSectionExpanded = () => {
    const override = outputSectionOverride()
    if (override !== null) return override
    return true
  }

  const renderer = createMemo(() => resolveToolRenderer(toolName()))
  const renderMarkdownStub: ToolRendererContext["renderMarkdown"] = () => null
  const renderDiffStub: ToolRendererContext["renderDiff"] = () => null
  const renderToolCallStub: NonNullable<ToolRendererContext["renderToolCall"]> = () => null
  // Session-scoped fields read lazily: a card row can be reused across a session
  // switch (same message and part ids), and a captured plain string would keep
  // reading the previous session's transcript for the rest of its life.
  const headerRendererContext: ToolRendererContext = {
    toolCall: toolCallMemo,
    toolState,
    toolName,
    get instanceId() { return props.instanceId },
    get sessionId() { return props.sessionId },
    t,
    messageVersion: () => props.messageVersion,
    partVersion: () => props.partVersion,
    textRevealTarget: (section) => makeTextRevealTarget(props.instanceId, props.messageId, toolCallIdentifier(), section),
    renderMarkdown: renderMarkdownStub,
    renderDiff: renderDiffStub,
    renderToolCall: renderToolCallStub,
    outputWrapEnabled,
    scrollHelpers: undefined,
  }

  // A renderer can own the header's display status when the part's own status is not the
  // user-facing truth: a background subagent launch acknowledges at once, and the child
  // session's reports carry the real state shared by every card that continued it.
  const headerStatus = createMemo(() => renderer().getHeaderStatus?.(headerRendererContext) ?? null)
  const displayStatus = (): ToolState["status"] | "" => headerStatus()?.status ?? toolState()?.status ?? ""
  const displayEndedAt = () => {
    // An override owns the end fully: its part already completed at the launch
    // acknowledgement, and that instant must never freeze the live duration.
    const override = headerStatus()
    if (override) return override.endedAt
    const partStatus = toolState()?.status
    return partStatus === "completed" || partStatus === "error" ? getPartEndedAt(toolCallMemo() as any) : undefined
  }

  const isPermissionActive = createMemo(() => {
    const pending = pendingPermission()
    if (!pending?.permission) return false
    if (pending.active) return true
    const active = activeRequest()
    return active?.kind === "permission" && active.id === pending.permission.id
  })

  const hasPendingForm = createMemo(() => Boolean(pendingForm()))

  const isToolVisible = createMemo(() => {
    if (hasPendingForm()) return false
    if (toolName() === "question" && (toolState()?.status === "running" || toolState()?.status === "pending")) return false
    if (props.ignoreToolVisibility) return true
    return toolVisibility() !== "hidden"
  })

  const expanded = () => {
    const override = userExpanded()
    if (override !== null) return override
    return defaultExpandedForTool()
  }

  // A session switch mounts dozens of expanded tool bodies at once; rendering
  // every body inside the mounting task blocks the main thread for seconds.
  // The header mounts immediately and a default-expanded settled body joins
  // over the next frames. User interaction, live and failed tools render at
  // once, and any user expansion state releases the wait for this instance.
  // A remount (message-list growth on send, row recycling, switching back to
  // a viewed session) must not re-defer a body that already released once:
  // its render caches are warm, so mounting is cheap and re-deferring would
  // only blank the body for a few frames. The release state lives in the
  // session render cache, whose lifecycle bounds it to the session.
  // The birth check reads only the part's own status: an overridden header
  // status must first evaluate inside a tracked render, never in this
  // untracked setup, or its memo would freeze on a transient store state.
  const toolBodyReleaseKey = () => `${props.messageId ?? "unknown-message"}\u0000${props.toolCall.id ?? props.toolCallId ?? ""}`
  const releaseBodyMount = () => {
    setBodyMountReleased(true)
    if (props.instanceId && props.sessionId) {
      getSessionMessageRenderCache(props.instanceId, props.sessionId).releasedToolBodies.add(toolBodyReleaseKey())
    }
  }
  const [bodyMountReleased, setBodyMountReleased] = createSignal(
    untrack(() => userExpanded() !== null || !defaultExpandedForTool()
      || toolState()?.status === "running" || toolState()?.status === "error"
      || (Boolean(props.instanceId && props.sessionId && props.messageId)
        && getSessionMessageRenderCache(props.instanceId!, props.sessionId!).releasedToolBodies.has(toolBodyReleaseKey()))),
  )
  if (!bodyMountReleased()) {
    let bodyMountDisposed = false
    onCleanup(() => { bodyMountDisposed = true })
    scheduleFrameBatchedMount(() => {
      if (!bodyMountDisposed) releaseBodyMount()
    })
  }
  createEffect(on(userExpanded, () => { releaseBodyMount() }, { defer: true }))
  // A live or failed tool mounts its body at once even when the deferred
  // state began while it was still pending.
  createEffect(() => {
    const status = displayStatus()
    if (status === "running" || status === "error") releaseBodyMount()
  })

  const toolInput = createMemo(() => {
    const state = toolState()
    return readToolStatePayload(state).input
  })

  const hasToolInput = createMemo(() => {
    const input = toolInput()
    if (!input) return false
    for (const key in input) if (Object.prototype.hasOwnProperty.call(input, key)) return true
    return false
  })

  const [toolCallRootEl, setToolCallRootEl] = createSignal<HTMLDivElement | undefined>()
  const [scrollTopSnapshot, setScrollTopSnapshot] = createSignal(0)
  const [diagnosticsOverride, setDiagnosticsOverride] = createSignal<boolean | undefined>(undefined)

  const diagnosticsExpanded = () => {
    const override = diagnosticsOverride()
    if (override !== undefined) return override
    return diagnosticsDefaultExpanded()
  }
  const diagnosticsView = createMemo(() => extractDiagnosticsView(toolState()))

  const toggleInputSection = () => {
    setInputSectionOverride((prev) => {
      const current = prev === null ? inputSectionExpanded() : prev
      return !current
    })
  }

  const toggleOutputSection = () => {
    setOutputSectionOverride((prev) => {
      const current = prev === null ? outputSectionExpanded() : prev
      return !current
    })
  }

  const toggleOutputWrap = () => setOutputWrapEnabled((enabled) => !enabled)

  const statusClass = () => {
    const status = displayStatus() || "pending"
    return `tool-call-status-${status}`
  }

  const combinedStatusClass = () => {
    const base = statusClass()
    return pendingPermission() || pendingForm() ? `${base} tool-call-awaiting-permission` : base
  }

  function toggle() {
    setUserExpanded((prev) => {
      const current = prev === null ? defaultExpandedForTool() : prev
      return !current
    })
  }

  createEffect(() => {
    // When global preference changes, reset per-tool-call overrides so palette changes apply.
    toolInputsVisibility()
    setToolInputVisibilityOverride(null)
    setInputSectionOverride(null)
    setOutputSectionOverride(null)
  })

  const getRendererAction = () => renderer().getAction?.(headerRendererContext) ?? getDefaultToolAction(toolName())
  const headerOutputChrome = createMemo(() => renderer().getOutputChrome?.(headerRendererContext) ?? {})


  const renderToolTitle = () => {
    const state = toolState()
    if (!state || state.status === "pending") return getRendererAction()
    return renderer().getTitle?.(headerRendererContext) || getToolName(toolName())
  }

  const toolTypeLabel = createMemo(() => toolName())
  const renderedToolTypeLabel = createMemo(() => limitToolTitleForRender(toolTypeLabel()))

  const headerTitleDetail = createMemo(() => getToolTitleDetail(renderToolTitle(), toolName()))

  const headerText = createMemo(() => {
    // Keep this as a memo so copy always matches what's rendered.
    const typeLabel = toolTypeLabel()
    const detail = headerTitleDetail()
    return [typeLabel, detail].filter(Boolean).join(" ")
  })
  const renderedHeaderTitleDetail = createMemo(() => limitToolTitleForRender(headerTitleDetail()))

  const headerCopyText = () => headerOutputChrome().copyText || headerOutputChrome().getCopyText?.() || ""
  const canCopyHeaderOutput = () => headerOutputChrome().hasCopyText ?? Boolean(headerOutputChrome().copyText || headerOutputChrome().getCopyText)
  const speechText = createMemo(() =>
    buildToolSpeechText({
      title: headerText(),
      state: toolState(),
      t,
    }),
  )

  const speech = useSpeech({
    id: () => `${props.instanceId}:${props.sessionId}:${props.messageId ?? "message"}:${toolCallIdentifier()}`,
    text: speechText,
  })

  const canSpeakToolCall = () => speechText().trim().length > 0 && speech.canUseSpeech()

  const handleCopyHeader = async (event: MouseEvent) => {
    event.preventDefault()
    event.stopPropagation()
    const text = headerCopyText()
    if (!text) return
    await copyToClipboard(text)
  }

  const buildActionMenuItems = (includePrimaryActions = false): ActionOverflowMenuItem[] => {
    const items: ActionOverflowMenuItem[] = []

    if (hasToolInput()) {
      items.push({
        key: "toggle-input",
        label: isToolInputVisible() ? t("toolCall.header.hideInputTitle") : t("toolCall.header.showInputTitle"),
        icon: <ArrowRightSquare class="w-3.5 h-3.5" aria-hidden="true" />,
        onSelect: () => {
          if (!expanded()) toggle()
          const currentlyVisible = isToolInputVisible()
          setToolInputVisibilityOverride(currentlyVisible ? "hidden" : "expanded")
        },
      })
    }

    if (includePrimaryActions) {
      if (canCopyHeaderOutput()) {
        items.push({
          key: "copy",
          label: t("toolCall.header.copyOutputTitle"),
          icon: <Copy class="w-3.5 h-3.5" aria-hidden="true" />,
          onSelect: async () => {
            const text = headerCopyText()
            if (!text) return
            await copyToClipboard(text)
          },
        })
      }

      if (canSpeakToolCall()) {
        items.push({
          key: "speak",
          label: speech.buttonTitle(),
          icon: <Volume2 class="w-3.5 h-3.5" aria-hidden="true" />,
          onSelect: () => void speech.toggle(),
        })
      }
    }

    items.push(...(props.headerMenuItems?.() ?? []))

    return items
  }

  // Memoized so tool-state events do not rebuild the item array (and its icon
  // DOM) for every subscriber: re-evaluating on each store update would remount
  // every header action through <For>.
  const secondaryActionItems = createMemo(() => buildActionMenuItems(false))
  const overflowEligibleItems = createMemo(() => buildActionMenuItems(true))

  const status = () => displayStatus()

  return (
    <Show when={isToolVisible()}>
      <div

        ref={(element) => {
        setToolCallRootEl(element || undefined)
      }}
      class={`tool-call ${combinedStatusClass()}`}
      data-part-type="tool"
      data-tool-name={toolName()}
      data-instance-id={props.instanceId}
        data-session-id={props.sessionId}
        data-message-id={props.messageId}
        data-part-id={toolCallIdentifier()}
      >
      <Show when={!hasPendingForm()}>
        <div class="tool-call-header" ref={observeActionOverflow} data-action-overflow={overflowEligibleItems().length >= 2 ? "true" : undefined}>
        <button
          type="button"
          class="tool-call-header-toggle"
          onClick={toggle}
          aria-expanded={expanded()}
        >
          <ChevronRight class="tool-call-disclosure disclosure-chevron" aria-hidden="true" />
          <span class="tool-call-summary" ref={observeToolStatusCompaction}>
            <span class="tool-call-summary-type">{renderedToolTypeLabel()}</span>
            <Show when={renderedHeaderTitleDetail()}>
              {(detail) => <span class="tool-call-summary-title">{detail()}</span>}
            </Show>
            <ToolStatusIndicator status={status} t={t} />
            <PartDuration
              startedAt={getPartStartedAt(toolCallMemo() as any)}
              endedAt={displayEndedAt()}
              running={status() === "running"}
            />
          </span>
        </button>

        <Show when={canCopyHeaderOutput()}>
          <button
            type="button"
            class="tool-call-header-icon-button tool-call-header-copy"
            onClick={handleCopyHeader}
            aria-label={t("toolCall.header.copyOutputAriaLabel")}
            title={t("toolCall.header.copyOutputTitle")}
          >
            <Copy class="w-3.5 h-3.5" aria-hidden="true" />
          </button>
        </Show>

        <Show when={canSpeakToolCall()}>
          <SpeechActionButton
            class="tool-call-header-icon-button tool-call-header-copy"
            onClick={() => void speech.toggle()}
            title={speech.buttonTitle()}
            isLoading={speech.isLoading()}
            isPlaying={speech.isPlaying()}
          />
        </Show>

        <Show when={props.headerAction}>
          {(action) => <span class="tool-call-header-action">{action()}</span>}
        </Show>

        <For each={secondaryActionItems()}>
          {(item) => (
            <button
              type="button"
              class="tool-call-header-icon-button tool-call-header-copy"
              disabled={item.disabled}
              onClick={(event) => {
                event.preventDefault()
                event.stopPropagation()
                void item.onSelect()
              }}
              onPointerEnter={() => item.onMouseEnter?.()}
              onPointerLeave={() => item.onMouseLeave?.()}
              aria-label={item.label}
              title={item.label}
            >
              {item.icon}
            </button>
          )}
        </For>
        <ActionOverflowMenu
          items={overflowEligibleItems()}
          label={t("messageItem.actions.more")}
          triggerClass="tool-call-header-icon-button tool-call-header-copy action-overflow-narrow"
          minItems={2}
        />
        </div>
      </Show>

      <Show when={!hasPendingForm() && expanded() && bodyMountReleased()}>
        <ToolCallDetails
          toolCallMemo={toolCallMemo}
          toolState={toolState}
          toolName={toolName}
          toolCallIdentifier={toolCallIdentifier}
          instanceId={props.instanceId}
          sessionId={props.sessionId}
          isActive={props.isActive}
          messageId={props.messageId}
          messageVersion={props.messageVersion}
          partVersion={props.partVersion}
          onContentRendered={props.onContentRendered}
          preferences={preferences}
          setDiffViewMode={setDiffViewMode}
          isDark={isDark}
          t={t}
          store={store}
          pendingPermission={pendingPermission}
          isPermissionActive={isPermissionActive}
          hasToolInput={hasToolInput}
          isToolInputVisible={isToolInputVisible}
          toolInput={toolInput}
          inputSectionExpanded={inputSectionExpanded}
          outputSectionExpanded={outputSectionExpanded}
          outputWrapEnabled={outputWrapEnabled}
          toggleOutputWrap={toggleOutputWrap}
          toggleInputSection={toggleInputSection}
          toggleOutputSection={toggleOutputSection}
          toolCallRootEl={toolCallRootEl}
          scrollTopSnapshot={scrollTopSnapshot}
          setScrollTopSnapshot={setScrollTopSnapshot}
        />
      </Show>
 
      <Show when={!hasPendingForm() && (diagnosticsView().entries.length > 0 || diagnosticsView().truncated) && diagnosticsVisibility() !== "hidden"}>

        {renderDiagnosticsSection(
          t,
          diagnosticsView(),
          diagnosticsExpanded(),
          () => setDiagnosticsOverride((prev) => {
            const current = prev === undefined ? diagnosticsDefaultExpanded() : prev
            return !current
          }),
          diagnosticFileName(diagnosticsView().entries),
        )}
      </Show>

    </div>
    </Show>
  )
}
