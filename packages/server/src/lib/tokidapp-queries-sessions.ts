import { mapRole } from "./message-role"
import { getTokidappDb } from "./db"

// ─── Sessions ────────────────────────────────────────────────

export interface SessionRow {
  id: string
  createdAt: Date
  updatedAt: Date
  userId: string
  title: string | null
  status: string | null
  messageCount?: number
}

export async function findSessionsByUser(userId: string): Promise<SessionRow[]> {
  const db = getTokidappDb()
  const sessions = await db.selectFrom('TokiDAPPSession')
    .where('userId', '=', userId)
    .orderBy('createdAt', 'desc')
    .selectAll()
    .execute()

  // Get message counts
  const sessionIds = sessions.map(s => s.id)
  if (sessionIds.length === 0) return sessions

  const counts = await db.selectFrom('TokiDAPPMessage')
    .select(['sessionId', db.fn.countAll<number>().as('count')])
    .where('sessionId', 'in', sessionIds)
    .groupBy('sessionId')
    .execute()

  const countMap = new Map(counts.map(c => [c.sessionId, c.count]))
  return sessions.map(s => ({
    ...s,
    messageCount: countMap.get(s.id) ?? 0,
  }))
}

export async function findSessionById(id: string): Promise<SessionRow | null> {
  const db = getTokidappDb()
  const session = await db.selectFrom('TokiDAPPSession')
    .where('id', '=', id)
    .selectAll()
    .executeTakeFirst()
  if (!session) return null

  const count = await db.selectFrom('TokiDAPPMessage')
    .where('sessionId', '=', id)
    .select(db.fn.countAll<number>().as('count'))
    .executeTakeFirst()

  return { ...session, messageCount: count?.count ?? 0 }
}

/** Generate a cuid-like id (c + base36 timestamp + random suffix). */
function generateCuid(): string {
  const ts = Date.now().toString(36)
  const rand = Math.random().toString(36).substring(2, 10)
  return `c${ts}${rand}`
}

export async function createSession(data: {
  id: string
  userId: string
  title?: string
  status?: string
}): Promise<void> {
  const db = getTokidappDb()
  await db.insertInto('TokiDAPPSession')
    .values({
      id: data.id,
      userId: data.userId,
      title: data.title ?? null,
      status: data.status ?? null,
      createdAt: new Date(),
      updatedAt: new Date(),
    })
    .execute()
}

/**
 * Create a session row with an auto-generated id. Mirrors the sidecar's
 * `routes/session.ts` behavior: ensures the User row exists, then inserts.
 */
export async function createSessionAutoId(userId: string): Promise<string> {
  const db = getTokidappDb()
  const id = generateCuid()
  await db.insertInto('TokiDAPPSession')
    .values({
      id,
      userId,
      status: 'ACTIVE',
      createdAt: new Date(),
      updatedAt: new Date(),
    })
    .execute()
  return id
}

/**
 * Ensure a User row exists before creating a session (FK safety net).
 * Mirrors scripts/tokidapp-server/routes/session.ts → ensureUserExists().
 * Handles cross-environment JWTs whose userId may not exist locally.
 */
export async function ensureUserExists(
  userId: string,
  walletAddress?: string | null,
  role?: string | null,
  email?: string | null,
): Promise<void> {
  if (!userId) return
  const db = getTokidappDb()
  const walletAddr = (walletAddress || '').toLowerCase()

  try {
    const existing = await db.selectFrom('User').select('id').where('id', '=', userId).executeTakeFirst()
    if (existing) return
  } catch {
    return
  }

  if (walletAddr) {
    try {
      const byWallet = await db.selectFrom('User').select('id').where('walletAddress', '=', walletAddr).executeTakeFirst()
      if (byWallet && byWallet.id !== userId) {
        console.warn(`[tokidapp-queries] User exists under different id; JWT userId=%s != %s`, userId, byWallet.id)
        return
      }
    } catch {
      // non-fatal
    }
  }

  try {
    await db.insertInto('User')
      .values({
        id: userId,
        walletAddress: walletAddr || null,
        role: role || null,
        email: email || null,
        isActive: true,
        createdAt: new Date(),
        updatedAt: new Date(),
        lastLoginAt: new Date(),
      })
      .onConflict((oc) => oc.column('id').doUpdateSet({
        lastLoginAt: new Date(),
      }))
      .execute()
  } catch (err: any) {
    if (err?.code === '23505' && err?.constraint?.toLowerCase().includes('walletaddress')) {
      console.warn(`[tokidapp-queries] walletAddress unique collision; userId=%s wallet=%s`, userId, walletAddr)
    } else {
      console.warn('[tokidapp-queries] User upsert failed (non-critical):', err?.message || String(err))
    }
  }
}

export async function updateSession(id: string, data: {
  title?: string
  status?: string
}): Promise<void> {
  const db = getTokidappDb()
  await db.updateTable('TokiDAPPSession')
    .set({ ...data, updatedAt: new Date() })
    .where('id', '=', id)
    .execute()
}

// ─── Messages ────────────────────────────────────────────────

export interface MessageRow {
  id: string
  createdAt: Date
  sessionId: string
  role: string
  content: string
  contentType: string
  toolCallId: string | null
  toolName: string | null
  toolStatus: string | null
  tokenCount: number | null
  audioRecordingId: string | null
  metadata: unknown | null
}

export async function findMessagesBySession(sessionId: string): Promise<MessageRow[]> {
  const db = getTokidappDb()
  return db.selectFrom('TokiDAPPMessage')
    .where('sessionId', '=', sessionId)
    .orderBy('createdAt', 'asc')
    .selectAll()
    .execute()
}

