/**
 * Shared destructive-tool policy for every voice entry point.
 *
 * @module voice-tool-guard
 */
import { isOwnerSession } from "../../../server/ws-socket-registry"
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

/** Not destructive enough to ask first, but still not for ordinary chat users. */
const OWNER_TOOLS: ReadonlySet<string> = new Set([
  "read_file",
  "investigate_codebase",
  "capture_git_diff",
  // The owner's notes: the Obsidian vault and the wiki inside it
  "search_obsidian_vault",
  "read_obsidian_note",
  "search_wiki",
  "read_wiki_page",
  "get_entity_connections",
  "lint_wiki",
  "wiki_health",
  "suggest_repairs",
  "compile_wiki",
  "session_summary",
  // Task lists show everyone's tasks
  "list_tasks",
  "check_task_status",
  // StarGuard is not told who is asking, so it would assign anyone's task
  "assign_task",
  // Built from chats, so it may hold other people's conversations. query_knowledge_base, the architecture entities, stays open
  "query_chat_knowledge_base",
  // Commands that occupy the server; the audits also open any address it can reach, the contrast check any file
  "run_tests",
  "run_lint",
  "run_typecheck",
  "run_type_check",
  "build_project",
  "run_a11y_audit",
  "check_a11y",
  "check_color_contrast",
  "security_scan",
  // Agents act on these tasks with their own tools
  "nomadworks_invoke",
  "create_task",
  "delegate_to_agent",
  "git_branch",
  "solidity_cli",
  "bridge_validator",
  "sidecar_manager",
  "codenomad_manager",
])

export const OWNER_ONLY_MESSAGE = "Only the owner of this CodeNomad can do that."

/** Whether `toolName` is limited to owners. VOICE_ALLOW_DESTRUCTIVE does not lift this. */
export function requiresOwner(toolName: string): boolean {
  const name = toolName.trim()
  // MCP servers are the owner's, run with the owner's credentials and can do anything
  return name.startsWith("mcp_") || DESTRUCTIVE_VOICE_TOOLS.has(name) || OWNER_TOOLS.has(name)
}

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

/** Why a voice session may not run `toolName`, or null if it may. */
export function voiceToolRefusal(toolName: string, sessionId: string | undefined): string | null {
  if (requiresOwner(toolName) && !isOwnerSession(sessionId)) return OWNER_ONLY_MESSAGE
  return isDestructiveVoiceTool(toolName) ? destructiveVoiceRefusal(toolName) : null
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
