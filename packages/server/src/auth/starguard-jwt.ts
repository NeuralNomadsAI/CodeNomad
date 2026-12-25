import { jwtVerify, type JWTPayload } from "jose"
import type { FastifyRequest } from "fastify"
import type { Logger } from "../logger"

export interface StarGuardPayload extends JWTPayload {
  userId: string
  walletAddress: string
  role: string
  email?: string
}

/** The StarGuard token a request carries, in the Authorization header or the query. */
export function readStarGuardToken(request: FastifyRequest): string | null {
  const header = request.headers.authorization
  const token = header?.startsWith("Bearer ") ? header.slice("Bearer ".length).trim() : ""
  if (token) return token
  const query = request.query as { token?: string; starguard_token?: string } | undefined
  return query?.starguard_token?.trim() || query?.token?.trim() || null
}

export class StarGuardJwtHandler {
  private readonly secret: Uint8Array | null

  constructor(authSecret: string | undefined, private readonly logger: Logger) {
    if (authSecret) {
      this.secret = new TextEncoder().encode(authSecret)
    } else {
      this.secret = null
    }
  }

  isEnabled(): boolean {
    return this.secret !== null
  }

  async verify(token: string): Promise<StarGuardPayload | null> {
    if (!this.secret) return null
    try {
      const { payload } = await jwtVerify(token, this.secret)
      return payload as StarGuardPayload
    } catch {
      return null
    }
  }
}
