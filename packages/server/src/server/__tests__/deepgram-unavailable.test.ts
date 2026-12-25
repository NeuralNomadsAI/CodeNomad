/** Asking for Deepgram on a server that has no key for it. */
import { expect, mock, test } from "bun:test"

delete process.env.DEEPGRAM_API_KEY
process.env.DEEPGRAM_ENABLED = "false"
process.env.VOICE_FALLBACK_CHAIN = "deepgram,local,browser"
const created: any[] = []
const orchestrator = await import("../../plugins/tokidapp/concierge/voice-speech-orchestrator")
mock.module("../../plugins/tokidapp/concierge/voice-speech-orchestrator", () => ({
  ...orchestrator,
  isEngineAvailable: () => true,
  createAndRegisterVoiceSession: async (params: any) => {
    created.push(params)
    return { onStatus() {} }
  },
}))
const { startDeepgramVoiceSession } = await import("../routes/tokidapp-voice-engines")

test("goes on with the next engine, and with that engine's own voice", async () => {
  const sent: any[] = []
  await startDeepgramVoiceSession("voice_nokey", "aura-luna-en", { send: (m) => { sent.push(JSON.parse(m)) } })
  await new Promise((r) => setTimeout(r, 20))
  expect(sent.find((m) => m.type === "voice_fallback")).toMatchObject({ from: "deepgram", to: "local" })
  expect(created.map((c) => c.engine)).toEqual(["local"])
  expect(created[0].voice).not.toContain("aura")
})
