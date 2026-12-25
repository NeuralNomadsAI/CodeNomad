import { DEFAULT_CONVERSATION_VOICE, normalizeConversationVoice } from "../lib/conversation-voice"
import { createContext, createMemo, createSignal, onMount, useContext } from "solid-js"
import type { Accessor, ParentComponent } from "solid-js"
import {
  readUseTauriNativeEventTransportPreference,
  writeUseTauriNativeEventTransportPreference,
} from "../lib/desktop-event-transport-preference"
import { storage, type OwnerBucket } from "../lib/storage"
import type { RemoteServerProfile } from '@codenomad/api-types'
import {
  ensureInstanceConfigLoaded,
  getInstanceConfig,
  updateInstanceConfig as updateInstanceData,
} from "./instance-config"
import { getLogger } from "../lib/logger"
import { ULTRON_SPEECH_DEFAULTS, OPENULTRON_SPEECH_DEFAULTS, resolveUltronVoice } from "../lib/ultron-speech-defaults"
import type { LocalEngineServerSettings } from "../lib/local-engine"
import { loadSpeechCapabilities, resetSpeechCapabilities } from "./speech"

const log = getLogger("actions")

type DeepReadonly<T> = T extends (...args: any[]) => unknown
  ? T
  : T extends Array<infer U>
    ? ReadonlyArray<DeepReadonly<U>>
    : T extends object
      ? { readonly [K in keyof T]: DeepReadonly<T[K]> }
      : T

export interface ModelPreference {
  providerId: string
  modelId: string
}

export type DiffViewMode = "split" | "unified"
export type ExpansionPreference = "expanded" | "collapsed"
export type ToolCallExpansionPreset = "minimal" | "balanced" | "detailed" | "everything"
export type ToolCallExpansionPresetSelection = ToolCallExpansionPreset | "custom"
export type ToolInputsVisibilityPreference = "hidden" | "collapsed" | "expanded"
export type ListeningMode = "local" | "all"
export type ServerLogLevel = "DEBUG" | "INFO" | "WARN" | "ERROR"
export type SpeechProviderPreference = "openai-compatible" | "deepgram" | "voxcpm" | "ultron" | "openultron"

/** Transcription source for the VoxCPM2 provider (VoxCPM2 itself is text-to-speech only). */
export type VoxCpmSttSource = "local" | "whisper" | "deepgram"

/** "VoxCPM2 (Local TTS)" provider settings (server config speech.voxcpm). */
export interface VoxCpmSpeechSettings {
  baseUrl?: string
  style?: string
  quality?: string
  speed?: number
  instructions?: string
  seed?: number
  sttSource: VoxCpmSttSource
  sttModel?: string
  /** A sidecar key is saved in settings (otherwise it's found automatically). */
  hasApiKey: boolean
  /** A Deepgram key is saved for transcription. */
  hasSttApiKey: boolean
}

/** Write-only fields: a string sets the secret, null clears it, absent keeps it. */
export type VoxCpmSpeechSettingsUpdate = Partial<Omit<VoxCpmSpeechSettings, "hasApiKey" | "hasSttApiKey">> & {
  apiKey?: string | null
  sttApiKey?: string | null
}
export type SpeechPlaybackMode = "streaming" | "buffered"
export type SpeechTtsFormat = "mp3" | "wav" | "opus" | "aac"

export interface ToolCallExpansionDefaults {
  preset: ToolCallExpansionPresetSelection
  thinking: ExpansionPreference
  tools: Record<string, ExpansionPreference>
}

export interface SpeechSettings {
  provider: SpeechProviderPreference
  apiKey?: string
  hasApiKey: boolean
  baseUrl?: string
  sttModel: string
  ttsModel: string
  ttsVoice: string
  playbackMode: SpeechPlaybackMode
  ttsFormat: SpeechTtsFormat
  voxcpm: VoxCpmSpeechSettings
  /** "OpenUltron (Local Voice)" provider settings (server config speech.openultron). */
  openultron?: OpenUltronSpeechSettings
}

/** "OpenUltron (Local Voice)" provider settings (server config speech.openultron). */
export interface OpenUltronSpeechSettings {
  baseUrl?: string
  voiceId?: string
  speed?: number
  sttLanguage?: string
}

/** Write-only fields for the OpenUltron block; absent keeps the stored value. */
export type OpenUltronSpeechSettingsUpdate = Partial<OpenUltronSpeechSettings>

export type SpeechSettingsUpdate = Partial<Omit<SpeechSettings, "apiKey" | "voxcpm" | "openultron">> & {
  apiKey?: string | null
  voxcpm?: VoxCpmSpeechSettingsUpdate
  openultron?: OpenUltronSpeechSettingsUpdate
}

export interface UiSettings {
  showThinkingBlocks: boolean
  showKeyboardShortcutHints: boolean
  thinkingBlocksExpansion: ExpansionPreference
  showMessageTimeline: boolean
  showTimelineTools: boolean
  holdLongAssistantReplies: boolean
  promptSubmitOnEnter: boolean
  showPromptVoiceInput: boolean
  /** Deepgram voice for voice conversations, or "default"; see conversation-voice.ts. */
  conversationVoice: string
  locale?: string
  diffViewMode: DiffViewMode
  toolCallExpansionDefaults: ToolCallExpansionDefaults
  toolOutputExpansion: ExpansionPreference
  diagnosticsExpansion: ExpansionPreference
  toolInputsVisibility: ToolInputsVisibilityPreference
  showUsageMetrics: boolean
  autoCleanupBlankSessions: boolean
  keepUnseenSubagentIdleStatus: boolean

  // OS notifications
  osNotificationsEnabled: boolean
  osNotificationsAllowWhenVisible: boolean
  notifyOnNeedsInput: boolean
  notifyOnIdle: boolean

  /** Route chat through Claude Code (Rust) — build-your-own-claude-code's agent — instead of OpenCode. */
  useRustPlaygroundEngine: boolean
  /** Persist Claude Code (Rust) transcripts to Neon + MinIO (playground/persistence). */
  rustPlaygroundPersist: boolean
  /** Agent for Claude Code (Rust) runs when a session uses an OpenCode built-in agent (e.g. product_manager). */
  rustPlaygroundDefaultAgent: string
}

// Backwards-compatible alias for older imports.
export type Preferences = UiSettings

export interface OpenCodeBinary {
  path: string
  version?: string
  lastUsed: number
  label?: string
}

export interface RecentFolder {
  path: string
  lastAccessed: number
  projectName?: string
}

export type ThemePreference = "light" | "dark" | "system"

interface UiConfigBucket {
  theme?: ThemePreference
  settings?: Partial<UiSettings>
}

interface ServerConfigBucket {
  listeningMode?: ListeningMode
  logLevel?: ServerLogLevel
  environmentVariables?: Record<string, string>
  secureEnvVars?: string[]
  opencodeBinary?: string
  speech?: Partial<SpeechSettings>
  localEngine?: LocalEngineServerSettings
}

interface UiStateBucket {
  recentFolders?: RecentFolder[]
  opencodeBinaries?: OpenCodeBinary[]
  remoteServers?: RemoteServerProfile[]
  models?: {
    recents?: ModelPreference[]
    favorites?: ModelPreference[]
    thinkingSelections?: Record<string, string>
  }
}

