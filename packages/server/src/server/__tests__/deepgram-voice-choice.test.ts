/** Which voice a Deepgram session speaks with. */
import { EventEmitter } from "events"
import { afterAll, afterEach, expect, mock, test } from "bun:test"

class FakeWebSocket extends EventEmitter {
  static OPEN = 1
  static instances: FakeWebSocket[] = []
  readyState = 0
  constructor(public url: string) {
    super()
    FakeWebSocket.instances.push(this)
  }
  addEventListener() {}
  send() {}
  close() { this.readyState = 3 }
}
mock.module("ws", () => ({ default: FakeWebSocket, WebSocket: FakeWebSocket, WebSocketServer: class {} }))
const db = await import("../../lib/db")
mock.module("../../lib/db", () => ({ ...db, getTokidappDb: () => { throw new Error("no database in this test") } }))
const realFetch = globalThis.fetch
globalThis.fetch = (async () => new Response("{}")) as any
afterAll(() => { globalThis.fetch = realFetch })

process.env.DEEPGRAM_API_KEY = "test"
process.env.DEEPGRAM_ENABLED = "true"
process.env.DEEPGRAM_TTS_VOICE = "aura-hera-en"
const { startDeepgramVoiceSession } = await import("../routes/tokidapp-voice-engines")
const { endDeepgramSession, getDeepgramSession } = await import("../../plugins/tokidapp/concierge/deepgram-realtime")

const ID = "voice_choice"
afterEach(() => { endDeepgramSession(ID); FakeWebSocket.instances = [] })

/** Start (or go on with) the session; returns the voice announced to the client. */
async function start(voice?: unknown) {
  const sent: any[] = []
  await startDeepgramVoiceSession(ID, voice, { send: (m) => { sent.push(JSON.parse(m)) } })
  for (let i = 0; i < 100 && !sent.some((m) => m.type === "voice_ready"); i++) await new Promise((r) => setTimeout(r, 10))
  return sent.find((m) => m.type === "voice_ready")?.voice
}
const speakers = () => FakeWebSocket.instances.filter((ws) => ws.url.includes("/v1/speak"))
const models = () => speakers().map((ws) => new URL(ws.url).searchParams.get("model"))

test("the voice asked for is the one Deepgram is asked for, else the configured one", async () => {
  for (const [asked, used] of [
    ["aura-luna-en", "aura-luna-en"], ["Aura-2-Thalia-EN", "aura-2-thalia-en"],
    [undefined, "aura-hera-en"], ["marin", "aura-hera-en"], ["aura-2-x&model=y", "aura-hera-en"], [7, "aura-hera-en"],
  ]) {
    expect(await start(asked)).toBe(used as string)
    expect(models()).toEqual([used as string])
    endDeepgramSession(ID)
    FakeWebSocket.instances = []
  }
})

test("another voice replaces a running session; the same or none keeps it", async () => {
  await start("aura-luna-en")
  const session = getDeepgramSession(ID)
  expect(await start("aura-luna-en")).toBe("aura-luna-en")
  expect(await start()).toBe("aura-luna-en")
  expect(getDeepgramSession(ID)).toBe(session)

  expect(await start("aura-orion-en")).toBe("aura-orion-en")
  expect(models()).toEqual(["aura-luna-en", "aura-orion-en"])
  expect(speakers()[0].readyState).toBe(3)
  expect(getDeepgramSession(ID)?.voice).toBe("aura-orion-en")
})
