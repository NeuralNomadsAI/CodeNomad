import type { FastifyInstance } from "fastify"
import type { StarGuardJwtHandler } from "../../auth/starguard-jwt"
import { isOwnerIdentity } from "../../auth/owner-allowlist"
import { attachTokidappSocket } from "./tokidapp-socket"
import { tokidappWss } from "./tokidapp-shared"

export function registerTokidappWebSocket(
  app: FastifyInstance,
  starGuardJwtHandler?: StarGuardJwtHandler,
) {
  app.server.on("upgrade", (request, socket, head) => {
    const rawUrl = request.url ?? "/"
    let parsed: URL
    try {
      parsed = new URL(rawUrl, "http://localhost")
    } catch {
      return
    }

    if (!parsed.pathname.startsWith("/api/tokidapp/ws")) return

    const refuse = (reason: string) => {
      console.log(`[tokidapp-ws] upgrade refused: ${reason}`)
      socket.write("HTTP/1.1 401 Unauthorized\r\n\r\n")
      socket.destroy()
    }

    // Only a signed StarGuard JWT proves who the user is. Without a configured secret nobody can connect.
    if (!starGuardJwtHandler?.isEnabled()) return refuse("StarGuard JWTs are not enabled")

    starGuardJwtHandler.verify(parsed.searchParams.get("token") || "").then((payload) => {
      if (!payload?.userId) return refuse("missing, invalid or expired token")
      tokidappWss.handleUpgrade(request, socket, head, (ws) => {
        attachTokidappSocket(ws, payload.userId, isOwnerIdentity(payload))
      })
    }).catch((err) => refuse(err?.message || String(err)))
  })
}
