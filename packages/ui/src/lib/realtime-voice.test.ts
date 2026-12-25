import assert from "node:assert/strict"
import { after, beforeEach, describe, it } from "node:test"

import type { ConversationRecorder } from "./conversation-recorder"
import { RealtimeVoiceClient, enqueueAudioChunk, setConversationRecorder, setOnPlaybackQueueEmpty } from "./realtime-voice"

const settle = () => new Promise((resolve) => setTimeout(resolve, 5))
const saved = Object.fromEntries(["WebSocket", "AudioContext", "navigator"].map((name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)]))
const define = (name: string, value: unknown) => Object.defineProperty(globalThis, name, { value, configurable: true, writable: true })

let socket: any
let processors: any[] = []
let sources: any[] = []
let liveMicrophones = 0
let openMicrophone: () => Promise<void> = async () => {}

class FakeSocket {
  static OPEN = 1
  static CONNECTING = 0
  readyState = 0
  sent: any[] = []
  onopen?: () => void
  onmessage?: (event: { data: string }) => void
  constructor() {
    socket = this
    queueMicrotask(() => { this.readyState = 1; this.onopen?.() })
  }
  send(message: string) { this.sent.push(JSON.parse(message)) }
  close() {}
  receive(message: object) { this.onmessage?.({ data: JSON.stringify(message) }) }
}
const node = () => ({ connect() {}, disconnect() {}, gain: { value: 1 } })
class FakeAudioContext {
  state = "running"
  sampleRate = 24000
  destination = {}
  async resume() {}
  async close() {}
  createMediaStreamSource() { return node() }
  createGain() { return node() }
  createScriptProcessor() {
    const processor: any = { ...node(), onaudioprocess: null }
    processors.push(processor)
    return processor
  }
  createBuffer() { return { getChannelData: () => ({ set() {} }) } }
  createBufferSource() {
    const source: any = { ...node(), start() {}, stopped: false, stop() { source.stopped = true } }
    sources.push(source)
    return source
  }
}

define("WebSocket", FakeSocket)
define("AudioContext", FakeAudioContext)
define("navigator", {
  mediaDevices: {
    getUserMedia: async () => {
      await openMicrophone()
      liveMicrophones++
      return { getTracks: () => [{ stop: () => { liveMicrophones-- } }] }
    },
  },
})
after(() => {
  for (const [name, descriptor] of Object.entries(saved)) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor)
    else delete (globalThis as any)[name]
  }
})

describe("pausing a voice conversation", () => {
  let states: string[] = []
  let client: RealtimeVoiceClient

  beforeEach(async () => {
    processors = []
    sources = []
    liveMicrophones = 0
    openMicrophone = async () => {}
    states = []
    client = new RealtimeVoiceClient("i", (state) => states.push(state), () => {})
    await client.startRecording()
  })
  const ready = async () => { socket.receive({ type: "voice_ready", engine: "ultron" }); await settle() }

  it("turns the microphone off, and on again when resumed", async () => {
    await ready()
    assert.equal(liveMicrophones, 1)
    client.pause()
    assert.equal(liveMicrophones, 0)
    assert.equal(socket.sent.at(-1).type, "cancel")

    socket.receive({ type: "voice_cancelled" })
    await client.startRecording()
    socket.receive({ type: "voice_cancelled" })
    await ready()
    assert.equal(liveMicrophones, 1)
    client.disconnect()
    assert.equal(liveMicrophones, 0)
  })

  it("keeps the microphone off when paused before it was on", async () => {
    client.pause()
    await ready()
    assert.equal(liveMicrophones, 0)

    let open = () => {}
    openMicrophone = () => new Promise((resolve) => { open = resolve })
    await client.startRecording()
    await ready()
    client.pause()
    open()
    await settle()
    assert.equal(liveMicrophones, 0)
    client.disconnect()
  })

  it("silences the assistant at once and ignores the rest of its reply", async () => {
    await ready()
    let drained = 0
    setOnPlaybackQueueEmpty(() => { drained++ })
    const chunk = Buffer.from([0, 0, 1, 0]).toString("base64")
    socket.receive({ type: "audio", data: chunk })
    await settle()
    assert.equal(sources.length, 1)
    client.pause()
    assert.equal(sources[0].stopped, true)
    states = []
    socket.receive({ type: "audio", data: chunk })
    await settle()
    assert.equal(sources.length, 1)
    assert.deepEqual(states, [])
    assert.equal(drained, 0)

    // Playback works again afterwards
    enqueueAudioChunk(chunk)
    await settle()
    assert.equal(sources.length, 2)
    sources[1].onended()
    await settle()
    assert.equal(drained, 1)
    setOnPlaybackQueueEmpty(null)
    client.disconnect()
  })

  it("hands the microphone and what is played to the recorder, and not while paused", async () => {
    const log: string[] = []
    setConversationRecorder({
      setMicrophone: (stream: MediaStream | null) => log.push(stream ? "microphone on" : "microphone off"),
      playReply: () => log.push("reply"),
      stopReply: () => log.push("reply cut"),
    } as unknown as ConversationRecorder)
    await ready()
    const audio = { type: "audio", data: Buffer.from([0, 0, 1, 0]).toString("base64") }
    socket.receive(audio)
    await settle()
    client.pause()
    socket.receive(audio)
    await settle()
    assert.deepEqual(log, ["microphone on", "reply", "microphone off", "reply cut"])
    await client.startRecording()
    await ready()
    assert.equal(log[log.length - 1], "microphone on")
    client.disconnect()
    setConversationRecorder(null)
  })
})