interface NormalizedUiState {
  recentFolders: RecentFolder[]
  opencodeBinaries: OpenCodeBinary[]
  remoteServers: RemoteServerProfile[]
  models: {
    recents: ModelPreference[]
    favorites: ModelPreference[]
    thinkingSelections: Record<string, string>
  }
}

const MAX_RECENT_FOLDERS = 20
const MAX_RECENT_MODELS = 5
const MAX_FAVORITE_MODELS = 50

const defaultToolCallExpansionDefaults: ToolCallExpansionDefaults = {
  preset: "balanced",
  thinking: "collapsed",
  tools: {},
}

const defaultUiSettings: UiSettings = {
  showThinkingBlocks: false,
  showKeyboardShortcutHints: true,
  thinkingBlocksExpansion: "collapsed",
  showMessageTimeline: true,
  showTimelineTools: true,
  holdLongAssistantReplies: true,
  promptSubmitOnEnter: false,
  showPromptVoiceInput: true,
  conversationVoice: DEFAULT_CONVERSATION_VOICE,
  diffViewMode: "split",
  toolCallExpansionDefaults: defaultToolCallExpansionDefaults,
  toolOutputExpansion: "expanded",
  diagnosticsExpansion: "expanded",
  toolInputsVisibility: "collapsed",
  showUsageMetrics: true,
  autoCleanupBlankSessions: true,
  keepUnseenSubagentIdleStatus: false,

  osNotificationsEnabled: false,
  osNotificationsAllowWhenVisible: false,
  notifyOnNeedsInput: true,
  notifyOnIdle: true,

  useRustPlaygroundEngine: false,
  rustPlaygroundPersist: false,
  rustPlaygroundDefaultAgent: "",
}

function normalizeExpansionPreference(value: unknown, fallback: ExpansionPreference): ExpansionPreference {
  return value === "expanded" || value === "collapsed" ? value : fallback
}

function normalizeToolCallExpansionPreset(value: unknown): ToolCallExpansionPresetSelection {
  if (value === "minimal" || value === "balanced" || value === "detailed" || value === "everything" || value === "custom") {
    return value
  }
  return defaultToolCallExpansionDefaults.preset
}

function normalizeToolCallExpansionTools(value: unknown): Record<string, ExpansionPreference> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {}
  const next: Record<string, ExpansionPreference> = {}
  for (const [tool, mode] of Object.entries(value as Record<string, unknown>)) {
    if (!tool) continue
    if (mode === "expanded" || mode === "collapsed") {
      next[tool] = mode
    }
  }
  return next
}

function normalizeToolCallExpansionDefaults(input: unknown, legacySettings: Partial<UiSettings>): ToolCallExpansionDefaults {
  const source = input && typeof input === "object" && !Array.isArray(input)
    ? (input as Partial<ToolCallExpansionDefaults>)
    : undefined
  const legacyThinking = normalizeExpansionPreference(
    legacySettings.thinkingBlocksExpansion,
    defaultToolCallExpansionDefaults.thinking,
  )

  return {
    preset: normalizeToolCallExpansionPreset(source?.preset),
    thinking: normalizeExpansionPreference(source?.thinking, legacyThinking),
    tools: normalizeToolCallExpansionTools(source?.tools),
  }
}

const defaultVoxCpmSettings: VoxCpmSpeechSettings = {
  sttSource: "local",
  hasApiKey: false,
  hasSttApiKey: false,
}

/**
 * VoxCPM2 on the Mac Studio by default: no cloud key needed (matches the server's default).
 * `ttsModel`/`ttsVoice` stay the generic OpenAI values here — the voxcpm provider overrides
 * them in `normalizeSpeechSettings` via `voxcpmDefaults`.
 */
const defaultSpeechSettings: SpeechSettings = {
  provider: "voxcpm",
  hasApiKey: false,
  baseUrl: undefined,
  sttModel: "gpt-4o-transcribe",
  ttsModel: "gpt-realtime-2",
  ttsVoice: "marin",
  playbackMode: "streaming",
  ttsFormat: "mp3",
  voxcpm: defaultVoxCpmSettings,
  openultron: normalizeOpenUltronSettings(undefined),
}

function normalizeVoxCpmSettings(input: unknown): VoxCpmSpeechSettings {
  const v = (input && typeof input === "object" ? input : {}) as Record<string, unknown>
  const text = (value: unknown) => (typeof value === "string" && value.trim() ? value.trim() : undefined)
  const speed = typeof v.speed === "number" && v.speed >= 0.25 && v.speed <= 4 ? v.speed : undefined
  const seed = typeof v.seed === "number" && Number.isInteger(v.seed) ? v.seed : undefined
  return {
    baseUrl: text(v.baseUrl),
    style: text(v.style),
    quality: text(v.quality),
    speed,
    instructions: text(v.instructions),
    seed,
    sttSource: v.sttSource === "whisper" || v.sttSource === "deepgram" ? v.sttSource : "local",
    sttModel: text(v.sttModel),
    hasApiKey: v.hasApiKey === true || Boolean(text(v.apiKey)),
    hasSttApiKey: v.hasSttApiKey === true || Boolean(text(v.sttApiKey)),
  }
}

/** Normalize the saved speech.openultron block (SCR-2026-12-20-001); absent fields mean "not set". */
function normalizeOpenUltronSettings(input: unknown): OpenUltronSpeechSettings {
  const v = (input && typeof input === "object" ? input : {}) as Record<string, unknown>
  const text = (value: unknown) => (typeof value === "string" && value.trim() ? value.trim() : undefined)
  const speed = typeof v.speed === "number" && v.speed >= 0.25 && v.speed <= 4 ? v.speed : undefined
  return {
    baseUrl: text(v.baseUrl),
    voiceId: text(v.voiceId),
    speed,
    sttLanguage: text(v.sttLanguage),
  }
}

/**
 * A fresh install (nothing saved yet) starts on Claude Code (Rust): without it a workspace whose OpenCode cannot start is unusable
 * ("Workspace instance failed"), with it the sessions run through CodeNomad. An install that already has saved settings but never
 * chose keeps what it had (OpenCode); choosing either way is saved and then always wins.
 */
export function defaultUseRustPlaygroundEngine(saved: Partial<UiSettings> | null | undefined): boolean {
  return !saved || Object.keys(saved).length === 0
}

