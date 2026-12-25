/** The TokiDAPP chat socket must hand microphone input to Ultron, not to OpenAI Realtime. */
import { EventEmitter } from "events"
import { beforeEach, describe, expect, mock, test } from "bun:test"

const ultron = { connected: true, sendAudio: mock((_chunk: string) => {}), stop: mock(() => {}), finishInput: mock(() => {}), destroy: mock(() => {}) }
const sendAudioChunk = mock(() => {})

const orchestrator = await import("../../plugins/tokidapp/concierge/voice-speech-orchestrator")
mock.module("../../plugins/tokidapp/concierge/voice-speech-orchestrator", () => ({ ...orchestrator, getVoiceSession: () => ultron }))
const realtime = await import("../../plugins/tokidapp/concierge/openai-realtime")
mock.module("../../plugins/tokidapp/concierge/openai-realtime", () => ({ ...realtime, sendAudioChunk }))

const { attachTokidappSocket } = await import("../routes/tokidapp-socket")
const { setActiveVoiceEngine } = await import("../../plugins/tokidapp/concierge/voice-fallback")
const { tokidappSessionId } = await import("../ws-socket-registry")

class FakeSocket extends EventEmitter {
  readyState = 1
  sent: any[] = []
  send(msg: string) { this.sent.push(JSON.parse(msg)) }
  close() {}
}

describe("tokidapp socket with the ultron engine", () => {
  let ws: FakeSocket

  beforeEach(() => {
    ultron.sendAudio.mockClear()
    ultron.stop.mockClear()
    ultron.finishInput.mockClear()
    ws = new FakeSocket()
    attachTokidappSocket(ws as any, "user-1", true)
    setActiveVoiceEngine(tokidappSessionId("user-1"), "ultron")
  })

  const receive = (msg: object) => ws.emit("message", JSON.stringify(msg), false)

  test("sends audio to ultron", () => {
    receive({ type: "audio", data: "AAAA" })
    expect(ultron.sendAudio).toHaveBeenCalledWith("AAAA")
    expect(sendAudioChunk).not.toHaveBeenCalled()
  })

  test("voice_interrupt stops ultron", () => {
    receive({ type: "voice_interrupt" })
    expect(ultron.stop).toHaveBeenCalledTimes(1)
    expect(ws.sent.at(-1).type).toBe("voice_interrupted")
  })

  test("voice_stop has ultron answer what it heard, without cutting it off", () => {
    receive({ type: "voice_stop" })
    expect(ultron.finishInput).toHaveBeenCalledTimes(1)
    expect(ultron.stop).not.toHaveBeenCalled()
    expect(ws.sent.at(-1).type).toBe("voice_stream_complete")
  })
})

test("on the web app's voice socket, cancel stops ultron", async () => {
  const { attachVoiceSocket } = await import("../routes/tokidapp-voice-socket")
  const ws = new FakeSocket()
  attachVoiceSocket(ws as any, "user-1")
  setActiveVoiceEngine("voice_user-1", "ultron")
  ultron.stop.mockClear()
  ws.emit("message", JSON.stringify({ type: "cancel" }), false)
  expect(ultron.stop).toHaveBeenCalledTimes(1)
  expect(ws.sent.at(-1).type).toBe("voice_cancelled")
})
