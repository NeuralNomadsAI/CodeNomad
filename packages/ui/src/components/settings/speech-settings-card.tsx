import { For, Show, createEffect, createMemo, createSignal, type Component } from "solid-js"
import { Loader2, Mic, Square, Volume2 } from "lucide-solid"
import { useConfig, type SpeechProviderPreference, type SpeechSettings } from "../../stores/preferences"
import {
  ULTRON_SPEECH_DEFAULTS,
  OPENULTRON_SPEECH_DEFAULTS,
  resolveUltronVoice,
} from "../../lib/ultron-speech-defaults"
import { useI18n } from "../../lib/i18n"
import { loadSpeechCapabilities, speechCapabilities, speechCapabilitiesError, speechCapabilitiesLoading } from "../../stores/speech"
import { getLogger } from "../../lib/logger"
import { useSpeech } from "../../lib/hooks/use-speech"
import { getSpeechPlaybackSupport } from "../../lib/speech-playback-support"
import { VoxCpmSpeechFields, createVoxCpmDraft, voxCpmUpdateFromDraft, type VoxCpmDraft } from "./voxcpm-speech-fields"

const log = getLogger("actions")

type DraftFields = {
  provider: SpeechProviderPreference
  apiKey: string
  baseUrl: string
  sttModel: string
  ttsModel: string
  ttsVoice: string
  playbackMode: SpeechSettings["playbackMode"]
  ttsFormat: SpeechSettings["ttsFormat"]
  voxcpm: VoxCpmDraft
  openultron: { baseUrl: string; voiceId: string; speed: string }
}

function createDraftFields(speech: SpeechSettings): DraftFields {
  return {
    provider: speech.provider,
    apiKey: "",
    baseUrl: speech.baseUrl ?? "",
    sttModel: speech.sttModel,
    ttsModel: speech.ttsModel,
    ttsVoice: speech.ttsVoice,
    playbackMode: speech.playbackMode,
    ttsFormat: speech.ttsFormat,
    voxcpm: createVoxCpmDraft(speech.voxcpm, speech.ttsVoice),
    openultron: {
      baseUrl: speech.openultron?.baseUrl ?? "",
      voiceId: speech.openultron?.voiceId ?? "",
      speed: speech.openultron?.speed !== undefined ? String(speech.openultron.speed) : "",
    },
  }
}

function isDraftEqual(a: DraftFields, b: DraftFields): boolean {
  return (
    a.provider === b.provider &&
    a.apiKey === b.apiKey &&
    a.baseUrl === b.baseUrl &&
    a.sttModel === b.sttModel &&
    a.ttsModel === b.ttsModel &&
    a.ttsVoice === b.ttsVoice &&
    a.playbackMode === b.playbackMode &&
    a.ttsFormat === b.ttsFormat &&
    JSON.stringify(a.voxcpm) === JSON.stringify(b.voxcpm) &&
    JSON.stringify(a.openultron) === JSON.stringify(b.openultron)
  )
}

