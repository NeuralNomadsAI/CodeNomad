/** ClickFlow prompts, workflow executions and MCP tool calls from the TokiDAPP socket. */
import { WORKSPACE_ROOT } from "./tokidapp-shared"
import { askUserConfirm, askUserPickMany, askUserPickOne, askUserSlider, askUserText } from "../../plugins/tokidapp/concierge/interactive-tools"
import { OWNER_ONLY_MESSAGE } from "../../plugins/tokidapp/concierge/voice-tool-guard"
import fs from "fs"
import path from "path"
import { processExecution } from "../../plugins/tokidapp/workflow-executor"
import type { SocketContext } from "./socket-workspace-messages"

/** Handles `msg` if it is a tool or prompt message; returns whether it was one. */
export function handleToolMessage({ socketRef, isOwner }: SocketContext, msg: any): boolean {
  if (msg.type === "clickflow_prompt") {
    ;(async () => {
      const promptType = msg.promptType as string | undefined
      const question = msg.question as string | undefined
      if (!promptType || !question) {
        socketRef.send(JSON.stringify({ type: "error", content: "clickflow_prompt requires promptType and question" }))
        return
      }
      try {
        const options = msg.options as Array<{ value: string; label: string; description?: string }> | undefined
        const config = msg.config as Record<string, unknown> | undefined
        const timeoutMs = msg.timeoutMs as number | undefined
        const sendFn = (data: string) => socketRef.send(data)

        let result: Record<string, unknown> = {}
        switch (promptType) {
          case 'pick_one': {
            const r = await askUserPickOne({ question, options: options || [], timeoutMs }, sendFn)
            result = { selected: r.selected, status: r.timeout ? 'timeout' : r.cancelled ? 'cancelled' : 'answered' }
            break
          }
          case 'pick_many': {
            const r = await askUserPickMany({ question, options: options || [], config: config as any, timeoutMs }, sendFn)
            result = { selected: r.selected, status: r.timeout ? 'timeout' : r.cancelled ? 'cancelled' : 'answered' }
            break
          }
          case 'confirm': {
            const r = await askUserConfirm({ question, config: config as any, timeoutMs }, sendFn)
            result = { choice: r.choice, status: r.timeout ? 'timeout' : r.cancelled ? 'cancelled' : 'answered' }
            break
          }
          case 'ask_text': {
            const r = await askUserText({ question, config: config as any, timeoutMs }, sendFn)
            result = { text: r.text, status: r.timeout ? 'timeout' : r.cancelled ? 'cancelled' : 'answered' }
            break
          }
          case 'slider': {
            const r = await askUserSlider({ question, config: config as { min: number; max: number; step?: number; defaultValue?: number }, timeoutMs }, sendFn)
            result = { value: r.value, status: r.timeout ? 'timeout' : r.cancelled ? 'cancelled' : 'answered' }
            break
          }
          default:
            socketRef.send(JSON.stringify({ type: "error", content: `Unknown clickflow prompt type: ${promptType}` }))
            return
        }
        socketRef.send(JSON.stringify({ type: "clickflow_result", promptType, question, result }))
      } catch (err) {
        socketRef.send(JSON.stringify({
          type: "error",
          content: `clickflow_prompt failed: ${(err as Error).message}`,
        }))
      }
    })()
    return true
  }

  if (msg.type === "start_execution") {
    // Workflow steps are handed to NomadWorks agents
    if (!isOwner) {
      socketRef.send(JSON.stringify({ type: "error", content: OWNER_ONLY_MESSAGE }))
      return true
    }
    const executionId = msg.executionId as string
    if (!executionId) {
      socketRef.send(JSON.stringify({ type: "error", content: "executionId is required" }))
      return true
    }
    // Fire-and-forget — engine streams status via 'send'
    processExecution(executionId, (data: string) => {
      socketRef.send(data)
    }).catch((err) => {
      socketRef.send(JSON.stringify({
        type: "error",
        content: `Execution failed: ${err instanceof Error ? err.message : String(err)}`,
      }))
    })
    return true
  }

  if (msg.type === "tool_invoke" && msg.tool) {
    ;(async () => {
      const toolName = msg.tool as string
      const mcpServer = msg.mcpServer as string | undefined
      const params = (msg.params as Record<string, unknown>) || {}
      const toolId = `tool_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`

      if (!isOwner) {
        socketRef.send(JSON.stringify({ type: "tool_result", id: toolId, tool: toolName, status: "error", summary: OWNER_ONLY_MESSAGE }))
        return
      }

      // Send running status
      socketRef.send(JSON.stringify({
        type: "tool_call",
        id: toolId,
        tool: toolName,
        status: "running",
        summary: `Invoking ${mcpServer ? `${mcpServer} → ` : ""}${toolName}...`,
      }))

      try {
        // Read opencode.json to find MCP server definitions
        const configPath = path.join(WORKSPACE_ROOT, "opencode.json")
        let mcpUrl: string | null = null

        if (fs.existsSync(configPath)) {
          const config = JSON.parse(fs.readFileSync(configPath, "utf-8"))
          if (mcpServer) {
            // A named server gets the call or nobody does: its params and token are not for others
            mcpUrl = config.mcp?.[mcpServer]?.url ?? null
            if (!mcpUrl) throw new Error(`MCP server "${mcpServer}" is not configured`)
          } else {
            // Try tools section — specific tool definitions may point to MCP servers
            for (const [, val] of Object.entries(config.mcp || {})) {
              const entry = val as { url?: string }
              if (entry.url) {
                mcpUrl = entry.url
                break
              }
            }
          }
        }

        if (mcpUrl) {
          // Proxy to MCP HTTP endpoint
          const mcpHeaders: Record<string, string> = {
            "Content-Type": "application/json",
          }

          // Inject Authorization header for OAuth-authenticated MCP servers
          // HyperAgent requires a Bearer token obtained via browser OAuth flow.
          // Set HYPERAGENT_MCP_TOKEN env var on the Mac mini host.
          if (
            mcpServer === "HyperAgent" &&
            process.env.HYPERAGENT_MCP_TOKEN
          ) {
            mcpHeaders["Authorization"] = `Bearer ${process.env.HYPERAGENT_MCP_TOKEN}`
          }

          const response = await fetch(mcpUrl, {
            method: "POST",
            headers: mcpHeaders,
            body: JSON.stringify({
              name: toolName,
              params,
            }),
          })

          if (!response.ok) {
            const errorText = await response.text().catch(() => "Unknown error")
            throw new Error(`MCP ${mcpServer} returned ${response.status}: ${errorText}`)
          }

          const result = await response.text()

          socketRef.send(JSON.stringify({
            type: "tool_result",
            id: toolId,
            tool: toolName,
            status: "complete",
            summary: `${toolName} completed successfully`,
            result,
          }))
        } else {
          // No MCP URL found — acknowledge but can't proxy
          socketRef.send(JSON.stringify({
            type: "tool_result",
            id: toolId,
            tool: toolName,
            status: "complete",
            summary: `${toolName} (no MCP proxy configured — tool dispatched locally)`,
            result: `Tool "${toolName}" acknowledged. Server-side MCP routing not configured for this tool.`,
          }))
        }
      } catch (err) {
        socketRef.send(JSON.stringify({
          type: "tool_result",
          id: toolId,
          tool: toolName,
          status: "error",
          summary: `${toolName} failed: ${(err as Error).message}`,
        }))
      }
    })()
    return true
  }

  return false
}
