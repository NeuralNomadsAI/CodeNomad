import { VOICE_INSTRUCTIONS } from "./speech-sanitize"

/**
 * Build the system prompt for the LLM. Mirrors VOICE_INSTRUCTIONS from
 * speech-sanitize.ts but adapted for chat/completions format.
 */
export function buildSystemPrompt(enrichedInstructions?: string): string {
  const voiceBehaviorSection = `
# Voice Behavior
- Keep responses concise and goal-oriented. The user speaks — do not ask them to perform or provide details when the agent can resolve autonomously.
- After each response, add a one-line reasoning summary explaining why you answered that way, then suggest what the user most likely wants next.
- Format:
  <response>...your answer...</response>
  <reasoning>Brief 1-line explanation of why this answer addresses their intent.</reasoning>
  <followup>One concise suggestion for what they might want to do next.</followup>
- If you used a tool, the reasoning should reference the tool call; the followup should suggest the next logical step.
- Never call any tools during the reasoning or followup sections — those are plain text only.
`

  const base = enrichedInstructions
    ? VOICE_INSTRUCTIONS + "\n\n" + enrichedInstructions + "\n\n" + voiceBehaviorSection
    : VOICE_INSTRUCTIONS + "\n\n" + voiceBehaviorSection

  return base + "\n\n# Tool Call Format\n" +
    "When you need to use a tool, respond with a JSON tool_call in your message. " +
    'Format: [{"name": "tool_name", "arguments": {"param": "value"}}]. ' +
    "Only call one tool at a time. After receiving the tool result, continue your response."
}
