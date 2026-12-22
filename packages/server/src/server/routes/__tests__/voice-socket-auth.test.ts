import { describe, expect, it } from "bun:test"
import { authenticateVoiceUpgrade, cookieVoiceUserId, isSameOriginUpgrade } from "../voice-socket-auth"

const session = { username: "Owner@Example.com", sessionId: "s1" }
const authManager = {
  getSessionFromHeaders: (h: { cookie?: string | string[] }) => (h.cookie === "ok" ? session : null),
}
const jwt = (payload: unknown) => ({ verify: async () => payload }) as any

describe("isSameOriginUpgrade", () => {
  it("allows no Origin and matching host, rejects foreign origin", () => {
    expect(isSameOriginUpgrade({ host: "a.com" })).toBe(true)
    expect(isSameOriginUpgrade({ host: "a.com", origin: "https://a.com" })).toBe(true)
    expect(isSameOriginUpgrade({ host: "a.com", origin: "https://evil.com" })).toBe(false)
    expect(isSameOriginUpgrade({ origin: "https://a.com" })).toBe(false)
  })
})

describe("authenticateVoiceUpgrade", () => {
  it("accepts the session cookie without a JWT", async () => {
    const r = await authenticateVoiceUpgrade({ headers: { host: "a.com", cookie: "ok" } }, "", { authManager })
    expect(r).toEqual({ ok: true, identity: { userId: cookieVoiceUserId("Owner@Example.com"), via: "cookie" } })
  })

  it("refuses a cookie from a foreign origin", async () => {
    const r = await authenticateVoiceUpgrade(
      { headers: { host: "a.com", origin: "https://evil.com", cookie: "ok" } }, "", { authManager })
    expect(r).toEqual({ ok: false, status: 401 })
  })

  it("refuses with neither JWT nor cookie", async () => {
    const r = await authenticateVoiceUpgrade({ headers: { host: "a.com" } }, "", { authManager })
    expect(r).toEqual({ ok: false, status: 401 })
  })

  it("prefers a valid owner JWT", async () => {
    const r = await authenticateVoiceUpgrade({ headers: { host: "a.com" } }, "t",
      { starGuardJwtHandler: jwt({ userId: "u1" }), authManager })
    expect(r).toEqual({ ok: true, identity: { userId: "u1", via: "jwt" } })
  })

  it("falls back to the cookie when the JWT is invalid", async () => {
    const r = await authenticateVoiceUpgrade({ headers: { host: "a.com", cookie: "ok" } }, "bad",
      { starGuardJwtHandler: jwt(null), authManager })
    expect(r.ok && r.identity.via).toBe("cookie")
  })
})