function normalizeUiSettings(input?: Partial<UiSettings> | null): UiSettings {
  const sanitized = input ?? {}
  return {
    showThinkingBlocks: sanitized.showThinkingBlocks ?? defaultUiSettings.showThinkingBlocks,
    showKeyboardShortcutHints:
      sanitized.showKeyboardShortcutHints ?? defaultUiSettings.showKeyboardShortcutHints,
    thinkingBlocksExpansion: sanitized.thinkingBlocksExpansion ?? defaultUiSettings.thinkingBlocksExpansion,
    showMessageTimeline: sanitized.showMessageTimeline ?? defaultUiSettings.showMessageTimeline,
    showTimelineTools: sanitized.showTimelineTools ?? defaultUiSettings.showTimelineTools,
    holdLongAssistantReplies: sanitized.holdLongAssistantReplies ?? defaultUiSettings.holdLongAssistantReplies,
    promptSubmitOnEnter: sanitized.promptSubmitOnEnter ?? defaultUiSettings.promptSubmitOnEnter,
    showPromptVoiceInput: sanitized.showPromptVoiceInput ?? defaultUiSettings.showPromptVoiceInput,
    conversationVoice: normalizeConversationVoice(sanitized.conversationVoice),
    locale: sanitized.locale ?? defaultUiSettings.locale,
    diffViewMode: sanitized.diffViewMode ?? defaultUiSettings.diffViewMode,
    toolCallExpansionDefaults: normalizeToolCallExpansionDefaults(sanitized.toolCallExpansionDefaults, sanitized),
    toolOutputExpansion: sanitized.toolOutputExpansion ?? defaultUiSettings.toolOutputExpansion,
    diagnosticsExpansion: sanitized.diagnosticsExpansion ?? defaultUiSettings.diagnosticsExpansion,
    toolInputsVisibility:
      sanitized.toolInputsVisibility === "hidden" || sanitized.toolInputsVisibility === "collapsed" || sanitized.toolInputsVisibility === "expanded"
        ? sanitized.toolInputsVisibility
        : defaultUiSettings.toolInputsVisibility,
    showUsageMetrics: sanitized.showUsageMetrics ?? defaultUiSettings.showUsageMetrics,
    autoCleanupBlankSessions: sanitized.autoCleanupBlankSessions ?? defaultUiSettings.autoCleanupBlankSessions,
    keepUnseenSubagentIdleStatus:
      sanitized.keepUnseenSubagentIdleStatus ?? defaultUiSettings.keepUnseenSubagentIdleStatus,
    osNotificationsEnabled: sanitized.osNotificationsEnabled ?? defaultUiSettings.osNotificationsEnabled,
    osNotificationsAllowWhenVisible:
      sanitized.osNotificationsAllowWhenVisible ?? defaultUiSettings.osNotificationsAllowWhenVisible,
    notifyOnNeedsInput: sanitized.notifyOnNeedsInput ?? defaultUiSettings.notifyOnNeedsInput,
    notifyOnIdle: sanitized.notifyOnIdle ?? defaultUiSettings.notifyOnIdle,
    useRustPlaygroundEngine: sanitized.useRustPlaygroundEngine ?? defaultUseRustPlaygroundEngine(input),
    rustPlaygroundPersist: sanitized.rustPlaygroundPersist ?? defaultUiSettings.rustPlaygroundPersist,
    rustPlaygroundDefaultAgent:
      typeof sanitized.rustPlaygroundDefaultAgent === "string"
        ? sanitized.rustPlaygroundDefaultAgent
        : defaultUiSettings.rustPlaygroundDefaultAgent,
  }
}

function normalizeRecord(value: unknown): Record<string, string> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {}
  const out: Record<string, string> = {}
  for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
    if (typeof v === "string") out[k] = v
  }
  return out
}

function normalizeSpeechSettings(input?: Partial<SpeechSettings> | null): SpeechSettings {
  const sanitized = input ?? {}
  const provider: SpeechProviderPreference =
    sanitized.provider === "deepgram" ||
    sanitized.provider === "openai-compatible" ||
    sanitized.provider === "voxcpm" ||
    sanitized.provider === "ultron" ||
    sanitized.provider === "openultron"
      ? sanitized.provider
      : defaultSpeechSettings.provider
  const deepgramDefaults =
    provider === "deepgram"
      ? {
          sttModel: "nova-3",
          ttsModel: "aura-2",
          ttsVoice: "aura-asteria-en",
          baseUrl: "https://api.deepgram.com/v1",
        }
      : null

  const voxcpmDefaults =
    provider === "voxcpm"
      ? {
          sttModel: "sherpa-onnx",
          ttsModel: "voxcpm-2",
          ttsVoice: "",
          baseUrl: process.env.VOXCPM_SIDECAR_URL ?? "http://127.0.0.1:9972",
        }
      : null

  const ultronDefaults =
    provider === "ultron"
      ? {
          sttModel: "ultron-whisper",
          ttsModel: "ultron-tts",
          ttsVoice: "concierge",
          baseUrl: "http://127.0.0.1:9978",
        }
      : null

  if (provider === "ultron") {
    // Ultron only does Kokoro WAV, buffered: drop leftovers from other providers (port, voice, models).
    return {
      provider,
      apiKey:
        typeof sanitized.apiKey === "string" && sanitized.apiKey.trim() ? sanitized.apiKey.trim() : undefined,
      hasApiKey:
        sanitized.hasApiKey === true || (typeof sanitized.apiKey === "string" && sanitized.apiKey.trim().length > 0),
      baseUrl: ULTRON_SPEECH_DEFAULTS.baseUrl,
      sttModel: ULTRON_SPEECH_DEFAULTS.sttModel,
      ttsModel: ULTRON_SPEECH_DEFAULTS.ttsModel,
      ttsVoice: resolveUltronVoice(sanitized.ttsVoice),
      playbackMode: ULTRON_SPEECH_DEFAULTS.playbackMode,
      ttsFormat: ULTRON_SPEECH_DEFAULTS.ttsFormat,
      voxcpm: normalizeVoxCpmSettings(sanitized.voxcpm),
    }
  }

  if (provider === "openultron") {
    // OpenUltron (SCR-2026-12-20-001): loopback `ultron serve` on :8000, no API key needed.
    // Kokoro WAV only, buffered playback; keep the saved openultron block for the server.
    const openultron = normalizeOpenUltronSettings(sanitized.openultron)
    return {
      provider,
      apiKey: undefined,
      hasApiKey: false,
      baseUrl: openultron.baseUrl || OPENULTRON_SPEECH_DEFAULTS.baseUrl,
      sttModel: OPENULTRON_SPEECH_DEFAULTS.sttModel,
      ttsModel: OPENULTRON_SPEECH_DEFAULTS.ttsModel,
      ttsVoice: resolveUltronVoice(openultron.voiceId),
      playbackMode: OPENULTRON_SPEECH_DEFAULTS.playbackMode,
      ttsFormat: OPENULTRON_SPEECH_DEFAULTS.ttsFormat,
      voxcpm: normalizeVoxCpmSettings(sanitized.voxcpm),
      openultron,
    }
  }

  return {
    provider,
    apiKey:
      typeof sanitized.apiKey === "string" && sanitized.apiKey.trim()
        ? sanitized.apiKey.trim()
        : undefined,
    hasApiKey:
      sanitized.hasApiKey === true || (typeof sanitized.apiKey === "string" && sanitized.apiKey.trim().length > 0),
    baseUrl:
      typeof sanitized.baseUrl === "string" && sanitized.baseUrl.trim()
        ? sanitized.baseUrl.trim()
        : ultronDefaults?.baseUrl ??
          voxcpmDefaults?.baseUrl ??
          deepgramDefaults?.baseUrl ??
          defaultSpeechSettings.baseUrl,
    sttModel:
      typeof sanitized.sttModel === "string" && sanitized.sttModel.trim()
        ? sanitized.sttModel.trim()
        : ultronDefaults?.sttModel ??
          voxcpmDefaults?.sttModel ??
          deepgramDefaults?.sttModel ??
          defaultSpeechSettings.sttModel,
    ttsModel:
      typeof sanitized.ttsModel === "string" && sanitized.ttsModel.trim()
        ? sanitized.ttsModel.trim()
        : ultronDefaults?.ttsModel ??
          voxcpmDefaults?.ttsModel ??
          deepgramDefaults?.ttsModel ??
          defaultSpeechSettings.ttsModel,
    ttsVoice:
      typeof sanitized.ttsVoice === "string" && sanitized.ttsVoice.trim()
        ? sanitized.ttsVoice.trim()
        : (voxcpmDefaults?.ttsVoice !== undefined ? voxcpmDefaults.ttsVoice : undefined) ?? deepgramDefaults?.ttsVoice ?? defaultSpeechSettings.ttsVoice,
    playbackMode:
      sanitized.playbackMode === "buffered" || sanitized.playbackMode === "streaming"
        ? sanitized.playbackMode
        : defaultSpeechSettings.playbackMode,
    ttsFormat:
      sanitized.ttsFormat === "wav" || sanitized.ttsFormat === "opus" || sanitized.ttsFormat === "aac" || sanitized.ttsFormat === "mp3"
        ? sanitized.ttsFormat
        : defaultSpeechSettings.ttsFormat,
    voxcpm: normalizeVoxCpmSettings(sanitized.voxcpm),
  }
}
function cloneArray<T>(value: unknown, mapper: (item: any) => T | null): T[] {
  if (!Array.isArray(value)) return []
  const out: T[] = []
  for (const item of value) {
    const mapped = mapper(item)
    if (mapped) out.push(mapped)
  }
  return out
}

