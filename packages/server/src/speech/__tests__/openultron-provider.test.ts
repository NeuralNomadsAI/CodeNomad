import { describe, expect, test } from "bun:test"
import { SpeechService } from "../service"
import {
  normalizeOpenUltron,
  resolveOpenUltronBaseUrl,
  OPENULTRON_DEFAULT_BASE_URL,
} from "../providers/openultron"

const logger: any = { info() {}, warn() {}, error() {}, debug() {}, child() { return logger } }
const serviceWith = (speech: Record<string, unknown> | undefined) =>
  new SpeechService({ getOwner: () => (speech ? { speech } : {}) } as any, logger)

describe("OpenUltron speech provider (SCR-2026-12-20-001)", () => {
  test("routes to the openultron provider with truthful capabilities", () => {
    const caps = serviceWith({ provider: "openultron" }).getCapabilities()
    expect(caps.provider).toBe("openultron")
    expect(caps.available).toBe(true)
    expect(caps.configured).toBe(true)
    expect(caps.supportsStt).toBe(true)
    expect(caps.supportsTts).toBe(true)
    // AC-5 / R-2: Ultron has no streaming TTS — must be false, not faked.
    expect(caps.supportsStreamingTts).toBe(false)
    // AC-3: default base URL is the loopback Ultron server.
    expect(caps.baseUrl).toBe("http://127.0.0.1:8000")
    expect(caps.sttModel).toBe("faster-whisper")
    expect(caps.ttsModel).toBe("kokoro")
    expect(caps.ttsVoice).toBe("bm_george")
    // R-1: WAV only.
    expect(caps.ttsFormats).toEqual(["wav"])
    expect(caps.streamingTtsFormats).toEqual([])
  })

  test("AC-3: OPENULTRON_BASE_URL overrides the default base URL", () => {
    const prev = process.env.OPENULTRON_BASE_URL
    process.env.OPENULTRON_BASE_URL = "http://studio:8123/"
    try {
      expect(resolveOpenUltronBaseUrl(undefined)).toBe("http://studio:8123")
      const caps = serviceWith({ provider: "openultron" }).getCapabilities()
      expect(caps.baseUrl).toBe("http://studio:8123")
      // A saved settings baseUrl wins over the env override.
      expect(resolveOpenUltronBaseUrl({ baseUrl: "http://saved:9000" })).toBe("http://saved:9000")
    } finally {
      if (prev === undefined) delete process.env.OPENULTRON_BASE_URL
      else process.env.OPENULTRON_BASE_URL = prev
    }
  })

  test("AC-3: settings block overrides the env override", () => {
    const prev = process.env.OPENULTRON_BASE_URL
    process.env.OPENULTRON_BASE_URL = "http://env:8000"
    try {
      const caps = serviceWith({ provider: "openultron", openultron: { baseUrl: "http://settings:8000" } }).getCapabilities()
      expect(caps.baseUrl).toBe("http://settings:8000")
    } finally {
      if (prev === undefined) delete process.env.OPENULTRON_BASE_URL
      else process.env.OPENULTRON_BASE_URL = prev
    }
  })

  test("AC-7: no API key is required on loopback; OPENJARVIS_API_KEY is forwarded when set", async () => {
    const auths: Array<string | undefined> = []
    const original = globalThis.fetch
    const prevKey = process.env.OPENJARVIS_API_KEY
    globalThis.fetch = (async (_url: string, init: any) => {
      auths.push(init?.headers?.Authorization ?? init?.headers?.authorization)
      return new Response(new Uint8Array([1, 2, 3]), { status: 200, headers: { "content-type": "audio/wav" } })
    }) as any
    try {
      delete process.env.OPENJARVIS_API_KEY
      await serviceWith({ provider: "openultron" }).synthesize({ text: "Hello" })
      expect(auths[0]).toBeUndefined()

      process.env.OPENJARVIS_API_KEY = "secret-key"
      await serviceWith({ provider: "openultron" }).synthesize({ text: "Hello" })
      expect(auths[1]).toBe("Bearer secret-key")
    } finally {
      globalThis.fetch = original
      if (prevKey === undefined) delete process.env.OPENJARVIS_API_KEY
      else process.env.OPENJARVIS_API_KEY = prevKey
    }
  })

  test("AC-2: synthesize posts JSON {text, voice_id, speed?} and returns WAV", async () => {
    const calls: Array<{ url: string; body: any }> = []
    const original = globalThis.fetch
    globalThis.fetch = (async (url: string, init: any) => {
      calls.push({ url, body: JSON.parse(init.body) })
      return new Response(new Uint8Array([1, 2, 3]), { status: 200, headers: { "content-type": "audio/wav" } })
    }) as any
    try {
      const out = await serviceWith({
        provider: "openultron",
        openultron: { voiceId: "af_heart", speed: 1.2 },
      }).synthesize({ text: "Hello there" })
      expect(calls[0].url).toBe("http://127.0.0.1:8000/v1/speech/synthesize")
      expect(calls[0].body).toMatchObject({ text: "Hello there", voice_id: "af_heart", speed: 1.2 })
      expect(out.mimeType).toBe("audio/wav")
      expect(Buffer.from(out.audioBase64, "base64")).toEqual(Buffer.from([1, 2, 3]))
    } finally {
      globalThis.fetch = original
    }
  })

  test("R-1: a non-wav requested format is mapped honestly to WAV", async () => {
    const original = globalThis.fetch
    globalThis.fetch = (async () =>
      new Response(new Uint8Array([9]), { status: 200, headers: { "content-type": "audio/wav" } })) as any
    try {
      const out = await serviceWith({ provider: "openultron" }).synthesize({ text: "Hi", format: "mp3" })
      expect(out.mimeType).toBe("audio/wav")
    } finally {
      globalThis.fetch = original
    }
  })

  test("AC-2: transcribe posts multipart with the file field and maps the response", async () => {
    const calls: Array<{ url: string; form: FormData }> = []
    const original = globalThis.fetch
    globalThis.fetch = (async (url: string, init: any) => {
      calls.push({ url, form: init.body })
      return Response.json({ text: "hello world", language: "en", confidence: 0.9, duration_seconds: 2.5 })
    }) as any
    try {
      const out = await serviceWith({ provider: "openultron" }).transcribe({
        audioBase64: Buffer.from([1, 2, 3]).toString("base64"),
        mimeType: "audio/wav",
        language: "en",
      })
      expect(calls[0].url).toBe("http://127.0.0.1:8000/v1/speech/transcribe")
      const form = calls[0].form
      expect(form).toBeInstanceOf(FormData)
      expect((form.get("file") as File).name).toBe("utterance.wav")
      expect(form.get("language")).toBe("en")
      expect(out).toMatchObject({ text: "hello world", language: "en", durationMs: 2500 })
    } finally {
      globalThis.fetch = original
    }
  })

  test("AC-6: an unreachable Ultron raises a clear error, never a silent fallback", async () => {
    const original = globalThis.fetch
    globalThis.fetch = (async () => {
      throw new Error("ECONNREFUSED")
    }) as any
    try {
      await expect(serviceWith({ provider: "openultron" }).synthesize({ text: "Hi" })).rejects.toThrow(
        /unreachable/i,
      )
      await expect(
        serviceWith({ provider: "openultron" }).transcribe({
          audioBase64: Buffer.from([1]).toString("base64"),
          mimeType: "audio/wav",
        }),
      ).rejects.toThrow(/unreachable/i)
    } finally {
      globalThis.fetch = original
    }
  })

  test("a non-2xx Ultron response is reported with its status", async () => {
    const original = globalThis.fetch
    globalThis.fetch = (async () =>
      new Response("boom", { status: 500, statusText: "Server Error" })) as any
    try {
      await expect(serviceWith({ provider: "openultron" }).synthesize({ text: "Hi" })).rejects.toThrow(/500/)
    } finally {
      globalThis.fetch = original
    }
  })

  test("text beyond Ultron's 5000-char TTS limit is refused clearly (413 path)", async () => {
    await expect(
      serviceWith({ provider: "openultron" }).synthesize({ text: "a".repeat(5001) }),
    ).rejects.toThrow(/too long to speak/)
  })

  test("AC-4: status probe reports reachability, backends and voice", async () => {
    const fakeFetch = (async (url: string) => {
      if (url.endsWith("/v1/speech/health")) return Response.json({ available: true, backend: "faster-whisper" })
      if (url.endsWith("/v1/speech/tts/health")) {
        return Response.json({ available: true, backend: "kokoro", voice_id: "bm_george", speed: 1.0 })
      }
      return new Response("", { status: 404 })
    }) as any
    const status = await serviceWith({ provider: "openultron" }).openultronStatus(fakeFetch)
    expect(status).toMatchObject({
      baseUrl: "http://127.0.0.1:8000",
      reachable: true,
      sttAvailable: true,
      ttsAvailable: true,
      sttBackend: "faster-whisper",
      ttsBackend: "kokoro",
      voiceId: "bm_george",
      speed: 1.0,
    })
    expect(status.error).toBeUndefined()
  })

  test("AC-4/AC-6: status probe reports an unreachable Ultron clearly", async () => {
    const down = await serviceWith({ provider: "openultron" }).openultronStatus((async () => {
      throw new Error("ECONNREFUSED")
    }) as any)
    expect(down.reachable).toBe(false)
    expect(down.error).toContain("unreachable")
  })

  test("normalizeOpenUltron treats nullish fields as not set", () => {
    expect(normalizeOpenUltron({ baseUrl: null, voiceId: null, speed: null, sttLanguage: null })).toEqual({
      baseUrl: undefined,
      voiceId: undefined,
      speed: undefined,
      sttLanguage: undefined,
    })
    expect(normalizeOpenUltron(undefined)).toEqual({
      baseUrl: undefined,
      voiceId: undefined,
      speed: undefined,
      sttLanguage: undefined,
    })
  })

  test("normalizeOpenUltron clamps an out-of-range speed to not set", () => {
    expect(normalizeOpenUltron({ speed: 99 }).speed).toBeUndefined()
    expect(normalizeOpenUltron({ speed: 0.1 }).speed).toBeUndefined()
    expect(normalizeOpenUltron({ speed: 1.5 }).speed).toBe(1.5)
  })

  test("OPENULTRON_DEFAULT_BASE_URL is the loopback Ultron server", () => {
    expect(OPENULTRON_DEFAULT_BASE_URL).toBe("http://127.0.0.1:8000")
  })
})