export const SpeechSettingsCard: Component = () => {
  const { t } = useI18n()
  const { serverSettings, updateSpeechSettings } = useConfig()
  const initialDrafts = createDraftFields(serverSettings().speech)
  const [isSaving, setIsSaving] = createSignal(false)
  const [saveStatus, setSaveStatus] = createSignal<"idle" | "saved" | "error">("saved")
  const [drafts, setDrafts] = createSignal<DraftFields>(initialDrafts)
  const [apiKeyTouched, setApiKeyTouched] = createSignal(false)
  const [clearStoredApiKey, setClearStoredApiKey] = createSignal(false)

  const testSpeech = useSpeech({
    id: () => "settings-speech-test",
    text: () => t("settings.speech.testPlayback.sample"),
    settingsOverride: () => ({
      playbackMode: drafts().playbackMode,
      ttsFormat: drafts().ttsFormat,
    }),
  })

  createEffect(() => {
    const speech = serverSettings().speech
    const nextDrafts = createDraftFields(speech)
    if (!isSaving() && !isDirty()) {
      if (!isDraftEqual(drafts(), nextDrafts)) {
        setDrafts(nextDrafts)
      }
      if (apiKeyTouched()) {
        setApiKeyTouched(false)
      }
      if (clearStoredApiKey()) {
        setClearStoredApiKey(false)
      }
    }
  })

  createEffect(() => {
    void loadSpeechCapabilities()
  })

  const capabilityLabel = () => {
    if (speechCapabilitiesLoading()) return t("settings.speech.status.loading")
    if (speechCapabilitiesError()) return t("settings.speech.status.error")
    return speechCapabilities()?.configured ? t("settings.speech.status.configured") : t("settings.speech.status.missing")
  }

  const updateVoxDraft = <K extends keyof VoxCpmDraft>(key: K, value: VoxCpmDraft[K]) => {
    setSaveStatus("idle")
    setDrafts((current) => ({ ...current, voxcpm: { ...current.voxcpm, [key]: value } }))
  }

  const updateOpenUltronDraft = (key: keyof DraftFields["openultron"], value: string) => {
    setSaveStatus("idle")
    setDrafts((current) => ({ ...current, openultron: { ...current.openultron, [key]: value } }))
  }

  const updateDraft = (key: Exclude<keyof DraftFields, "voxcpm">, value: string) => {
    setSaveStatus("idle")
    if (key === "apiKey") {
      setApiKeyTouched(true)
      setClearStoredApiKey(false)
    }
    setDrafts((current) => ({ ...current, [key]: value }))
  }

  const apiKeyDirty = createMemo(() => clearStoredApiKey() || drafts().apiKey.trim().length > 0)
  const playbackSupport = createMemo(() =>
    getSpeechPlaybackSupport({
      playbackMode: drafts().playbackMode,
      ttsFormat: drafts().ttsFormat,
      capabilities: speechCapabilities(),
    }),
  )
  const compatibilityMessage = createMemo(() => {
    const capabilities = speechCapabilities()
    if (!capabilities?.available || !capabilities?.configured || !capabilities?.supportsTts) {
      return null
    }
    if (drafts().playbackMode === "streaming" && !capabilities.supportsStreamingTts) {
      return t("settings.speech.compatibility.streamingUnavailable")
    }
    if (drafts().playbackMode === "streaming" && !playbackSupport().available) {
      return t("settings.speech.compatibility.browserStreamingUnavailable")
    }
    return t("settings.speech.compatibility.runtimeNote")
  })

  const isDirty = createMemo(() => {
    const speech = serverSettings().speech
    const current = drafts()
    return (
      apiKeyDirty() ||
      current.provider !== speech.provider ||
      (current.baseUrl || "") !== (speech.baseUrl || "") ||
      current.sttModel !== speech.sttModel ||
      current.ttsModel !== speech.ttsModel ||
      current.ttsVoice !== speech.ttsVoice ||
      current.playbackMode !== speech.playbackMode ||
      current.ttsFormat !== speech.ttsFormat ||
      JSON.stringify(current.voxcpm) !== JSON.stringify(createVoxCpmDraft(speech.voxcpm, speech.ttsVoice)) ||
      JSON.stringify(current.openultron) !==
        JSON.stringify({
          baseUrl: speech.openultron?.baseUrl ?? "",
          voiceId: speech.openultron?.voiceId ?? "",
          speed: speech.openultron?.speed !== undefined ? String(speech.openultron.speed) : "",
        })
    )
  })

  const saveStatusLabel = () => {
    if (isSaving()) return t("settings.speech.save.saving")
    if (saveStatus() === "saved") return t("settings.speech.save.saved")
    if (saveStatus() === "error") return t("settings.speech.save.error")
    return t("settings.speech.save.unsaved")
  }

  async function handleSave() {
    if (!isDirty() || isSaving()) return
    const current = drafts()
    setIsSaving(true)
    setSaveStatus("idle")
    try {
      const trimmedApiKey = current.apiKey.trim()
      const isVoxCpm = current.provider === "voxcpm"
      const speed = Number.parseFloat(current.openultron.speed)
      await updateSpeechSettings({
        provider: current.provider,
        ...(clearStoredApiKey() ? { apiKey: null } : trimmedApiKey ? { apiKey: trimmedApiKey } : {}),
        baseUrl: current.baseUrl.trim() || undefined,
        sttModel: current.sttModel.trim() || undefined,
        ttsModel: isVoxCpm ? "voxcpm2" : current.ttsModel.trim() || undefined,
        // VoxCPM2's voice is picked in its own section.
        ttsVoice: (isVoxCpm ? current.voxcpm.voice : current.ttsVoice).trim() || undefined,
        playbackMode: current.playbackMode,
        ttsFormat: current.ttsFormat,
        voxcpm: voxCpmUpdateFromDraft(current.voxcpm),
        // OpenUltron (SCR-2026-12-20-001): base URL, Kokoro voice and speed.
        openultron: {
          baseUrl: current.openultron.baseUrl.trim() || undefined,
          voiceId: current.openultron.voiceId.trim() || undefined,
          speed: Number.isFinite(speed) && speed >= 0.25 && speed <= 4 ? speed : undefined,
        },
      })
      await loadSpeechCapabilities(true)
      setDrafts(createDraftFields(serverSettings().speech))
      setApiKeyTouched(false)
      setClearStoredApiKey(false)
      setSaveStatus("saved")
    } catch (error) {
      log.error("Failed to save speech settings", error)
      setSaveStatus("error")
    } finally {
      setIsSaving(false)
    }
  }

  return (
    <div class="settings-card">
      <div class="settings-card-header">
        <div class="settings-card-heading-with-icon">
          <Volume2 class="settings-card-heading-icon" />
          <div>
            <h3 class="settings-card-title">{t("settings.speech.title")}</h3>
            <p class="settings-card-subtitle">{t("settings.speech.subtitle")}</p>
          </div>
        </div>
        <span class="settings-scope-badge settings-scope-badge-server">{t("settings.scope.server")}</span>
      </div>

      <div class="settings-stack">
        <SelectField
          label={t("settings.speech.provider.title")}
          caption={t("settings.speech.provider.subtitle")}
          value={drafts().provider}
          onInput={(value) => {
            const provider = value as SpeechProviderPreference
            updateDraft("provider", provider)
            if (provider === "voxcpm") {
              // Deepgram/OpenAI voice names aren't VoxCPM2 voices; start from the sidecar default.
              const voice = drafts().voxcpm.voice
              if (!voice || voice.startsWith("aura-") || voice.startsWith("gpt-")) updateVoxDraft("voice", "concierge")
            }
            if (provider === "ultron") {
              // Everything Ultron supports, replacing leftovers from the previous provider.
              updateDraft("baseUrl", ULTRON_SPEECH_DEFAULTS.baseUrl)
              updateDraft("sttModel", ULTRON_SPEECH_DEFAULTS.sttModel)
              updateDraft("ttsModel", ULTRON_SPEECH_DEFAULTS.ttsModel)
              updateDraft("ttsVoice", resolveUltronVoice(drafts().ttsVoice))
              updateDraft("ttsFormat", ULTRON_SPEECH_DEFAULTS.ttsFormat)
              updateDraft("playbackMode", ULTRON_SPEECH_DEFAULTS.playbackMode)
            }
            if (provider === "openultron") {
              // OpenUltron (SCR-2026-12-20-001): loopback `ultron serve` on :8000, no API key.
              // Kokoro WAV only, buffered playback; keep the saved openultron block.
              const openultron = drafts().openultron
              if (!openultron.baseUrl) updateOpenUltronDraft("baseUrl", OPENULTRON_SPEECH_DEFAULTS.baseUrl)
              if (!openultron.voiceId) updateOpenUltronDraft("voiceId", OPENULTRON_SPEECH_DEFAULTS.ttsVoice)
              updateDraft("baseUrl", openultron.baseUrl || OPENULTRON_SPEECH_DEFAULTS.baseUrl)
              updateDraft("sttModel", OPENULTRON_SPEECH_DEFAULTS.sttModel)
              updateDraft("ttsModel", OPENULTRON_SPEECH_DEFAULTS.ttsModel)
              updateDraft("ttsVoice", resolveUltronVoice(openultron.voiceId))
              updateDraft("ttsFormat", OPENULTRON_SPEECH_DEFAULTS.ttsFormat)
              updateDraft("playbackMode", OPENULTRON_SPEECH_DEFAULTS.playbackMode)
            }
            if (provider === "deepgram") {
              const current = drafts()
              if (!current.baseUrl || current.baseUrl.includes("openai.com")) {
                updateDraft("baseUrl", "https://api.deepgram.com/v1")
              }
              if (!current.sttModel || current.sttModel.includes("gpt-") || current.sttModel.includes("whisper")) {
                updateDraft("sttModel", "nova-3")
              }
              if (!current.ttsModel || current.ttsModel.includes("gpt-")) {
                updateDraft("ttsModel", "aura-2")
              }
              if (!current.ttsVoice || current.ttsVoice === "marin" || current.ttsVoice === "alloy") {
                updateDraft("ttsVoice", "aura-asteria-en")
              }
            }
          }}
          options={[
            { value: "ultron", label: t("settings.speech.provider.ultron") },
            { value: "openultron", label: t("settings.speech.provider.openultron") },
            { value: "voxcpm", label: t("settings.speech.provider.voxcpm") },
            { value: "openai-compatible", label: t("settings.speech.provider.openaiCompatible") },
            { value: "deepgram", label: t("settings.speech.provider.deepgram") },
          ]}
        />
        <div class="settings-toggle-row settings-toggle-row-compact">
          <div>
            <div class="settings-toggle-title">{t("settings.speech.status.configured")}</div>
            <div class="settings-toggle-caption">{saveStatusLabel()}</div>
          </div>
          <div class="settings-toolbar-inline">
            <span class="settings-inline-note">{capabilityLabel()}</span>
            <button
              type="button"
              class="selector-button selector-button-secondary w-auto whitespace-nowrap inline-flex items-center gap-2"
              onClick={() => void testSpeech.toggle()}
              disabled={isSaving()}
              title={testSpeech.buttonTitle()}
              aria-label={testSpeech.buttonTitle()}
            >
              <Show
                when={testSpeech.isLoading()}
                fallback={
                  <Show when={testSpeech.isPlaying()} fallback={<Volume2 class="w-3.5 h-3.5" aria-hidden="true" />}>
                    <Square class="w-3.5 h-3.5" aria-hidden="true" />
                  </Show>
                }
              >
                <Loader2 class="w-3.5 h-3.5 animate-spin" aria-hidden="true" />
              </Show>
              <span>
                {testSpeech.isPlaying()
                  ? t("settings.speech.testPlayback.stop")
                  : testSpeech.isLoading()
                    ? t("settings.speech.testPlayback.generating")
                    : t("settings.speech.testPlayback.action")}
              </span>
            </button>
            <button
              type="button"
              class="selector-button selector-button-primary w-auto whitespace-nowrap"
              onClick={() => void handleSave()}
              disabled={!isDirty() || isSaving()}
            >
              {isSaving() ? t("settings.speech.save.saving") : t("settings.speech.save.action")}
            </button>
          </div>
        </div>

        <Show
          when={drafts().provider !== "voxcpm"}
          fallback={<VoxCpmSpeechFields draft={drafts().voxcpm} settings={serverSettings().speech.voxcpm} onChange={updateVoxDraft} />}
        >
        <Show
          when={drafts().provider !== "openultron"}
          fallback={
            <>
              <div class="settings-inline-note">{t("settings.speech.openultron.note")}</div>
              <Field
                label={t("settings.speech.openultron.baseUrl.title")}
                caption={t("settings.speech.openultron.baseUrl.subtitle")}
                value={drafts().openultron.baseUrl}
                onInput={(value) => updateOpenUltronDraft("baseUrl", value)}
                placeholder={OPENULTRON_SPEECH_DEFAULTS.baseUrl}
              />
              <Field
                label={t("settings.speech.openultron.voice.title")}
                caption={t("settings.speech.openultron.voice.subtitle")}
                value={drafts().openultron.voiceId}
                onInput={(value) => updateOpenUltronDraft("voiceId", value)}
                placeholder={OPENULTRON_SPEECH_DEFAULTS.ttsVoice}
                icon={<Mic class="w-3.5 h-3.5 icon-muted flex-shrink-0" />}
              />
              <Field
                label={t("settings.speech.openultron.speed.title")}
                caption={t("settings.speech.openultron.speed.subtitle")}
                value={drafts().openultron.speed}
                onInput={(value) => updateOpenUltronDraft("speed", value)}
                placeholder="1.0"
              />
            </>
          }
        >
        <Field
          label={t("settings.speech.apiKey.title")}
          caption={t("settings.speech.apiKey.subtitle")}
          value={drafts().apiKey}
          onInput={(value) => updateDraft("apiKey", value)}
          type="password"
          placeholder={serverSettings().speech.hasApiKey ? t("settings.speech.apiKey.placeholder") : undefined}
        />
        <Show when={serverSettings().speech.hasApiKey && !apiKeyTouched() && drafts().apiKey.length === 0}>
          <div class="settings-inline-note">
            {clearStoredApiKey() ? t("settings.speech.apiKey.clearPending") : t("settings.speech.apiKey.storedNote")}{" "}
            <Show when={!clearStoredApiKey()}>
              <button
                type="button"
                class="selector-button selector-button-secondary w-auto whitespace-nowrap"
                onClick={() => {
                  setClearStoredApiKey(true)
                  setSaveStatus("idle")
                }}
              >
                {t("settings.speech.apiKey.clearAction")}
              </button>
            </Show>
          </div>
        </Show>
        <Field
          label={t("settings.speech.baseUrl.title")}
          caption={t("settings.speech.baseUrl.subtitle")}
          value={drafts().baseUrl}
          onInput={(value) => updateDraft("baseUrl", value)}
          placeholder={t("settings.speech.baseUrl.placeholder")}
        />
        <Field
          label={t("settings.speech.sttModel.title")}
          caption={t("settings.speech.sttModel.subtitle")}
          value={drafts().sttModel}
          onInput={(value) => updateDraft("sttModel", value)}
        />
        <Field
          label={t("settings.speech.ttsModel.title")}
          caption={t("settings.speech.ttsModel.subtitle")}
          value={drafts().ttsModel}
          onInput={(value) => updateDraft("ttsModel", value)}
        />
        <Field
          label={t("settings.speech.ttsVoice.title")}
          caption={t("settings.speech.ttsVoice.subtitle")}
          value={drafts().ttsVoice}
          onInput={(value) => updateDraft("ttsVoice", value)}
          icon={<Mic class="w-3.5 h-3.5 icon-muted flex-shrink-0" />}
        />
        </Show>
        </Show>
        <SelectField
          label={t("settings.speech.playbackMode.title")}
          caption={t("settings.speech.playbackMode.subtitle")}
          value={drafts().playbackMode}
          onInput={(value) => updateDraft("playbackMode", value as DraftFields["playbackMode"])}
          options={[
            { value: "streaming", label: t("settings.speech.playbackMode.streaming") },
            { value: "buffered", label: t("settings.speech.playbackMode.buffered") },
          ]}
        />
        <SelectField
          label={t("settings.speech.ttsFormat.title")}
          caption={t("settings.speech.ttsFormat.subtitle")}
          value={drafts().ttsFormat}
          onInput={(value) => updateDraft("ttsFormat", value as DraftFields["ttsFormat"])}
          options={[
            { value: "mp3", label: "MP3" },
            { value: "wav", label: "WAV" },
            { value: "opus", label: "Opus" },
            { value: "aac", label: "AAC" },
          ]}
        />

        <div class="settings-inline-note">{t("settings.speech.help")}</div>
        <Show when={compatibilityMessage()}>{(message) => <div class="settings-inline-note">{message()}</div>}</Show>
        <div class="settings-inline-note">{t("settings.speech.testPlayback.note")}</div>
      </div>
    </div>
  )
}