function normalizeUiState(input?: UiStateBucket | null): NormalizedUiState {
  const source = input ?? {}
  return {
    recentFolders: cloneArray<RecentFolder>(source.recentFolders, (f) => {
      if (!f || typeof f !== "object") return null
      const p = (f as any).path
      const lastAccessed = (f as any).lastAccessed
      const projectName = (f as any).projectName
      if (typeof p !== "string") return null
      const ts = typeof lastAccessed === "number" ? lastAccessed : Date.now()
      return {
        path: p,
        lastAccessed: ts,
        ...(typeof projectName === "string" && projectName.trim() ? { projectName: projectName.trim() } : {}),
      }
    }),
    opencodeBinaries: cloneArray<OpenCodeBinary>(source.opencodeBinaries, (b) => {
      if (!b || typeof b !== "object") return null
      const p = (b as any).path
      if (typeof p !== "string") return null
      const lastUsed = typeof (b as any).lastUsed === "number" ? (b as any).lastUsed : Date.now()
      const version = typeof (b as any).version === "string" ? (b as any).version : undefined
      const label = typeof (b as any).label === "string" ? (b as any).label : undefined
      return { path: p, version, label, lastUsed }
    }),
    remoteServers: cloneArray<RemoteServerProfile>(source.remoteServers, (server) => {
      if (!server || typeof server !== "object") return null
      const id = typeof (server as any).id === "string" ? (server as any).id.trim() : ""
      const name = typeof (server as any).name === "string" ? (server as any).name.trim() : ""
      const baseUrl = typeof (server as any).baseUrl === "string" ? (server as any).baseUrl.trim() : ""
      if (!id || !name || !baseUrl) return null
      const createdAt = typeof (server as any).createdAt === "string" ? (server as any).createdAt : new Date().toISOString()
      const updatedAt = typeof (server as any).updatedAt === "string" ? (server as any).updatedAt : createdAt
      const lastConnectedAt = typeof (server as any).lastConnectedAt === "string" ? (server as any).lastConnectedAt : undefined
      return {
        id,
        name,
        baseUrl,
        skipTlsVerify: Boolean((server as any).skipTlsVerify),
        createdAt,
        updatedAt,
        lastConnectedAt,
      }
    }).sort((a, b) => {
      const left = a.lastConnectedAt ?? a.updatedAt
      const right = b.lastConnectedAt ?? b.updatedAt
      return right.localeCompare(left)
    }),
    models: {
      recents: cloneArray<ModelPreference>((source.models as any)?.recents, (m) => {
        if (!m || typeof m !== "object") return null
        const providerId = (m as any).providerId
        const modelId = (m as any).modelId
        if (typeof providerId !== "string" || typeof modelId !== "string") return null
        return { providerId, modelId }
      }),
      favorites: cloneArray<ModelPreference>((source.models as any)?.favorites, (m) => {
        if (!m || typeof m !== "object") return null
        const providerId = (m as any).providerId
        const modelId = (m as any).modelId
        if (typeof providerId !== "string" || typeof modelId !== "string") return null
        return { providerId, modelId }
      }),
      thinkingSelections: normalizeRecord((source.models as any)?.thinkingSelections),
    },
  }
}

function normalizeServerConfig(
  input?: ServerConfigBucket | null,
): Required<Pick<ServerConfigBucket, "listeningMode" | "logLevel" | "environmentVariables" | "opencodeBinary" | "secureEnvVars">> & { speech: SpeechSettings } {
  const source = input ?? {}
  const listeningMode = source.listeningMode === "all" ? "all" : "local"
  const logLevel =
    source.logLevel === "INFO" || source.logLevel === "WARN" || source.logLevel === "ERROR" || source.logLevel === "DEBUG"
      ? source.logLevel
      : "DEBUG"
  const opencodeBinary = typeof source.opencodeBinary === "string" && source.opencodeBinary.trim() ? source.opencodeBinary : "opencode"
  const environmentVariables = normalizeRecord(source.environmentVariables)
  const secureEnvVars = normalizeSecureEnvVars(source.secureEnvVars)
  const speech = normalizeSpeechSettings(source.speech)
  return { listeningMode, logLevel, opencodeBinary, environmentVariables, secureEnvVars, speech }
}

function normalizeSecureEnvVars(input?: unknown): string[] {
  if (!Array.isArray(input)) return []
  return input.filter((item): item is string => typeof item === "string" && item.length > 0)
}

function getModelKey(model: { providerId: string; modelId: string }): string {
  return `${model.providerId}/${model.modelId}`
}

function buildRecentFolderList(folderPath: string, source: RecentFolder[]): RecentFolder[] {
  const existing = source.find((f) => f.path === folderPath)
  const folders = source.filter((f) => f.path !== folderPath)
  folders.unshift({
    path: folderPath,
    lastAccessed: Date.now(),
    ...(existing?.projectName ? { projectName: existing.projectName } : {}),
  })
  return folders.slice(0, MAX_RECENT_FOLDERS)
}

function buildBinaryList(binaryPath: string, version: string | undefined, source: OpenCodeBinary[]): OpenCodeBinary[] {
  const timestamp = Date.now()
  const existing = source.find((b) => b.path === binaryPath)
  if (existing) {
    const updatedEntry: OpenCodeBinary = { ...existing, lastUsed: timestamp, version: version ?? existing.version }
    const remaining = source.filter((b) => b.path !== binaryPath)
    return [updatedEntry, ...remaining]
  }
  const nextEntry: OpenCodeBinary = version
    ? { path: binaryPath, version, lastUsed: timestamp }
    : { path: binaryPath, lastUsed: timestamp }
  return [nextEntry, ...source].slice(0, 10)
}

