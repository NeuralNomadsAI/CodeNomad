import type { RealtimeVoiceEngine, TranscriptSpeaker } from "../../lib/realtime-voice"

/**
 * Turns the transcripts of a voice session into one chat message per utterance of the user.
 *
 * Most engines send an utterance as a whole, so its first transcript is the message. Deepgram sends long
 * speech in pieces, which are joined until the assistant starts to answer.
 */
export function createUtteranceCollector(post: (text: string) => void) {
  let pieces: string[] = []
  let posted = false

  function flush() {
    const text = pieces.join(" ")
    pieces = []
    if (text) post(text)
  }

  return {
    /** Returns whether the user has finished the utterance. */
    add(text: string, speaker: TranscriptSpeaker, engine: RealtimeVoiceEngine): boolean {
      if (speaker === "assistant") {
        flush()
        return false
      }
      if (!text.trim()) return false
      if (engine === "deepgram") {
        pieces.push(text.trim())
        return false
      }
      if (posted) return false
      posted = true
      post(text)
      return true
    },
    /** Post what has been said so far. */
    flush,
    /** The assistant's turn is over. */
    nextUtterance() {
      posted = false
    },
  }
}
