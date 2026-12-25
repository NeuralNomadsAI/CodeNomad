/** Who may open the TokiDAPP socket: only holders of a signed StarGuard token. */
import { afterEach, describe, expect, test } from "bun:test"
import Fastify, { type FastifyInstance } from "fastify"
import { SignJWT } from "jose"
import WebSocket from "ws"
import { StarGuardJwtHandler } from "../../auth/starguard-jwt"
import { registerTokidappWebSocket } from "../routes/tokidapp-ws"
import { getTokidappSocket, isOwnerSession, tokidappSessionId } from "../ws-socket-registry"

const SECRET = "test-secret-1234567890-test-secret-1234567890"
const handler = (secret?: string) => new StarGuardJwtHandler(secret, {} as never)
const sign = (claims: Record<string, unknown>, secret = SECRET, expires: string | number = "1h") =>
  new SignJWT(claims).setProtectedHeader({ alg: "HS256" }).setExpirationTime(expires).sign(new TextEncoder().encode(secret))

let app: FastifyInstance | undefined
afterEach(async () => { await app?.close(); app = undefined })

/** Resolves to "open" or the HTTP status the upgrade was refused with. */
async function connect(token: string | null, jwt?: StarGuardJwtHandler, whenOpen?: () => void) {
  app = Fastify()
  registerTokidappWebSocket(app, jwt)
  await app.listen({ port: 0, host: "127.0.0.1" })
  const { port } = app.server.address() as { port: number }
  const query = token === null ? "" : `?token=${encodeURIComponent(token)}`
  const ws = new WebSocket(`ws://127.0.0.1:${port}/api/tokidapp/ws${query}`)
  const result = await new Promise<string>((resolve) => {
    ws.on("open", () => { whenOpen?.(); resolve("open") })
    ws.on("error", (err) => resolve(/401/.test(err.message) ? "401" : err.message))
  })
  ws.terminate()
  return result
}

describe("tokidapp socket authentication", () => {
  test("a signed token connects as the user it names", async () => {
    let registered = false
    const token = await sign({ userId: "u-signed" })
    expect(await connect(token, handler(SECRET), () => { registered = !!getTokidappSocket(tokidappSessionId("u-signed")) })).toBe("open")
    expect(registered).toBe(true)
  })

  test("only allowlisted emails connect as owner", async () => {
    const before = process.env.CODENOMAD_OWNER_EMAILS
    process.env.CODENOMAD_OWNER_EMAILS = "owner@example.com"
    try {
      for (const [email, expected] of [["owner@example.com", true], ["guest@example.com", false], [undefined, false]] as const) {
        let owner: boolean | undefined
        const token = await sign({ userId: "u-owner", email })
        await connect(token, handler(SECRET), () => { owner = isOwnerSession(tokidappSessionId("u-owner")) })
        expect(owner).toBe(expected)
        await app?.close()
      }
    } finally {
      if (before === undefined) delete process.env.CODENOMAD_OWNER_EMAILS
      else process.env.CODENOMAD_OWNER_EMAILS = before
    }
  })

  test("bare user ids and missing tokens are refused", async () => {
    expect(await connect("some-user-id", handler(SECRET))).toBe("401")
    await app?.close()
    expect(await connect(null, handler(SECRET))).toBe("401")
  })

  test("forged, expired and nameless tokens are refused", async () => {
    const tokens = [
      await sign({ userId: "u" }, "another-secret-1234567890-another-secret"),
      await sign({ userId: "u" }, SECRET, Math.floor(Date.now() / 1000) - 60),
      await sign({ role: "admin" }),
    ]
    for (const token of tokens) {
      expect(await connect(token, handler(SECRET))).toBe("401")
      await app?.close()
    }
  })

  test("nobody connects when no secret is configured", async () => {
    const token = await sign({ userId: "u" })
    expect(await connect(token, handler())).toBe("401")
    await app?.close()
    expect(await connect(token)).toBe("401")
  })
})
