import type {
  ModelRef,
  SessionMessageNative,
  SessionStructuredError,
  SessionMessageInfo,
} from "@opencode/client"

import type { PermissionRequest } from "./permission"
import type { ToolState } from "./tool-state"

interface PartBase {
  id?: string
  sessionID?: string
  messageID?: string
  synthetic?: boolean
  [key: string]: unknown
}

interface TextMessagePart extends PartBase { type: "text"; text: string }
interface SystemMessagePart extends PartBase { type: "system"; text: string; description?: string }
interface ReasoningMessagePart extends PartBase { type: "reasoning"; text: string }
interface FileMessagePart extends PartBase { type: "file"; filename?: string }
interface SkillMessagePart extends PartBase { type: "skill"; skillId: string; name: string }
interface ToolMessagePart extends PartBase { type: "tool"; tool: string; state?: ToolState }
/** A command the user ran through composer shell mode, stored natively as a shell message. */
interface ShellMessagePart extends PartBase {
  type: "shell"
  command: string
  status: "running" | "exited" | "timeout" | "killed"
  exit?: number
  output?: string
  time?: { created: number; completed?: number }
}
interface CompactionMessagePart extends PartBase {
  type: "compaction"
  model?: ModelRef
  native?: SessionMessageNative
}
export type NormalizedMessagePart =
  | TextMessagePart
  | SystemMessagePart
  | ReasoningMessagePart
  | FileMessagePart
  | SkillMessagePart
  | ToolMessagePart
  | ShellMessagePart
  | CompactionMessagePart

export interface MermaidCodeBlock {
  token: string
  code: string
  complete: boolean
}

export interface RenderCache {
  /** Source the HTML was rendered from, for caches that compare it (Markdown keys on its version instead). */
  text?: string
  html: string
  theme?: string
  mode?: string
  wrap?: boolean
  mermaid?: MermaidCodeBlock[]
}

export interface PendingPermissionState {
  permission: PermissionRequest
  active: boolean
}

// Client-specific extensions on the normalized part union.
export type ClientPart = NormalizedMessagePart & {
  sessionID?: string
  messageID?: string
  synthetic?: boolean
  renderCache?: RenderCache
  pendingPermission?: PendingPermissionState
}

export interface Message {
  id: string
  sessionId: string
  type: "user" | "assistant"
  parts: ClientPart[]
  timestamp: number
  status: "sending" | "sent" | "streaming" | "complete" | "error"
  version: number
}

export interface TextPart {
  id?: string
  type: "text"
  text: string
  version?: number
  synthetic?: boolean
  renderCache?: RenderCache
}

export interface MessageInfo {
  nativeType?: SessionMessageInfo["type"]
  id: string
  sessionID: string
  role: "user" | "assistant"
  time: {
    created: number
    streamed?: number
    completed?: number
  }
  mode?: string
  agent?: string
  providerID?: string
  modelID?: string
  variant?: string
  cost?: number
  tokens?: {
    input?: number
    output?: number
    reasoning?: number
    cache?: { read?: number; write?: number }
  }
  error?: (SessionStructuredError & {
    name?: string
    data?: { message?: string }
  }) | null
  summary?: boolean
  text?: string
}

export function isHiddenSyntheticTextPart(part: ClientPart): boolean {
  return Boolean(part && part.type === "text" && part.synthetic)
}

export function partHasRenderableText(part: ClientPart): boolean {
  if (!part || typeof part !== "object") {
    return false
  }

  if (isHiddenSyntheticTextPart(part)) {
    return false
  }

  if (part.type === "text" && part.text.trim().length > 0) {
    return true
  }

  if (part.type === "file" && part.filename) {
    return true
  }
  if (part.type === "skill" && part.name) return true

  if (part.type === "tool") {
    return true // Tool parts are always renderable
  }

  if (part.type === "reasoning" && part.text.trim().length > 0) {
    return true
  }

  return false
}
