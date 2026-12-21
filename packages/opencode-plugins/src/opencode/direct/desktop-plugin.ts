import { Schema } from "effect"
import { contractSchema, strRange } from "../../schema-contract"
import { sendDirectPublish, sendDirectRead, type DirectPublishCommand, type DirectReadCommand } from "../automation-plugin"

const SESSION_ID_RE = /^[A-Za-z0-9][A-Za-z0-9_-]{0,199}$/
const threadId = Schema.String.check(Schema.isPattern(/^dth_[A-Za-z0-9_-]{1,60}$/))
const missionId = Schema.String.check(Schema.isPattern(/^msn_[A-Za-z0-9_-]{1,124}$/))
const clientIdToken = Schema.String.check(Schema.isPattern(/^[A-Za-z0-9_.:-]{1,128}$/))
const choiceIdToken = Schema.String.check(Schema.isPattern(/^[A-Za-z0-9_.:-]{1,64}$/))

const choiceSchema = Schema.Struct({
  id: choiceIdToken,
  label: strRange(1, 120),
})

const sourceRefSchema = Schema.Struct({
  kind: strRange(1, 128),
  id: strRange(1, 128),
  version: Schema.optional(strRange(1, 128)),
})

const inputSchema = contractSchema(Schema.Union([
  Schema.Struct({
    action: Schema.Literal("publish"),
    text: strRange(1, 4000),
    kind: Schema.optional(Schema.Literals(["info", "update", "question", "decision"])),
    threadId: Schema.optional(threadId),
    title: Schema.optional(strRange(1, 120)),
    label: Schema.optional(strRange(1, 64)),
    missionId: Schema.optional(missionId),
    choices: Schema.optional(Schema.Array(choiceSchema)),
    sourceRef: Schema.optional(sourceRefSchema),
    clientMessageId: Schema.optional(clientIdToken),
  }),
  Schema.Struct({
    action: Schema.Literal("read"),
    threadId: Schema.optional(threadId),
  }),
]))

export interface DirectToolBridge {
  publish: (sessionID: string, command: DirectPublishCommand, signal?: AbortSignal) => Promise<unknown>
  read: (sessionID: string, command?: DirectReadCommand, signal?: AbortSignal) => Promise<unknown>
}

const defaultBridge: DirectToolBridge = {
  publish: sendDirectPublish,
  read: sendDirectRead,
}

async function executeDirectTool(
  sessionID: string,
  input: unknown,
  signal: AbortSignal,
  bridge: DirectToolBridge,
) {
  signal.throwIfAborted()
  const parsed = inputSchema.safeParse(input)
  if (!parsed.success) {
    throw new Error("Invalid direct message input. Use action 'publish' with text (and optional kind/title/label/choices/sourceRef/clientMessageId) or action 'read' (with optional threadId).")
  }
  const data = parsed.data
  if (data.action === "publish" && data.choices && data.choices.length > 8) {
    throw new Error("Invalid direct message input: at most 8 choices are allowed.")
  }
  if (!SESSION_ID_RE.test(sessionID)) {
    throw new Error("Direct channel requires a valid OpenCode session identity.")
  }
  try {
    if (data.action === "read") {
      const result = await bridge.read(sessionID, data.threadId ? { threadId: data.threadId } : undefined, signal)
      return { content: JSON.stringify(result) }
    }
    const { action: _action, ...command } = data
    const result = await bridge.publish(sessionID, command, signal)
    return { content: JSON.stringify(result) }
  } catch (error) {
    if (signal.aborted) throw error
    const message = error instanceof Error ? error.message : "Direct channel is unavailable"
    throw new Error(`Direct channel unavailable: ${message}. Continuing without CodeNomad direct channel does not block session or Mission execution.`)
  }
}

export function createDirectToolDefinition(bridge: DirectToolBridge = defaultBridge) {
  return {
    name: "direct",
    description: "Publish short human-facing updates, questions, or decision prompts to your CodeNomad Direct thread (`Fil direct`) or read replies in threads bound to this session. Threads are bound server-side to this session's canonical identity, never by display label. Direct replies are conversational only and never replace native permissions, forms, or Wayfinder human gates.",
    input: {
      type: "object" as const,
      properties: {
        action: { type: "string", enum: ["publish", "read"] },
        text: { type: "string", description: "publish: concise human-facing message (1-4000 chars)" },
        kind: { type: "string", enum: ["info", "update", "question", "decision"], description: "publish: message kind (default: update)" },
        threadId: { type: "string", description: "optional existing dth_* thread ID owned by this session" },
        title: { type: "string", description: "publish: display title for the thread (max 120 chars)" },
        label: { type: "string", description: "publish: optional short display label (max 64 chars)" },
        missionId: { type: "string", description: "publish: optional msn_* mission link metadata" },
        choices: {
          type: "array",
          description: "publish: optional quick-reply choices (max 8)",
          items: {
            type: "object",
            properties: {
              id: { type: "string" },
              label: { type: "string" },
            },
            required: ["id", "label"],
            additionalProperties: false,
          },
        },
        sourceRef: {
          type: "object",
          description: "publish: optional typed reference to a source request/deliverable and version",
          properties: {
            kind: { type: "string" },
            id: { type: "string" },
            version: { type: "string" },
          },
          required: ["kind", "id"],
          additionalProperties: false,
        },
        clientMessageId: { type: "string", description: "publish: optional idempotency key for safe retries" },
      },
      required: ["action"],
      additionalProperties: false,
    },
    options: { namespace: "codenomad", codemode: true },
    execute: (input: unknown, tool: { sessionID: string; signal: AbortSignal }) =>
      executeDirectTool(tool.sessionID, input, tool.signal, bridge),
  }
}
