/** The roles TokiDAPPMessage rows use. Queries search for these exact labels. */
const ROLES: Record<string, string> = {
  USER: "USER",
  ASSISTANT: "ASSISTANT",
  SYSTEM: "SYSTEM",
  TOOL: "TOOL_RESULT",
  TOOL_CALL: "TOOL_CALL",
  TOOL_RESULT: "TOOL_RESULT",
}

/** The stored label for a role as clients and models write it, e.g. "user". */
export function mapRole(role: string): string {
  return ROLES[role.toUpperCase()] ?? "SYSTEM"
}
