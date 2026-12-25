/**
 * Shared destructive-tool policy for every voice entry point.
 *
 * @module voice-tool-guard
 */
import { askUserConfirm } from "./interactive-tools"

/** DAG / voice tools that mutate repo, chain, or deployments without an approval UI. */
const DESTRUCTIVE_VOICE_TOOLS: ReadonlySet<string> = new Set([
  "commit_push",
  "git_commit_push",
  "trigger_deploy",
  "rollback_deploy",
  "deploy_contract",
  "verify_contract",
  "generate_feature",
  "spawn_agent",
  "write_to_wiki",
])

export const VOICE_ALLOW_DESTRUCTIVE = process.env.VOICE_ALLOW_DESTRUCTIVE?.trim() === "true"

export function isDestructiveVoiceTool(toolName: string | undefined | null): boolean {
  if (VOICE_ALLOW_DESTRUCTIVE) return false
  if (!toolName) return false
  return DESTRUCTIVE_VOICE_TOOLS.has(toolName.trim())
}

export function destructiveVoiceRefusal(toolName: string): string {
  return (
    `Refused destructive tool "${toolName}" on the voice path. ` +
    `Approve from the Orchestration tab, or set VOICE_ALLOW_DESTRUCTIVE=true to opt in.`
  )
}

/**
 * Ask the client to confirm a destructive action and wait for the answer.
 * No answer counts as a no. VOICE_ALLOW_DESTRUCTIVE=true skips the question.
 */
export async function approveDestructive(
  toolName: string,
  question: string,
  send: (message: string) => void,
): Promise<boolean> {
  if (!isDestructiveVoiceTool(toolName)) return true
  const { choice } = await askUserConfirm({ question, context: "approve" }, send)
  return choice === "yes"
}
