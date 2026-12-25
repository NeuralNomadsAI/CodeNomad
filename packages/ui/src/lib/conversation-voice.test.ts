import assert from "node:assert/strict"
import { afterEach, describe, it } from "node:test"

import { createUtteranceCollector } from "../components/voice-conversation/utterance-collector"
import { conversationVoiceOptions, conversationVoiceRequest, normalizeConversationVoice } from "./conversation-voice"
import { RealtimeVoiceClient } from "./realtime-voice"

describe("the conversation voice", () => {
  it("uses Deepgram for its voices and the default engine otherwise", () => {
    assert.deepEqual(conversationVoiceRequest("aura-2-thalia-en"), { engine: "deepgram", voice: "aura-2-thalia-en" })
    assert.deepEqual(conversationVoiceRequest("default"), { engine: "ultron" })
    assert.deepEqual(conversationVoiceRequest("marin"), { engine: "ultron" })
    for (const saved of [undefined, 3, "nope"]) assert.equal(normalizeConversationVoice(saved), "default")
  })

  it("labels each voice differently", () => {
    const labels = conversationVoiceOptions.map((option) => option.label)
    assert.equal(new Set(labels).size, labels.length)
    assert.ok(labels.includes("Deepgram Aura-2 – Thalia") && labels.includes("Deepgram Aura – Luna"))
  })
})

describe("what is posted to the chat", () => {
  const collect = () => {
    const posts: string[] = []
    return { posts, collector: createUtteranceCollector((text) => posts.push(text)) }
  }

  it("joins Deepgram's pieces until the assistant answers, and never posts the assistant's words", () => {
    const { posts, collector } = collect()
    collector.add("Hey there. I'm the assistant.", "assistant", "deepgram")
    assert.equal(collector.add("Please open", "user", "deepgram"), false)
    collector.add("the settings page", "user", "deepgram")
    assert.deepEqual(posts, [])
    collector.add("Sure", "assistant", "deepgram")
    collector.add(", one moment", "assistant", "deepgram")
    assert.deepEqual(posts, ["Please open the settings page"])
  })

  it("posts the first transcript of an utterance from other engines", () => {
    const { posts, collector } = collect()
    collector.add("⚠️ switched engine", "assistant", "ultron")
    assert.equal(collector.add("hello", "user", "ultron"), true)
    assert.equal(collector.add("hello again", "user", "ultron"), false)
    collector.nextUtterance()
    collector.add("next", "user", "ultron")
    assert.deepEqual(posts, ["hello", "next"])
  })
})

describe("the voice client", () => {
  const real = globalThis.WebSocket
  afterEach(() => { globalThis.WebSocket = real })

  it("asks for the engine and voice, and tells who is speaking", async () => {
    const sent: any[] = []
    let socket: any
    globalThis.WebSocket = class {
      static OPEN = 1
      static CONNECTING = 0
      readyState = 0
      onopen?: () => void
      constructor() {
        socket = this
        queueMicrotask(() => { this.readyState = 1; this.onopen?.() })
      }
      send(message: string) { sent.push(JSON.parse(message)) }
      close() {}
    } as any
    const heard: string[] = []
    const client = new RealtimeVoiceClient("i", () => {}, (text, speaker) => heard.push(`${speaker}: ${text}`), () => {}, "deepgram", "aura-luna-en")
    await client.startRecording()
    assert.deepEqual(sent[0], { type: "voice_start", engine: "deepgram", voice: "aura-luna-en" })

    const receive = (message: object) => socket.onmessage({ data: JSON.stringify(message) })
    receive({ type: "stream", delta: "Hey" })
    receive({ type: "user_transcript", content: "Hi" })
    receive({ type: "voice_fallback", to: "local", notice: "switched" })
    assert.deepEqual(heard, ["assistant: Hey", "user: Hi", "assistant: \n⚠️ switched\n"])
    assert.equal(client.engine, "local")
    client.disconnect()
  })
})
