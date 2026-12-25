import { getTokidappDb } from "./db"

export async function findOrchestratorBySessionId(sessionId: string) {
  const db = getTokidappDb()
  return db.selectFrom('TokiDAPPOrchestratorSession')
    .where('sessionId', '=', sessionId)
    .orderBy('createdAt', 'desc')
    .selectAll()
    .executeTakeFirst()
}

export async function findOrchestratorsBySessionId(sessionId: string) {
  const db = getTokidappDb()
  return db.selectFrom('TokiDAPPOrchestratorSession')
    .where('sessionId', '=', sessionId)
    .orderBy('createdAt', 'desc')
    .selectAll()
    .execute()
}

export async function findOrchestratorById(id: string) {
  const db = getTokidappDb()
  const session = await db.selectFrom('TokiDAPPOrchestratorSession')
    .where('id', '=', id)
    .selectAll()
    .executeTakeFirst()
  if (!session) return null

  const [nodes, approvals, events, publishments] = await Promise.all([
    db.selectFrom('TokiDAPPOrchestratorNode')
      .where('orchestratorId', '=', id)
      .selectAll()
      .execute(),
    db.selectFrom('TokiDAPPApprovalRequest')
      .where('orchestratorId', '=', id)
      .selectAll()
      .execute(),
    db.selectFrom('TokiDAPPEventLog')
      .where('orchestratorId', '=', id)
      .selectAll()
      .execute(),
    db.selectFrom('TokiDAPPPublishment')
      .where('orchestratorId', '=', id)
      .selectAll()
      .execute(),
  ])

  return { ...session, nodes, approvals, events, publishments }
}

export async function createOrchestratorSession(data: {
  id: string
  sessionId: string
  status?: string
  lifecyclePhase?: string
  voiceMode?: boolean
  greetingPlayed?: boolean
  metadata?: unknown
}): Promise<void> {
  const db = getTokidappDb()
  await db.insertInto('TokiDAPPOrchestratorSession')
    .values({
      id: data.id,
      sessionId: data.sessionId,
      status: data.status ?? 'active',
      lifecyclePhase: data.lifecyclePhase ?? null,
      voiceMode: data.voiceMode ?? true,
      greetingPlayed: data.greetingPlayed ?? false,
      currentDagId: null,
      metadata: data.metadata ? JSON.stringify(data.metadata) : null,
      createdAt: new Date(),
      updatedAt: new Date(),
    })
    .execute()
}

export async function updateOrchestratorSession(id: string, data: {
  status?: string
  lifecyclePhase?: string
  currentDagId?: string
  greetingPlayed?: boolean
}): Promise<void> {
  const db = getTokidappDb()
  await db.updateTable('TokiDAPPOrchestratorSession')
    .set({ ...data, updatedAt: new Date() })
    .where('id', '=', id)
    .execute()
}

// ─── Tasks ───────────────────────────────────────────────────

export async function findTasksBySession(sessionId: string) {
  const db = getTokidappDb()
  return db.selectFrom('TokiDAPPTask')
    .where('sessionId', '=', sessionId)
    .orderBy('createdAt', 'desc')
    .selectAll()
    .execute()
}

export async function findTaskById(id: string) {
  const db = getTokidappDb()
  return db.selectFrom('TokiDAPPTask')
    .where('id', '=', id)
    .selectAll()
    .executeTakeFirst()
}

export async function createTask(data: {
  id: string
  sessionId: string
  userId: string
  title: string
  description?: string
  agentType?: string
  status?: string
  priority?: number
  assignedToUserId?: string
  scheduledFor?: Date | null
}): Promise<void> {
  const db = getTokidappDb()
  await db.insertInto('TokiDAPPTask')
    .values({
      id: data.id,
      sessionId: data.sessionId,
      userId: data.userId,
      title: data.title,
      description: data.description ?? null,
      agentType: data.agentType ?? 'OPENCODE',
      status: data.status ?? 'PENDING',
      priority: data.priority ?? 0,
      assignedToUserId: data.assignedToUserId ?? null,
      scheduledFor: data.scheduledFor ?? null,
      createdAt: new Date(),
      updatedAt: new Date(),
    })
    .execute()
}

export async function updateTask(id: string, data: {
  title?: string
  status?: string
  assignedToUserId?: string | null
  completedAt?: Date | null
}): Promise<void> {
  const db = getTokidappDb()
  await db.updateTable('TokiDAPPTask')
    .set({ ...data, updatedAt: new Date() })
    .where('id', '=', id)
    .execute()
}