interface RemoteServerProfileInput {
  id?: string
  name: string
  baseUrl: string
  skipTlsVerify: boolean
}

function buildRemoteServerProfile(input: RemoteServerProfileInput, source: RemoteServerProfile[]): RemoteServerProfile {
  const existing = input.id ? source.find((entry) => entry.id === input.id) : undefined
  const now = new Date().toISOString()
  return {
    id: existing?.id ?? input.id ?? createRandomId(),
    name: input.name.trim(),
    baseUrl: input.baseUrl.trim(),
    skipTlsVerify: Boolean(input.skipTlsVerify),
    createdAt: existing?.createdAt ?? now,
    updatedAt: now,
    lastConnectedAt: existing?.lastConnectedAt,
  }
}

function buildRemoteServerList(profile: RemoteServerProfile, source: RemoteServerProfile[]): RemoteServerProfile[] {
  const remaining = source.filter((entry) => entry.id !== profile.id)
  return [profile, ...remaining].sort((a, b) => {
    const left = a.lastConnectedAt ?? a.updatedAt
    const right = b.lastConnectedAt ?? b.updatedAt
    return right.localeCompare(left)
  })
}

function createRandomId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID()
  }
  return `remote-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`
}

const [uiConfigBucket, setUiConfigBucket] = createSignal<UiConfigBucket>({})
const [serverConfigBucket, setServerConfigBucket] = createSignal<ServerConfigBucket>({})
const [uiStateBucket, setUiStateBucket] = createSignal<UiStateBucket>({})
const [isLoaded, setIsLoaded] = createSignal(false)
const [useTauriNativeEventTransport, setUseTauriNativeEventTransportSignal] = createSignal(
  readUseTauriNativeEventTransportPreference(),
)

const uiSettings = createMemo<UiSettings>(() => normalizeUiSettings(uiConfigBucket().settings))
const themePreference = createMemo<ThemePreference>(() => uiConfigBucket().theme ?? "system")
const serverSettings = createMemo(() => normalizeServerConfig(serverConfigBucket()))
const uiState = createMemo(() => normalizeUiState(uiStateBucket()))

const preferences = uiSettings
const recentFolders = createMemo<RecentFolder[]>(() => uiState().recentFolders)
const opencodeBinaries = createMemo<OpenCodeBinary[]>(() => uiState().opencodeBinaries)
const remoteServers = createMemo<RemoteServerProfile[]>(() => uiState().remoteServers)

let loadPromise: Promise<void> | null = null

async function ensureLoaded(): Promise<void> {
  if (isLoaded()) return
  if (!loadPromise) {
    loadPromise = Promise.all([
      storage.loadConfigOwner("ui"),
      storage.loadConfigOwner("server"),
      storage.loadStateOwner("ui"),
    ])
      .then(([uiCfg, srvCfg, uiSt]) => {
        setUiConfigBucket(uiCfg as any)
        setServerConfigBucket(srvCfg as any)
        setUiStateBucket(uiSt as any)
        setIsLoaded(true)
      })
      .catch((error) => {
        log.error("Failed to load settings", error)
        setUiConfigBucket({})
        setServerConfigBucket({})
        setUiStateBucket({})
        setIsLoaded(true)
      })
      .finally(() => {
        loadPromise = null
      })
  }
  await loadPromise
}

async function patchConfigOwner(owner: string, patch: unknown) {
  await ensureLoaded()
  const updated = await storage.patchConfigOwner(owner, patch)
  if (owner === "ui") setUiConfigBucket(updated as any)
  if (owner === "server") setServerConfigBucket(updated as any)
}

function setUseTauriNativeEventTransport(enabled: boolean): void {
  if (useTauriNativeEventTransport() === enabled) {
    return
  }

  setUseTauriNativeEventTransportSignal(enabled)
  writeUseTauriNativeEventTransportPreference(enabled)

  void import("../lib/server-events")
    .then(({ serverEvents }) => {
      serverEvents.restart("desktop transport preference changed")
    })
    .catch((error) => {
      log.error("Failed to restart backend events stream after desktop transport preference change", error)
    })
}

async function patchStateOwner(owner: string, patch: unknown) {
  await ensureLoaded()
  const updated = await storage.patchStateOwner(owner, patch)
  if (owner === "ui") setUiStateBucket(updated as any)
}

function toggleUseRustPlaygroundEngine() {
  updateUiSettings({ useRustPlaygroundEngine: !preferences().useRustPlaygroundEngine })
}

function setRustPlaygroundPersist(enabled: boolean) {
  updateUiSettings({ rustPlaygroundPersist: enabled })
}

function setRustPlaygroundDefaultAgent(agent: string) {
  updateUiSettings({ rustPlaygroundDefaultAgent: agent.trim() })
}

const localEngineServerSettings = createMemo<LocalEngineServerSettings>(() => {
  const value = serverConfigBucket().localEngine
  return value && typeof value === "object" && !Array.isArray(value) ? value : {}
})

/** Saves local-engine server settings. Empty strings clear a field. */
async function updateLocalEngineServerSettings(patch: Partial<Record<keyof LocalEngineServerSettings, string | string[]>>) {
  const next: Record<string, unknown> = {}
  for (const [key, value] of Object.entries(patch)) {
    if (Array.isArray(value)) {
      const cleaned = value.map((v) => v.trim()).filter(Boolean)
      next[key] = cleaned.length ? cleaned : null
    } else {
      next[key] = typeof value === "string" && value.trim() ? value.trim() : null
    }
  }
  await patchConfigOwner("server", { localEngine: next })
}

function updateUiSettings(updates: Partial<UiSettings>) {
  const current = uiConfigBucket()
  // The first save on a fresh install must not turn the (default) engine choice off: carry the resolved value forward.
  const nextSettings = normalizeUiSettings({
    useRustPlaygroundEngine: uiSettings().useRustPlaygroundEngine,
    ...(current.settings ?? {}),
    ...updates,
  })
  const patch = { settings: nextSettings }
  void patchConfigOwner("ui", patch).catch((error) => log.error("Failed to patch ui settings", error))
}

function updatePreferences(updates: Partial<UiSettings>): void {
  updateUiSettings(updates)
}

function setThemePreference(preference: ThemePreference): void {
  if (themePreference() === preference) return
  void patchConfigOwner("ui", { theme: preference }).catch((error) => log.error("Failed to set theme", error))
}

 async function setListeningMode(mode: ListeningMode): Promise<void> {
   if (serverSettings().listeningMode === mode) return
   await patchConfigOwner("server", { listeningMode: mode })
 }

function updateEnvironmentVariables(envVars: Record<string, string>): void {
  void patchConfigOwner("server", { environmentVariables: envVars }).catch((error) =>
    log.error("Failed to update environment variables", error),
  )
}

