import { Schema } from "effect"
import { contractSchema, strRange } from "../../schema-contract"
import { sendDirectPublish, sendDirectRead, type DirectPublishCommand, type DirectReadCommand } from "../automation-plugin"
import definition from "./tool.json"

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
    // Shared with the server, which gives the same tool without the plugin.
    name: definition.name,
    description: definition.description,
    input: { ...definition.inputSchema, type: "object" as const },
    options: { namespace: "codenomad", codemode: true },
    execute: (input: unknown, tool: { sessionID: string; signal: AbortSignal }) =>
      executeDirectTool(tool.sessionID, input, tool.signal, bridge),
  }
}
