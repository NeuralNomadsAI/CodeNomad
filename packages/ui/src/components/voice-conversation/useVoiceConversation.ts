import { onCleanup } from "solid-js"
import { voiceConversationStore } from "./store"
import { ConversationRecorder } from "../../lib/conversation-recorder"
import { RealtimeVoiceClient, setConversationRecorder, setOnPlaybackQueueEmpty, clearAudioQueue } from "../../lib/realtime-voice"
import { DEFAULT_CONVERSATION_VOICE, conversationVoiceRequest } from "../../lib/conversation-voice"
import { createUtteranceCollector } from "./utterance-collector"
import { tGlobal } from "../../lib/i18n"
import { loadSpeechCapabilities } from "../../stores/speech"
import { showToastNotification } from "../../lib/notifications"
import {
  isConversationModeEnabled,
  toggleConversationMode,
} from "../../stores/conversation-speech"
import type {
  VoiceConversationState,
  SessionRecording,
  VoiceConversationApi,
  VoiceConversationOptions,
} from "./types"

/**
 * Core hook for the unified voice conversation system.
 *
 * Manages the voice conversation lifecycle:
 *   idle → connecting → listening (VAD) → speaking (TTS) → listening → ...
 *   Any state → paused → listening (user interrupt/resume)
 *   Any state → idle (stop / session end / error)
 *
 * Integrates with:
 *  - RealtimeVoiceClient (WS → OpenAI Realtime API)
 *  - ConversationRecorder (both sides → CodeNomad server)
 */