function addEnvironmentVariable(key: string, value: string, secure: boolean = true): void {
  const current = serverSettings().environmentVariables
  updateEnvironmentVariables({ ...current, [key]: value })

  const secureList = serverSettings().secureEnvVars
  const upperKey = key.toUpperCase()
  const exists = secureList.some((name) => name.toUpperCase() === upperKey)

  if (secure) {
    if (!exists) {
      const next = [...secureList, key]
      void patchConfigOwner("server", { secureEnvVars: next }).catch((error) =>
        log.error("Failed to add secure env var", error),
      )
    }
  } else {
    if (exists) {
      const next = secureList.filter((name) => name.toUpperCase() !== upperKey)
      void patchConfigOwner("server", { secureEnvVars: next }).catch((error) =>
        log.error("Failed to remove secure env var", error),
      )
    }
  }
}

function removeEnvironmentVariable(key: string): void {
  const current = serverSettings().environmentVariables
  const { [key]: removed, ...rest } = current
  updateEnvironmentVariables(rest)
}

function isSecureEnvVar(key: string): boolean {
  const secureList = serverSettings().secureEnvVars
  return secureList.some((name) => name.toUpperCase() === key.toUpperCase())
}

function toggleSecureEnvVar(key: string): void {
  const secureList = serverSettings().secureEnvVars
  const upperKey = key.toUpperCase()
  const exists = secureList.some((name) => name.toUpperCase() === upperKey)
  const next = exists
    ? secureList.filter((name) => name.toUpperCase() !== upperKey)
    : [...secureList, key]
  void patchConfigOwner("server", { secureEnvVars: next }).catch((error) =>
    log.error("Failed to update secure env vars", error),
  )
}

function updateLastUsedBinary(path: string): void {
  const target = path && path.trim().length > 0 ? path : "opencode"
  void patchConfigOwner("server", { opencodeBinary: target }).catch((error) => log.error("Failed to set default binary", error))

  // also bump lastUsed in state ui.opencodeBinaries
  const nextList = buildBinaryList(target, undefined, opencodeBinaries())
  void patchStateOwner("ui", { opencodeBinaries: nextList }).catch((error) => log.error("Failed to update binary list", error))
}

function updateLogLevel(level: ServerLogLevel): void {
  const target = level ?? "DEBUG"
  void patchConfigOwner("server", { logLevel: target }).catch((error) => log.error("Failed to set log level", error))
}

async function updateSpeechSettings(updates: SpeechSettingsUpdate): Promise<void> {
  const apiKeyPatch = updates.apiKey
  const { apiKey: _apiKey, voxcpm: voxcpmUpdates, openultron: openUltronUpdates, ...restUpdates } = updates
  const next = normalizeSpeechSettings({
    ...serverSettings().speech,
    ...restUpdates,
    ...(apiKeyPatch === null ? {} : { apiKey: apiKeyPatch }),
    ...(openUltronUpdates ? { openultron: { ...serverSettings().speech.openultron, ...openUltronUpdates } } : {}),
  })
  const { hasApiKey: _hasApiKey, voxcpm: currentVoxCpm, openultron: currentOpenUltron, ...persistedSpeech } = next
  // VoxCPM2: merge the update; secrets are sent only when set or cleared.
  const { apiKey: voxKey, sttApiKey: voxSttKey, ...voxRest } = voxcpmUpdates ?? {}
  const { hasApiKey: _vh, hasSttApiKey: _vs, ...voxPersisted } = normalizeVoxCpmSettings({ ...currentVoxCpm, ...voxRest })
  const voxcpm: Record<string, unknown> = {
    ...voxPersisted,
    ...(voxKey !== undefined ? { apiKey: voxKey } : {}),
    ...(voxSttKey !== undefined ? { sttApiKey: voxSttKey } : {}),
  }
  // A field emptied in the form is cleared on the server (merge patch: null deletes).
  // Only for fields that are saved now; a null for an absent key would be stored as null.
  for (const field of ["baseUrl", "style", "quality", "speed", "instructions", "seed", "sttModel"] as const) {
    if (voxcpm[field] === undefined) {
      delete voxcpm[field]
      if (voxcpmUpdates && field in voxcpmUpdates && currentVoxCpm[field] !== undefined) voxcpm[field] = null
    }
  }
  // OpenUltron (SCR-2026-12-20-001): no secrets; a field emptied in the form is cleared (null deletes).
  const openultron: Record<string, unknown> = { ...(next.openultron ?? {}) }
  const currentOpenultron = currentOpenUltron ?? {}
  for (const field of ["baseUrl", "voiceId", "speed", "sttLanguage"] as const) {
    if (openultron[field] === undefined) {
      delete openultron[field]
      if (openUltronUpdates && field in openUltronUpdates && currentOpenultron[field] !== undefined) {
        openultron[field] = null
      }
    }
  }
  const patch = {
    ...persistedSpeech,
    voxcpm,
    openultron,
    ...(apiKeyPatch === null ? { apiKey: null } : {}),
  }
  try {
    await patchConfigOwner("server", { speech: patch })
  } catch (error) {
    log.error("Failed to update speech settings", error)
    throw error
  }
}

function addOpenCodeBinary(path: string, version?: string): void {
  const nextList = buildBinaryList(path, version, opencodeBinaries())
  void patchStateOwner("ui", { opencodeBinaries: nextList }).catch((error) => log.error("Failed to add binary", error))
}

function removeOpenCodeBinary(path: string): void {
  const nextList = opencodeBinaries().filter((b) => b.path !== path)
  void patchStateOwner("ui", { opencodeBinaries: nextList }).catch((error) => log.error("Failed to remove binary", error))

  if (serverSettings().opencodeBinary === path) {
    void patchConfigOwner("server", { opencodeBinary: "opencode" }).catch((error) =>
      log.error("Failed to reset default binary", error),
    )
  }
}

function addRecentFolder(folderPath: string): void {
  const next = buildRecentFolderList(folderPath, recentFolders())
  void patchStateOwner("ui", { recentFolders: next }).catch((error) => log.error("Failed to add recent folder", error))
}

function removeRecentFolder(folderPath: string): void {
  const next = recentFolders().filter((f) => f.path !== folderPath)
  void patchStateOwner("ui", { recentFolders: next }).catch((error) => log.error("Failed to remove recent folder", error))
}

async function renameRecentFolderProject(folderPath: string, projectName: string): Promise<void> {
  const name = projectName.trim()
  if (!folderPath || !name) return
  const next = recentFolders().map((folder) => (folder.path === folderPath ? { ...folder, projectName: name } : folder))
  try {
    await patchStateOwner("ui", { recentFolders: next })
  } catch (error) {
    log.error("Failed to rename recent folder", error)
    throw error
  }
}

async function saveRemoteServerProfile(input: RemoteServerProfileInput): Promise<RemoteServerProfile> {
  const profile = buildRemoteServerProfile(input, remoteServers())
  await patchStateOwner("ui", { remoteServers: buildRemoteServerList(profile, remoteServers()) })
  return profile
}

async function markRemoteServerConnected(id: string): Promise<void> {
  const current = remoteServers().find((entry) => entry.id === id)
  if (!current) return
  const now = new Date().toISOString()
  const updated: RemoteServerProfile = {
    ...current,
    updatedAt: now,
    lastConnectedAt: now,
  }
  await patchStateOwner("ui", { remoteServers: buildRemoteServerList(updated, remoteServers()) })
}

function removeRemoteServerProfile(id: string): void {
  const next = remoteServers().filter((entry) => entry.id !== id)
  void patchStateOwner("ui", { remoteServers: next }).catch((error) => log.error("Failed to remove remote server", error))
}

