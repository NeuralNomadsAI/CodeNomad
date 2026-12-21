import { describe, expect, it } from "bun:test"
import { ULTRON_SPEECH_DEFAULTS, resolveUltronVoice } from "../ultron-defaults"

describe("ultron speech defaults", () => {
  it("keeps valid Kokoro voices", () => {
    expect(resolveUltronVoice("af_heart")).toBe("af_heart")
    expect(resolveUltronVoice(" bm_lewis ")).toBe("bm_lewis")
  })

  it("replaces voices from other providers", () => {
    for (const foreign of ["news", "marin", "concierge", "aura-asteria-en", "", undefined]) {
      expect(resolveUltronVoice(foreign)).toBe(ULTRON_SPEECH_DEFAULTS.ttsVoice)
    }
  })

  it("targets the Ultron sidecar with WAV output", () => {
    expect(ULTRON_SPEECH_DEFAULTS.baseUrl).toBe("http://127.0.0.1:9978")
    expect(ULTRON_SPEECH_DEFAULTS.ttsFormat).toBe("wav")
  })
})
