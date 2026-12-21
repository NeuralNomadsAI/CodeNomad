import { describe, expect, it } from "bun:test"
import { parseWavPcm16, pcm16ToWav } from "../ultron-client"

describe("ultron-client wav helpers", () => {
  it("round-trips mono PCM16 through a WAV header", () => {
    const pcm = Buffer.allocUnsafe(8)
    pcm.writeInt16LE(1000, 0)
    pcm.writeInt16LE(-2000, 2)
    pcm.writeInt16LE(3000, 4)
    pcm.writeInt16LE(-4000, 6)
    const wav = pcm16ToWav(pcm, 24000)
    const parsed = parseWavPcm16(wav)
    expect(parsed.sampleRate).toBe(24000)
    expect(parsed.samples.length).toBe(4)
    expect(parsed.samples[0]).toBe(1000)
    expect(parsed.samples[3]).toBe(-4000)
  })
})