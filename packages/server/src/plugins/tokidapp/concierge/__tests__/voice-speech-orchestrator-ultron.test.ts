/** Ultron voice turns: when they are answered, and what they report to usage metering. */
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
let transcripts: string[] = []
let onTranscribe: () => Promise<void> = async () => {}
let chats: any[] = []

beforeEach(() => {
  metered.length = 0
  chats = []
  transcripts = []
  onTranscribe = async () => {}
  chatChunks = [{ choices: [{ delta: { content: "It is sunny." } }] }]
  globalThis.fetch = mock(async (input: any, init?: any) => {
    const url = String(input)
    init?.signal?.throwIfAborted()
    if (url.includes("/chat/completions")) {
      chats.push(JSON.parse(init.body))
      return new Response(chatChunks.map((c) => `data: ${JSON.stringify(c)}\n\n`).join("") + "data: [DONE]\n\n")
    }
    if (url.includes("transcribe")) {
      const text = transcripts.shift() ?? "What is the weather today?"
      await onTranscribe()
      return Response.json({ text })
    }
    if (url.includes("synthesize")) return new Response(new Uint8Array(pcm16ToWav(Buffer.alloc(480))))
    return Response.json({ ok: true })
  }) as any
})

afterEach(() => { globalThis.fetch = originalFetch })

function startSession() {
  const session = createUltronSession({ engine: "ultron", sessionId: "voice_u1", userId: "u1", localEngines: { onSessionEnd: () => {} } } as any)
  const errors: Error[] = []
  const replies: string[] = []
  session.onError = (err) => { errors.push(err) }
  session.onResponse = (text) => { replies.push(text) }
  return { session, errors, replies }
}

/** Half a second of loud audio. */
function loudAudio() {
  const pcm = Buffer.alloc(24000)
  for (let i = 0; i < pcm.length; i += 2) pcm.writeInt16LE(i % 4 ? 8000 : -8000, i)
  return pcm.toString("base64")
}

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms))

/** Speak, then wait out the end-of-speech silence. */
async function runTurn() {
  const { session, errors, replies } = startSession()
  session.sendAudio(loudAudio())
  await wait(900)
  session.destroy()
  expect(errors).toEqual([])
  return replies[0]
}

describe("ultron turns", () => {
  test("releasing the microphone answers at once, without waiting for silence", async () => {
    const { session, errors, replies } = startSession()
    session.sendAudio(loudAudio())
    session.finishInput!()
    await wait(100)
    expect(replies).toEqual(["It is sunny."])
    session.finishInput!()
    await wait(100)
    expect(replies).toHaveLength(1)
    expect(errors).toEqual([])
    session.destroy()
  })

  test("speech finished while the previous words are transcribed is answered too", async () => {
    transcripts = ["What is the weather today?", "And what about tomorrow?"]
    const waiting: Array<() => void> = []
    onTranscribe = () => new Promise<void>((resolve) => { waiting.push(resolve) })
    const { session, errors, replies } = startSession()
    session.sendAudio(loudAudio())
    session.finishInput!()
    session.sendAudio(loudAudio())
    session.finishInput!()
    waiting.forEach((resolve) => resolve())
    await wait(100)
    expect(replies).toHaveLength(2)
    expect(chats[1].messages.at(-1).content).toBe("And what about tomorrow?")
    expect(errors).toEqual([])
    session.destroy()
  })

  test("still hears the user after an interruption", async () => {
    const { session, errors, replies } = startSession()
    session.sendAudio(loudAudio())
    session.finishInput!()
    await wait(100)
    session.stop()
    session.sendAudio(loudAudio())
    session.finishInput!()
    await wait(100)
    expect(errors).toEqual([])
    expect(replies).toHaveLength(2)
    session.destroy()
  })

  test("does nothing more once disconnected", async () => {
    let transcribed: () => void = () => {}
    onTranscribe = () => new Promise<void>((resolve) => { transcribed = resolve })
    const { session, errors, replies } = startSession()
    session.sendAudio(loudAudio())
    session.finishInput!()
    session.destroy()
    transcribed()
    await wait(50)
    expect(chats).toEqual([])
    expect(replies).toEqual([])
    expect(errors).toEqual([])
  })
})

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
