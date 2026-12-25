/** 48 kbit/s is plenty for speech: about 20 MB an hour. */
const BITS_PER_SECOND = 48_000

export interface ConversationRecording {
  audio: Blob
  durationMs: number
}

/**
 * Records both sides of a voice conversation into one WebM file. It does not open the microphone itself:
 * it hears only what the conversation captures and plays, so a paused microphone is not recorded either.
 */
export class ConversationRecorder {
  // Its own context: the playback one runs at 24 kHz, and Firefox does not connect a microphone to that
  private context = new AudioContext()
  private mix = this.context.createMediaStreamDestination()
  private recorder: MediaRecorder
  private chunks: Blob[] = []
  private microphone: MediaStreamAudioSourceNode | null = null
  private reply: AudioBufferSourceNode | null = null
  private recordedMs = 0
  private resumedAt: number | null = Date.now()

  /** Starts recording. Throws if the browser cannot record WebM. */
  constructor() {
    try {
      const opus = "audio/webm;codecs=opus"
      this.recorder = new MediaRecorder(this.mix.stream, {
        mimeType: MediaRecorder.isTypeSupported(opus) ? opus : "audio/webm",
        audioBitsPerSecond: BITS_PER_SECOND,
      })
      this.recorder.ondataavailable = (event) => {
        if (event.data.size > 0) this.chunks.push(event.data)
      }
      this.recorder.start()
    } catch (error) {
      void this.context.close()
      throw error
    }
    void this.context.resume()
  }

  /** Time recorded so far, without pauses. */
  get durationMs(): number {
    return this.recordedMs + (this.resumedAt === null ? 0 : Date.now() - this.resumedAt)
  }

  /** Record this microphone stream from now on, or none. */
  setMicrophone(stream: MediaStream | null): void {
    this.microphone?.disconnect()
    this.microphone = stream && this.context.createMediaStreamSource(stream)
    this.microphone?.connect(this.mix)
  }

  /** Record a piece of the assistant's reply as it is played. */
  playReply(buffer: AudioBuffer): void {
    this.reply = this.context.createBufferSource()
    this.reply.buffer = buffer
    this.reply.connect(this.mix)
    this.reply.start()
  }

  stopReply(): void {
    this.reply?.stop()
    this.reply = null
  }

  pause(): void {
    this.recordedMs = this.durationMs
    this.resumedAt = null
    if (this.recorder.state === "recording") this.recorder.pause()
  }

  resume(): void {
    this.resumedAt ??= Date.now()
    if (this.recorder.state === "paused") this.recorder.resume()
  }

  /** Ends the recording; null if there is nothing in it. */
  async stop(): Promise<ConversationRecording | null> {
    this.pause()
    this.setMicrophone(null)
    if (this.recorder.state !== "inactive") {
      // The audio is handed over only after stop() has returned
      await new Promise<void>((resolve) => {
        this.recorder.onstop = () => resolve()
        this.recorder.stop()
      })
    }
    await this.context.close()
    return this.chunks.length > 0 ? { audio: new Blob(this.chunks, { type: "audio/webm" }), durationMs: this.durationMs } : null
  }
}