export async function createMessage(data: {
  id: string
  sessionId: string
  role: string
  content: string
  contentType?: string
}): Promise<void> {
  const db = getTokidappDb()
  await db.insertInto('TokiDAPPMessage')
    .values({
      id: data.id,
      sessionId: data.sessionId,
      role: mapRole(data.role),
      content: data.content,
      contentType: data.contentType ?? 'text',
      createdAt: new Date(),
    })
    .execute()
}

export async function createMessages(data: Array<{
  id: string
  sessionId: string
  role: string
  content: string
  contentType?: string
}>): Promise<void> {
  if (data.length === 0) return
  const db = getTokidappDb()
  const now = new Date()
  await db.insertInto('TokiDAPPMessage')
    .values(data.map(d => ({
      id: d.id,
      sessionId: d.sessionId,
      role: mapRole(d.role),
      content: d.content,
      contentType: d.contentType ?? 'text',
      createdAt: now,
    })))
    .execute()
}

// ─── Session title auto-set ──────────────────────────────────
/**
 * Auto-set session title from first user message.
 * Mirrors scripts/tokidapp-server/routes/messages.ts → POST.
 */
export async function setSessionTitleFromFirstMessage(sessionId: string): Promise<void> {
  const db = getTokidappDb()
  try {
    const session = await db.selectFrom('TokiDAPPSession')
      .select(['id', 'title'])
      .where('id', '=', sessionId)
      .executeTakeFirst()
    if (session && !session.title) {
      const firstUserMsg = await db.selectFrom('TokiDAPPMessage')
        .select('content')
        .where('sessionId', '=', sessionId)
        .where('role', '=', 'USER')
        .orderBy('createdAt', 'asc')
        .limit(1)
        .executeTakeFirst()
      if (firstUserMsg) {
        const title = firstUserMsg.content.slice(0, 120).replace(/\n/g, ' ')
        await db.updateTable('TokiDAPPSession')
          .set({ title, updatedAt: new Date() })
          .where('id', '=', sessionId)
          .execute()
      }
    }
  } catch {
    // non-critical
  }
}

// ─── Messages with pagination ────────────────────────────────
export async function findMessagesBySessionPaginated(
  sessionId: string,
  limit = 500,
  offset = 0,
): Promise<{ messages: MessageRow[]; total: number }> {
  const db = getTokidappDb()
  const [messages, totalRow] = await Promise.all([
    db.selectFrom('TokiDAPPMessage')
      .where('sessionId', '=', sessionId)
      .orderBy('createdAt', 'asc')
      .limit(limit)
      .offset(offset)
      .selectAll()
      .execute(),
    db.selectFrom('TokiDAPPMessage')
      .select(db.fn.countAll<number>().as('count'))
      .where('sessionId', '=', sessionId)
      .executeTakeFirst(),
  ])
  return { messages, total: totalRow?.count ?? 0 }
}

// ─── Session delete (cascade) ────────────────────────────────
export async function deleteSession(id: string): Promise<boolean> {
  const db = getTokidappDb()
  try {
    await db.deleteFrom('TokiDAPPSession')
      .where('id', '=', id)
      .execute()
    return true
  } catch {
    return false
  }
}

// ─── Session finalize ────────────────────────────────────────
/**
 * Finalize a session: set endedAt and status=ENDED.
 * Returns the transcript text for blob upload.
 */
export async function finalizeSession(id: string): Promise<{ transcript: string; endedAt: Date } | null> {
  const db = getTokidappDb()
  const session = await db.selectFrom('TokiDAPPSession')
    .where('id', '=', id)
    .selectAll()
    .executeTakeFirst()
  if (!session) return null

  // Build transcript from messages
  const messages = await db.selectFrom('TokiDAPPMessage')
    .select(['role', 'content'])
    .where('sessionId', '=', id)
    .orderBy('createdAt', 'asc')
    .execute()

  const transcript = messages
    .filter(m => m.content?.trim())
    .filter(m => {
      const r = m.role.toUpperCase()
      return r === 'USER' || r === 'ASSISTANT'
    })
    .map(m => {
      const label = m.role.toUpperCase() === 'USER' ? 'User' : 'Assistant'
      return `${label}: ${m.content.trim()}`
    })
    .join('\n\n')

  const endedAt = new Date()
  await db.updateTable('TokiDAPPSession')
    .set({ status: 'ARCHIVED', endedAt, updatedAt: endedAt })
    .where('id', '=', id)
    .execute()

  return { transcript, endedAt }
}

// ─── Purge empty sessions ───────────────────────────────────
export async function purgeEmptySessions(userId: string, ids?: string[]): Promise<string[]> {
  const db = getTokidappDb()
  const where: Record<string, unknown> = { userId, status: 'ACTIVE' }
  if (ids && ids.length > 0) {
    where.id = { in: ids }
  }
  // Use raw query for complex filtering
  const sessions = await db.selectFrom('TokiDAPPSession')
    .select('id')
    .where('userId', '=', userId)
    .where('status', '=', 'ACTIVE')
    .execute()

  const emptied: string[] = []
  for (const s of sessions) {
    const msgCount = await db.selectFrom('TokiDAPPMessage')
      .select(db.fn.countAll<number>().as('count'))
      .where('sessionId', '=', s.id)
      .executeTakeFirst()
    const recCount = await db.selectFrom('TokiDAPPAudioRecording')
      .select(db.fn.countAll<number>().as('count'))
      .where('sessionId', '=', s.id)
      .executeTakeFirst()
    if ((msgCount?.count ?? 0) === 0 && (recCount?.count ?? 0) === 0) {
      await db.deleteFrom('TokiDAPPSession').where('id', '=', s.id).execute()
      emptied.push(s.id)
    }
  }
  return emptied
}

// ─── Recordings ──────────────────────────────────────────────