export function useVoiceConversation(options: VoiceConversationOptions): VoiceConversationApi {
  let client: RealtimeVoiceClient | null = null
  let recorder: ConversationRecorder | null = null
  let recordedSessionId: string | undefined
  let recordingTimer: ReturnType<typeof setInterval> | null = null
  let responseInProgress = false
  /** Changes when a conversation ends, so that one still starting can tell. */
  let conversation = 0
  const utterances = createUtteranceCollector((text) => {
    options.onTranscript?.({ id: crypto.randomUUID(), role: "user", text, timestamp: Date.now() })
  })

  // ── Start conversation ──

  async function startConversation(): Promise<void> {
    const { state } = voiceConversationStore
    if (state() !== "idle" && state() !== "error") return

    // Left over from a conversation that failed
    endSession()
    const starting = conversation
    voiceConversationStore.setState("connecting")
    voiceConversationStore.setLastError(null)

    try {
      // 1. Ensure speech capabilities are loaded
      await loadSpeechCapabilities()

      // 2. Auth: the server accepts the StarGuard JWT or, failing that, the session cookie — nothing to check here.

      // 3. Get microphone permission early (so we fail fast)
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true })
      // Ended while the user was being asked for the microphone
      if (starting !== conversation) {
        stream.getTracks().forEach((t) => t.stop())
        return
      }

      // 4. Skip conversation-mode TTS — the Realtime API produces native audio
      //    output. Enabling the separate conversation-speech TTS (which reads
      //    text aloud via SpeechSynthesis/streaming) would double the audio.
      //    Disabled: toggleConversationMode(options.instanceId)

      // 5. Create RealtimeVoiceClient with custom callbacks
      const { engine, voice } = conversationVoiceRequest(options.voice?.() ?? DEFAULT_CONVERSATION_VOICE)
      utterances.nextUtterance()
      const current: RealtimeVoiceClient = new RealtimeVoiceClient(
        options.instanceId,
        // onStateChange
        (newState) => {
          if (client !== current) return
          // The server may still report on the reply that pausing cancelled
          if (voiceConversationStore.state() === "paused") return
          // Map RealtimeVoiceState to our VoiceConversationState
          switch (newState) {
            case "idle":
              // The connection is gone
              endSession()
              voiceConversationStore.setState("idle")
              break
            case "connected":
              // Agent done speaking — listening will re-trigger via playback callback
              break
            case "recording":
              recorder?.resume()
              voiceConversationStore.setState("listening")
              break
            case "speaking":
              recorder?.resume()
              voiceConversationStore.setState("speaking")
              responseInProgress = true
              utterances.flush()
              // Stop capture while agent is speaking
              stopCaptureForAgentResponse()
              break
            case "connecting":
              voiceConversationStore.setState("connecting")
              break
          }
        },
        // onTranscript — receives ASR text or agent text deltas
        (text, speaker) => {
          if (client !== current) return
          const finished = utterances.add(text, speaker, current.engine)
          if (finished && !responseInProgress) {
            responseInProgress = true
            stopCaptureForAgentResponse()
          }
        },
        // onError
        (message: string) => {
          if (client !== current) return
          utterances.flush()
          // Until it recovers, as it can by falling back to another engine
          recorder?.pause()
          voiceConversationStore.setLastError(message)
          voiceConversationStore.setState("error")
          showToastNotification({ title: "Voice conversation failed", message, variant: "error", duration: 8000 })
        },
        engine,
        voice,
      )
      client = current

      // 6. Register playback-empty callback for VAD loop
      setOnPlaybackQueueEmpty(() => {
        if (!client || voiceConversationStore.state() === "paused") return
        responseInProgress = false
        utterances.nextUtterance()
        voiceConversationStore.setState("listening")
        startCaptureAfterAgentResponse()
      })

      // 7. Release the mic stream (client will re-acquire via getUserMedia)
      stream.getTracks().forEach((t) => t.stop())

      // 8. Record what the client captures and plays
      startSessionRecording()

      // 9. Start the voice session
      await current.startRecording()
    } catch (err) {
      if (starting !== conversation) return
      const message = err instanceof Error ? err.message : "Failed to start voice conversation"
      voiceConversationStore.setLastError(message)
      voiceConversationStore.setState("error")
      showToastNotification({ title: "Voice conversation failed", message, variant: "error", duration: 8000 })
    }
  }

  // ── Helpers to stop/start capture around agent responses ──

  function stopCaptureForAgentResponse() {
    if (client) {
      client.stopRecording() // sends voice_stop, stops PCM16
    }
  }

  function startCaptureAfterAgentResponse() {
    if (client && voiceConversationStore.state() !== "paused" && voiceConversationStore.state() !== "idle") {
      void client.startRecording()
    }
  }

  // ── Pause / Resume / Stop ──

  function pauseConversation() {
    voiceConversationStore.setState("paused")
    client?.pause()
    recorder?.pause()
  }

  function resumeConversation() {
    if (voiceConversationStore.state() === "paused") {
      voiceConversationStore.setState("listening")
      recorder?.resume()
      responseInProgress = false
      utterances.nextUtterance()
      startCaptureAfterAgentResponse()
    }
  }

  async function stopConversation(): Promise<void> {
    endSession()

    // Disable conversation mode
    if (isConversationModeEnabled(options.instanceId)) {
      toggleConversationMode(options.instanceId)
    }

    voiceConversationStore.setState("idle")
  }

  /** Disconnect, microphone first, and save the recording in the background. */
  function endSession() {
    conversation++
    utterances.flush()
    const ended = client
    client = null
    if (ended) {
      setOnPlaybackQueueEmpty(null)
      ended.disconnect()
      responseInProgress = false
    }
    void finalizeRecording()
  }

  // ── Interruption (user clicks during speaking) ──

  function interruptAgent() {
    if (client) {
      client.cancelResponse()
    }
    clearAudioQueue()
    responseInProgress = false
    utterances.nextUtterance()
    voiceConversationStore.setState("listening")
    startCaptureAfterAgentResponse()
  }

  // ── Session recording ──

  function startSessionRecording() {
    // A draft has no session yet, so nothing could find its recording again
    if (!options.sessionId || options.sessionId === "__no_session_draft__") return
    recordedSessionId = options.sessionId
    voiceConversationStore.setRecordingDuration(0)
    try {
      const started = new ConversationRecorder()
      recorder = started
      setConversationRecorder(started)
      voiceConversationStore.setIsRecording(true)
      recordingTimer = setInterval(() => {
        voiceConversationStore.setRecordingDuration(started.durationMs / 1000)
      }, 1000)
    } catch (err) {
      // The conversation goes on without a recording
      console.error("[useVoiceConversation] Failed to start recording:", err)
    }
  }

  async function finalizeRecording() {
    const ended = recorder
    if (!ended) return
    recorder = null
    setConversationRecorder(null)
    if (recordingTimer) clearInterval(recordingTimer)
    recordingTimer = null
    voiceConversationStore.setIsRecording(false)

    const sessionId = recordedSessionId
    const recording = await ended.stop().catch(() => null)
    if (!recording || !sessionId) return
    const { audio, durationMs } = recording

    try {
      // Step 1: Upload raw audio to CodeNomad server
      const audioRes = await fetch("/api/tokidapp/recordings/audio", {
        method: "POST",
        headers: {
          "Content-Type": "audio/webm",
          "X-Session-Id": sessionId,
          "X-Duration": durationMs.toString(),
        },
        body: audio,
      })
      if (!audioRes.ok) throw new Error(`Audio upload failed: ${audioRes.status}`)
      const { blobUrl } = await audioRes.json()

      // Step 2: Persist recording metadata
      const response = await fetch("/api/tokidapp/recordings", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          blobUrl,
          sessionId,
          duration: durationMs.toString(),
        }),
      })

      if (!response.ok) throw new Error(`Upload failed: ${response.status}`)
      const data = await response.json()

      voiceConversationStore.addRecording({
        id: data.id,
        sessionId,
        blobUrl: data.blobUrl,
        durationMs,
        transcript: "",
        createdAt: new Date().toISOString(),
      })
    } catch (err) {
      console.error("[useVoiceConversation] Failed to upload recording:", err)
      showToastNotification({ message: tGlobal("voiceConversation.error.upload"), variant: "error" })
    }
  }

  // ── Session restoration ──

  async function restoreSession(sessionId: string): Promise<SessionRecording[]> {
    try {
      const response = await fetch(`/api/tokidapp/recordings?sessionId=${encodeURIComponent(sessionId)}`)
      if (!response.ok) return []
      const data = await response.json()
      const recs: SessionRecording[] = data.recordings ?? []
      if (recs.length > 0) {
        voiceConversationStore.setRecordings(recs)
      }
      return recs
    } catch (err) {
      console.error("[useVoiceConversation] Failed to restore session:", err)
      return []
    }
  }

  // ── Cleanup on component unmount ──

  onCleanup(() => {
    const wasActive = client !== null
    endSession()
    // The state is shared: the next prompt would show a conversation that has ended
    if (wasActive) voiceConversationStore.setState("idle")
  })

  return {
    startConversation,
    pauseConversation,
    resumeConversation,
    stopConversation,
    interruptAgent,
    restoreSession,
  }
}
