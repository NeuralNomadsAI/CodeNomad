import type { IncomingMessage } from "node:http"
import type { AuthManager } from "../../auth/manager"
import { isOwnerIdentity } from "../../auth/owner-allowlist"
import type { StarGuardJwtHandler } from "../../auth/starguard-jwt"

export type VoiceIdentity = { userId: string; via: "jwt" | "cookie" }

export type VoiceAuthResult =
  | { ok: true; identity: VoiceIdentity }
  | { ok: false; status: 401 | 403 }

/**
 * Browsers attach cookies to cross-site WebSocket upgrades, so a cookie-authenticated upgrade must come
 * from our own origin. Non-browser clients send no Origin and are allowed (they cannot ride a victim's cookie).
 */
export function isSameOriginUpgrade(headers: IncomingMessage["headers"]): boolean {
  const origin = headers.origin
  if (!origin) return true
  const host = headers["x-forwarded-host"] ?? headers.host
  const hostValue = (Array.isArray(host) ? host[0] : host)?.split(",")[0]?.trim().toLowerCase()
  if (!hostValue) return false
  try {
    return new URL(origin).host.toLowerCase() === hostValue
  } catch {
    return false
  }
}

/** Stable, id-safe key for a cookie session (its username is an email, wallet or local username). */
export function cookieVoiceUserId(username: string): string {
  return `cookie_${username.trim().toLowerCase().replace(/[^a-z0-9@._-]/g, "_")}`
}

/**
 * Authenticate a voice WebSocket upgrade: StarGuard JWT (`?token=`) first, then the CodeNomad session cookie,
 * so voice works for any logged-in tab and not only the one the SSO redirect landed in.
 */
export async function authenticateVoiceUpgrade(
  request: Pick<IncomingMessage, "headers">,
  token: string,
  deps: { starGuardJwtHandler?: StarGuardJwtHandler; authManager?: Pick<AuthManager, "getSessionFromHeaders"> },
): Promise<VoiceAuthResult> {
  let rejection: 401 | 403 = 401

  if (token && deps.starGuardJwtHandler) {
    const payload = await deps.starGuardJwtHandler.verify(token).catch(() => null)
    if (payload) {
      if (isOwnerIdentity(payload)) return { ok: true, identity: { userId: payload.userId, via: "jwt" } }
      rejection = 403
    }
  }

  if (deps.authManager && isSameOriginUpgrade(request.headers)) {
    const session = deps.authManager.getSessionFromHeaders(request.headers)
    if (session) return { ok: true, identity: { userId: cookieVoiceUserId(session.username), via: "cookie" } }
  }

  return { ok: false, status: rejection }
}
