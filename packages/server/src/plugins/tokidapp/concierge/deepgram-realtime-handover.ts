import { isOwnerSession } from "../../../server/ws-socket-registry"
import { OWNER_ONLY_MESSAGE } from "./voice-tool-guard"
import { bridge } from "../../../server/routes/nomadworks-bridge"
import type { DeepgramSession } from "./deepgram-realtime-state"

/** Patterns that indicate the user wants to hand off to another agent. */
const HANDOVER_PATTERNS = [
  /hand\s+(?:over|off|to)\s+(?:the\s+)?(.+?)(?:\s+agent)?$/i,
  /(?:transfer|delegate)\s+(?:to|the)\s+(.+?)(?:\s+agent)?$/i,
  /(?:speak|talk)\s+with\s+(?:the\s+)?(.+?)(?:\s+agent)?$/i,
  /(?:connect|route)\s+(?:me\s+)?(?:to\s+)?(?:the\s+)?(.+?)(?:\s+agent)?$/i,
]

interface HandoverDetection {
  isHandover: boolean
  targetAgent?: string
  originalText: string
}

export function detectHandover(text: string): HandoverDetection {
  const trimmed = text.trim()
  for (const pattern of HANDOVER_PATTERNS) {
    const match = trimmed.match(pattern)
    if (match?.[1]) {
      return {
        isHandover: true,
        targetAgent: match[1].trim(),
        originalText: trimmed,
      }
    }
  }
  return { isHandover: false, originalText: trimmed }
}

/**
 * Handle agent handover request. Creates a NomadWorks task and preserves
 * conversation context for the target agent.
 */
export async function handleHandover(
  session: DeepgramSession,
  targetAgent: string,
): Promise<string> {
  // Same rule as delegate_to_agent: a handover creates an agent task
  if (!isOwnerSession(session.sessionId)) return OWNER_ONLY_MESSAGE

  console.log("[deepgram-realtime] Handing over to agent:", targetAgent)

  // Build context from conversation
  const conversationSummary = session.conversation
    .filter((m) => m.role !== "system")
    .map((m) => `${m.role}: ${m.content}`)
    .join("\n")
    .slice(-2000)

  // Create NomadWorks task for the handover
  try {
    const result = await bridge.createTaskFile({
      intent: `Voice handover from Deepgram session ${session.sessionId} to ${targetAgent}`,
      agentType: targetAgent.toLowerCase().replace(/\s+/g, "_"),
      context: {
        conversationHistory: conversationSummary,
        source: "deepgram-voice-handover",
        sessionId: session.sessionId,
      },
      complexity: "standard",
      sessionId: session.sessionId,
    })

    return `I've handed this conversation over to the ${targetAgent}. ` +
      `They have the full conversation context. ` +
      `Task ${result.taskId} has been created. ` +
      `Is there anything else you'd like me to help with while they work?`
  } catch (err) {
    console.error("[deepgram-realtime] Handover failed:", err)
    return `I tried to hand over to the ${targetAgent}, but encountered an issue. ` +
      `Let me continue helping you directly. What do you need?`
  }
}
