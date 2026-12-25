/** Ultron voice turns: what each one reports to usage metering. */
import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test"

const metered: any[] = []
const actualUsage = await import("../../../../lib/ai-usage")
mock.module("../../../../lib/ai-usage", () => ({
  ...actualUsage,
  meterVoiceTurn: mock((args: any) => { metered.push(args) }),
}))
mock.module("../voice-session-start", () => ({ openVoiceAgentSession: mock(async () => null) }))

const { createUltronSession } = await import("../voice-speech-orchestrator-ultron")
const { pcm16ToWav } = await import("../ultron-client")

const originalFetch = globalThis.fetch
let chatChunks: object[] = []

beforeEach(() => {
  metered.length = 0
  globalThis.fetch = mock(async (input: any) => {
    const url = String(input)
    if (url.includes("/chat/completions")) {
      return new Response(chatChunks.map((c) => `data: ${JSON.stringify(c)}\n\n`).join("") + "data: [DONE]\n\n")
    }
    if (url.includes("transcribe")) return Response.json({ text: "What is the weather today?" })
    if (url.includes("synthesize")) return new Response(new Uint8Array(pcm16ToWav(Buffer.alloc(480))))
    return Response.json({ ok: true })
  }) as any
})

afterEach(() => { globalThis.fetch = originalFetch })

/** Speak half a second of loud audio, then wait out the end-of-speech silence. */
async function runTurn() {
  const session = createUltronSession({ engine: "ultron", sessionId: "voice_u1", userId: "u1", localEngines: { onSessionEnd: () => {} } } as any)
  session.onError = (err) => { throw err }
  const replied = new Promise<string>((resolve) => { session.onResponse = resolve })
  const pcm = Buffer.alloc(24000)
  for (let i = 0; i < pcm.length; i += 2) pcm.writeInt16LE(i % 4 ? 8000 : -8000, i)
  session.sendAudio(pcm.toString("base64"))
  const reply = await replied
  session.destroy()
  return reply
}

describe("ultron usage metering", () => {
  test("leaves the counts to be estimated when the sidecar reports none", async () => {
    chatChunks = [{ choices: [{ delta: { content: "It is sunny." } }] }]
    expect(await runTurn()).toBe("It is sunny.")

    expect(metered).toHaveLength(1)
    expect(metered[0].usage ?? null).toBeNull()
    expect(metered[0].promptText).toContain("What is the weather today?")
    expect(metered[0].completionText).toBe("It is sunny.")
  })

  test("uses the counts from the stream's final chunk", async () => {
    chatChunks = [
      { choices: [{ delta: { content: "It is sunny." } }] },
      { choices: [], usage: { prompt_tokens: 120, completion_tokens: 7 } },
    ]
    await runTurn()

    expect(metered[0].usage).toMatchObject({ promptTokens: 120, completionTokens: 7, usageSource: "PROVIDER_REPORTED" })
  })
})
