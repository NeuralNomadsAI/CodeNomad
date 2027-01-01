// An OpenCode plugin that offers a viewport, for ../panels.ps1: each frame is a picture of 64 x 32 in another colour.
import { deflateSync } from "node:zlib"

const crcs = Array.from({ length: 256 }, (_, n) => { for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1; return n >>> 0 })
const chunk = (type, data) => {
  const body = Buffer.concat([Buffer.from(type), data])
  let crc = 0xffffffff
  for (const byte of body) crc = crcs[(crc ^ byte) & 255] ^ (crc >>> 8)
  const out = Buffer.alloc(body.length + 8)
  out.writeUInt32BE(data.length, 0); body.copy(out, 4); out.writeUInt32BE((crc ^ 0xffffffff) >>> 0, body.length + 4)
  return out
}
export const png = (width, height, [r, g, b]) => {
  const head = Buffer.alloc(13)
  head.writeUInt32BE(width, 0); head.writeUInt32BE(height, 4); head.set([8, 2], 8)
  const row = Buffer.concat([Buffer.from([0]), ...Array(width).fill(Buffer.from([r, g, b]))])
  return Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", head),
    chunk("IDAT", deflateSync(Buffer.concat(Array(height).fill(row)))), chunk("IEND", Buffer.alloc(0))])
}

const colours = [[220, 60, 60], [60, 180, 90], [70, 110, 230]]
let seq = 0
const any = { type: "object" }
const method = { input: any, output: any }
export default { id: "neuralnomads.trial", async setup(ctx) {
  const registration = await ctx.rpc.register(
    { id: "neuralnomads.trial", events: {}, methods: { viewportState: method, viewportFrame: method, viewportInput: method, panelAction: method } },
    {
      viewportState: async () => ({ status: "ok", frame_seq: seq }),
      viewportFrame: async () => ({ status: "ok", width: 64, height: 32, frame_seq: ++seq, mime: "image/png", data_base64: png(64, 32, colours[seq % 3]).toString("base64") }),
      viewportInput: async () => ({ status: "ok" }),
      panelAction: async (input) => ({ echo: input }),
    })
  return () => registration.dispose?.()
} }