// ─── Approvals ───────────────────────────────────────────────

export async function findApprovalsByOrchestrator(orchestratorId: string) {
  const db = getTokidappDb()
  return db.selectFrom('TokiDAPPApprovalRequest')
    .where('orchestratorId', '=', orchestratorId)
    .orderBy('createdAt', 'desc')
    .selectAll()
    .execute()
}

export async function findApprovalById(id: string) {
  const db = getTokidappDb()
  return db.selectFrom('TokiDAPPApprovalRequest')
    .where('id', '=', id)
    .selectAll()
    .executeTakeFirst()
}

// ─── What chat users who are not owners may see and decide ───

export async function isOwnSession(sessionId: string, userId: string): Promise<boolean> {
  const session = await getTokidappDb().selectFrom('TokiDAPPSession')
    .where('id', '=', sessionId)
    .select('userId')
    .executeTakeFirst()
  return session?.userId === userId
}

/** A workflow belongs to whoever owns the chat session it runs in. */
export async function isOwnWorkflow(orchestratorId: string, userId: string): Promise<boolean> {
  const workflow = await getTokidappDb().selectFrom('TokiDAPPOrchestratorSession')
    .where('id', '=', orchestratorId)
    .select('sessionId')
    .executeTakeFirst()
  return workflow !== undefined && isOwnSession(workflow.sessionId, userId)
}

/** They may see an approval assigned to them, and all of those in their own workflow. */
export async function mayViewApproval(id: string, userId: string): Promise<boolean> {
  const approval = await findApprovalById(id)
  if (!approval) return false
  return approval.assignedToUserId === userId || isOwnWorkflow(approval.orchestratorId, userId)
}

/** They may decide an approval assigned to them, or to nobody in their own workflow. */
export async function mayAnswerApproval(id: string, userId: string): Promise<boolean> {
  const approval = await findApprovalById(id)
  if (!approval) return false
  return approval.assignedToUserId ? approval.assignedToUserId === userId : isOwnWorkflow(approval.orchestratorId, userId)
}

export async function createApproval(data: {
  id: string
  orchestratorId: string
  title: string
  description?: string
  status?: string
  priority?: number
  assignedToUserId?: string
  nodeId?: string
}): Promise<void> {
  const db = getTokidappDb()
  await db.insertInto('TokiDAPPApprovalRequest')
    .values({
      id: data.id,
      orchestratorId: data.orchestratorId,
      nodeId: data.nodeId ?? null,
      title: data.title,
      description: data.description ?? null,
      status: data.status ?? 'PENDING',
      priority: data.priority ?? 0,
      assignedToUserId: data.assignedToUserId ?? null,
      createdAt: new Date(),
      updatedAt: new Date(),
    })
    .execute()
}

export async function updateApproval(id: string, data: {
  status?: string
  decision?: string
  comment?: string
  decidedByUserId?: string
  decidedAt?: Date
}): Promise<void> {
  const db = getTokidappDb()
  await db.updateTable('TokiDAPPApprovalRequest')
    .set({ ...data, updatedAt: new Date() })
    .where('id', '=', id)
    .execute()
}

// ─── Events ──────────────────────────────────────────────────

export async function findEventsByOrchestrator(orchestratorId: string) {
  const db = getTokidappDb()
  return db.selectFrom('TokiDAPPEventLog')
    .where('orchestratorId', '=', orchestratorId)
    .orderBy('createdAt', 'desc')
    .selectAll()
    .execute()
}

export async function createEvent(data: {
  id: string
  orchestratorId?: string
  nodeId?: string
  eventType: string
  severity?: string
  title: string
  description?: string
  metadata?: unknown
  correlationId?: string
  source?: string
}): Promise<void> {
  const db = getTokidappDb()
  await db.insertInto('TokiDAPPEventLog')
    .values({
      id: data.id,
      orchestratorId: data.orchestratorId ?? null,
      nodeId: data.nodeId ?? null,
      eventType: data.eventType,
      severity: data.severity ?? 'INFO',
      title: data.title,
      description: data.description ?? null,
      metadata: data.metadata ? JSON.stringify(data.metadata) : null,
      correlationId: data.correlationId ?? null,
      source: data.source ?? 'codenomad',
      createdAt: new Date(),
    })
    .execute()
}

// ─── Deployments ─────────────────────────────────────────────