function recordWorkspaceLaunch(folderPath: string, binaryPath?: string): void {
  const targetBinary = binaryPath && binaryPath.trim().length > 0 ? binaryPath : serverSettings().opencodeBinary
  const nextFolders = buildRecentFolderList(folderPath, recentFolders())
  const nextBinaries = buildBinaryList(targetBinary, undefined, opencodeBinaries())

  void patchStateOwner("ui", { recentFolders: nextFolders, opencodeBinaries: nextBinaries }).catch((error) =>
    log.error("Failed to update ui state on launch", error),
  )
  void patchConfigOwner("server", { opencodeBinary: targetBinary }).catch((error) =>
    log.error("Failed to persist selected binary", error),
  )
}

function addRecentModelPreference(model: ModelPreference): void {
  if (!model.providerId || !model.modelId) return
  const recents = uiState().models.recents
  const filtered = recents.filter((item) => item.providerId !== model.providerId || item.modelId !== model.modelId)
  const updated = [model, ...filtered].slice(0, MAX_RECENT_MODELS)
  void patchStateOwner("ui", { models: { recents: updated } }).catch((error) => log.error("Failed to update model recents", error))
}

function isFavoriteModelPreference(model: ModelPreference): boolean {
  if (!model.providerId || !model.modelId) return false
  return uiState().models.favorites.some((item) => item.providerId === model.providerId && item.modelId === model.modelId)
}

function toggleFavoriteModelPreference(model: ModelPreference): void {
  if (!model.providerId || !model.modelId) return
  const favorites = uiState().models.favorites
  const exists = favorites.some((item) => item.providerId === model.providerId && item.modelId === model.modelId)

  const updated = exists
    ? favorites.filter((item) => item.providerId !== model.providerId || item.modelId !== model.modelId)
    : [model, ...favorites.filter((item) => item.providerId !== model.providerId || item.modelId !== model.modelId)].slice(
        0,
        MAX_FAVORITE_MODELS,
      )

  void patchStateOwner("ui", { models: { favorites: updated } }).catch((error) => log.error("Failed to update model favorites", error))
}

function getModelThinkingSelection(model: { providerId: string; modelId: string }): string | undefined {
  if (!model.providerId || !model.modelId) return undefined
  return uiState().models.thinkingSelections[getModelKey(model)]
}

function setModelThinkingSelection(model: { providerId: string; modelId: string }, value: string | undefined): void {
  if (!model.providerId || !model.modelId) return
  const key = getModelKey(model)
  const current = uiState().models.thinkingSelections[key]
  if (current === value) return

  const selections = { ...uiState().models.thinkingSelections }
  if (!value) {
    delete selections[key]
  } else {
    selections[key] = value
  }
  void patchStateOwner("ui", { models: { thinkingSelections: selections } }).catch((error) =>
    log.error("Failed to update thinking selection", error),
  )
}

function setDiffViewMode(mode: DiffViewMode): void {
  if (preferences().diffViewMode === mode) return
  updateUiSettings({ diffViewMode: mode })
}

function setToolOutputExpansion(mode: ExpansionPreference): void {
  const current = preferences()
  if (current.toolOutputExpansion === mode && current.toolCallExpansionDefaults.tools.other === mode) return
  updateUiSettings({
    toolOutputExpansion: mode,
    toolCallExpansionDefaults: {
      ...current.toolCallExpansionDefaults,
      preset: "custom",
      tools: {
        ...current.toolCallExpansionDefaults.tools,
        other: mode,
      },
    },
  })
}

function setDiagnosticsExpansion(mode: ExpansionPreference): void {
  if (preferences().diagnosticsExpansion === mode) return
  updateUiSettings({ diagnosticsExpansion: mode })
}

function setToolInputsVisibility(mode: ToolInputsVisibilityPreference): void {
  if (preferences().toolInputsVisibility === mode) return
  updateUiSettings({ toolInputsVisibility: mode })
}

function setThinkingBlocksExpansion(mode: ExpansionPreference): void {
  const current = preferences()
  if (current.thinkingBlocksExpansion === mode && current.toolCallExpansionDefaults.thinking === mode) return
  updateUiSettings({
    thinkingBlocksExpansion: mode,
    toolCallExpansionDefaults: {
      ...current.toolCallExpansionDefaults,
      preset: "custom",
      thinking: mode,
    },
  })
}

function toggleShowThinkingBlocks(): void {
  updateUiSettings({ showThinkingBlocks: !preferences().showThinkingBlocks })
}

function toggleKeyboardShortcutHints(): void {
  updatePreferences({ showKeyboardShortcutHints: !preferences().showKeyboardShortcutHints })
}

function toggleShowTimelineTools(): void {
  updateUiSettings({ showTimelineTools: !preferences().showTimelineTools })
}

function toggleShowMessageTimeline(): void {
  updateUiSettings({ showMessageTimeline: !(preferences().showMessageTimeline ?? true) })
}

function toggleUsageMetrics(): void {
  updateUiSettings({ showUsageMetrics: !preferences().showUsageMetrics })
}

function togglePromptSubmitOnEnter(): void {
  updateUiSettings({ promptSubmitOnEnter: !preferences().promptSubmitOnEnter })
}

function toggleShowPromptVoiceInput(): void {
  updateUiSettings({ showPromptVoiceInput: !preferences().showPromptVoiceInput })
}

function toggleAutoCleanupBlankSessions(): void {
  const nextValue = !preferences().autoCleanupBlankSessions
  log.info("toggle auto cleanup", { value: nextValue })
  updateUiSettings({ autoCleanupBlankSessions: nextValue })
}

async function setAgentModelPreference(instanceId: string, agent: string, model: ModelPreference): Promise<void> {
  if (!instanceId || !agent || !model.providerId || !model.modelId) return
  await ensureInstanceConfigLoaded(instanceId)
  await updateInstanceData(instanceId, (draft) => {
    const selections = { ...(draft.agentModelSelections ?? {}) }
    const existing = selections[agent]
    if (existing && existing.providerId === model.providerId && existing.modelId === model.modelId) {
      return
    }
    selections[agent] = model
    draft.agentModelSelections = selections
  })
}

async function getAgentModelPreference(instanceId: string, agent: string): Promise<ModelPreference | undefined> {
  if (!instanceId || !agent) return undefined
  await ensureInstanceConfigLoaded(instanceId)
  const selections = getInstanceConfig(instanceId).agentModelSelections ?? {}
  return selections[agent]
}

void ensureLoaded().catch((error: unknown) => {
  log.error("Failed to initialize settings", error)
})

interface ConfigContextValue {
  isLoaded: Accessor<boolean>
  preferences: typeof preferences
  useTauriNativeEventTransport: typeof useTauriNativeEventTransport
  setUseTauriNativeEventTransport: typeof setUseTauriNativeEventTransport
  updatePreferences: typeof updatePreferences
  themePreference: typeof themePreference
  setThemePreference: typeof setThemePreference