const Field: Component<{
  label: string
  caption: string
  value: string
  type?: string
  placeholder?: string
  onInput: (value: string) => void
  icon?: any
}> = (props) => {
  return (
    <div class="settings-toggle-row settings-toggle-row-compact">
      <div>
        <div class="settings-toggle-title">{props.label}</div>
        <div class="settings-toggle-caption">{props.caption}</div>
      </div>
      <div class="flex items-center gap-2 w-full min-w-0 sm:min-w-[18rem] sm:max-w-[24rem]">
        {props.icon}
        <input
          type={props.type ?? "text"}
          value={props.value}
          onInput={(event) => props.onInput(event.currentTarget.value)}
          class="selector-input w-full"
          placeholder={props.placeholder}
        />
      </div>
    </div>
  )
}

const SelectField: Component<{
  label: string
  caption: string
  value: string
  onInput: (value: string) => void
  options: Array<{ value: string; label: string }>
}> = (props) => {
  return (
    <div class="settings-toggle-row settings-toggle-row-compact">
      <div>
        <div class="settings-toggle-title">{props.label}</div>
        <div class="settings-toggle-caption">{props.caption}</div>
      </div>
      <div class="w-full min-w-0 sm:min-w-[18rem] sm:max-w-[24rem]">
        <select value={props.value} onInput={(event) => props.onInput(event.currentTarget.value)} class="selector-input w-full">
          <For each={props.options}>{(option) => <option value={option.value}>{option.label}</option>}</For>
        </select>
      </div>
    </div>
  )
}

export default SpeechSettingsCard