  // server-owned stable config
  serverSettings: typeof serverSettings
  setListeningMode: typeof setListeningMode
  updateEnvironmentVariables: typeof updateEnvironmentVariables
  addEnvironmentVariable: typeof addEnvironmentVariable
  removeEnvironmentVariable: typeof removeEnvironmentVariable
  isSecureEnvVar: typeof isSecureEnvVar
  toggleSecureEnvVar: typeof toggleSecureEnvVar
    updateLastUsedBinary: typeof updateLastUsedBinary
    updateLogLevel: typeof updateLogLevel
    updateSpeechSettings: typeof updateSpeechSettings

  // ui-owned state
  recentFolders: typeof recentFolders
  opencodeBinaries: typeof opencodeBinaries
  remoteServers: typeof remoteServers
  uiState: typeof uiState
  addRecentFolder: typeof addRecentFolder
  removeRecentFolder: typeof removeRecentFolder
  renameRecentFolderProject: typeof renameRecentFolderProject
  addOpenCodeBinary: typeof addOpenCodeBinary
  removeOpenCodeBinary: typeof removeOpenCodeBinary
  saveRemoteServerProfile: typeof saveRemoteServerProfile
  markRemoteServerConnected: typeof markRemoteServerConnected
  removeRemoteServerProfile: typeof removeRemoteServerProfile
  recordWorkspaceLaunch: typeof recordWorkspaceLaunch
  addRecentModelPreference: typeof addRecentModelPreference
  isFavoriteModelPreference: typeof isFavoriteModelPreference
  toggleFavoriteModelPreference: typeof toggleFavoriteModelPreference
  getModelThinkingSelection: typeof getModelThinkingSelection
  setModelThinkingSelection: typeof setModelThinkingSelection

  // ui settings helpers
  toggleShowThinkingBlocks: typeof toggleShowThinkingBlocks
  toggleKeyboardShortcutHints: typeof toggleKeyboardShortcutHints
  toggleShowMessageTimeline: typeof toggleShowMessageTimeline
  toggleShowTimelineTools: typeof toggleShowTimelineTools
  toggleUsageMetrics: typeof toggleUsageMetrics
  toggleAutoCleanupBlankSessions: typeof toggleAutoCleanupBlankSessions
  togglePromptSubmitOnEnter: typeof togglePromptSubmitOnEnter
  toggleShowPromptVoiceInput: typeof toggleShowPromptVoiceInput
  setDiffViewMode: typeof setDiffViewMode
  setToolOutputExpansion: typeof setToolOutputExpansion
  setDiagnosticsExpansion: typeof setDiagnosticsExpansion
  setThinkingBlocksExpansion: typeof setThinkingBlocksExpansion
  setToolInputsVisibility: typeof setToolInputsVisibility

  // instance scoped
  setAgentModelPreference: typeof setAgentModelPreference
  getAgentModelPreference: typeof getAgentModelPreference
}

const ConfigContext = createContext<ConfigContextValue>()

const configContextValue: ConfigContextValue = {
  isLoaded,
  preferences,
  useTauriNativeEventTransport,
  setUseTauriNativeEventTransport,
  updatePreferences,
  themePreference,
  setThemePreference,
  serverSettings,
  setListeningMode,
  updateEnvironmentVariables,
  addEnvironmentVariable,
  removeEnvironmentVariable,
  isSecureEnvVar,
  toggleSecureEnvVar,
  updateLastUsedBinary,
  updateLogLevel,
  updateSpeechSettings,
  recentFolders,
  opencodeBinaries,
  remoteServers,
  uiState,
  addRecentFolder,
  removeRecentFolder,
  renameRecentFolderProject,
  addOpenCodeBinary,
  removeOpenCodeBinary,
  saveRemoteServerProfile,
  markRemoteServerConnected,
  removeRemoteServerProfile,
  recordWorkspaceLaunch,
  addRecentModelPreference,
  isFavoriteModelPreference,
  toggleFavoriteModelPreference,
  getModelThinkingSelection,
  setModelThinkingSelection,
  toggleShowThinkingBlocks,
  toggleKeyboardShortcutHints,
  toggleShowMessageTimeline,
  toggleShowTimelineTools,
  toggleUsageMetrics,
  toggleAutoCleanupBlankSessions,
  togglePromptSubmitOnEnter,
  toggleShowPromptVoiceInput,
  setDiffViewMode,
  setToolOutputExpansion,
  setDiagnosticsExpansion,
  setThinkingBlocksExpansion,
  setToolInputsVisibility,
  setAgentModelPreference,
  getAgentModelPreference,
}

export const ConfigProvider: ParentComponent = (props) => {
  onMount(() => {
    ensureLoaded().catch((error: unknown) => {
      log.error("Failed to initialize settings", error)
    })

    const unsubUi = storage.onConfigOwnerChanged("ui", (bucket) => {
      setUiConfigBucket(bucket as any)
      setIsLoaded(true)
    })
    const unsubServer = storage.onConfigOwnerChanged("server", (bucket) => {
      setServerConfigBucket(bucket as any)
      setIsLoaded(true)
      resetSpeechCapabilities()
      void loadSpeechCapabilities(true)
    })
    const unsubStateUi = storage.onStateOwnerChanged("ui", (bucket) => {
      setUiStateBucket(bucket as any)
      setIsLoaded(true)
    })

    return () => {
      unsubUi()
      unsubServer()
      unsubStateUi()
    }
  })

  return <ConfigContext.Provider value={configContextValue}>{props.children}</ConfigContext.Provider>
}

export function useConfig(): ConfigContextValue {
  const context = useContext(ConfigContext)
  if (!context) {
    throw new Error("useConfig must be used within ConfigProvider")
  }
  return context
}

/** Resolves once settings have loaded from the server (or failed to). */
function ensurePreferencesLoaded(): Promise<void> {
  return ensureLoaded()
}

export {
  ensurePreferencesLoaded,
  preferences,
  useTauriNativeEventTransport,
  setUseTauriNativeEventTransport,
  uiState,
  serverSettings,
  recentFolders,
  opencodeBinaries,
  themePreference,
  setThemePreference,
  updatePreferences,
  setListeningMode,
  updateEnvironmentVariables,
  addEnvironmentVariable,
  removeEnvironmentVariable,
  isSecureEnvVar,
  toggleSecureEnvVar,
  updateLastUsedBinary,
  updateLogLevel,
  updateSpeechSettings,
  addRecentFolder,
  removeRecentFolder,
  renameRecentFolderProject,
  addOpenCodeBinary,
  removeOpenCodeBinary,
  recordWorkspaceLaunch,
  addRecentModelPreference,
  isFavoriteModelPreference,
  toggleFavoriteModelPreference,
  getModelThinkingSelection,
  setModelThinkingSelection,
  toggleShowThinkingBlocks,
  toggleKeyboardShortcutHints,
  toggleShowTimelineTools,
  toggleUsageMetrics,
  toggleAutoCleanupBlankSessions,
  togglePromptSubmitOnEnter,
  toggleShowPromptVoiceInput,
  toggleUseRustPlaygroundEngine,
  setRustPlaygroundPersist,
  setRustPlaygroundDefaultAgent,
  localEngineServerSettings,
  updateLocalEngineServerSettings,
  setDiffViewMode,
  setToolOutputExpansion,
  setDiagnosticsExpansion,
  setThinkingBlocksExpansion,
  setAgentModelPreference,
  getAgentModelPreference,
}
