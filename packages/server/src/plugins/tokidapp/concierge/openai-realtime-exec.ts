import type { DAGDefinition, ExecutionCallbacks } from "../orchestrator/types"
import { isDestructiveVoiceNode, sessions } from "./openai-realtime-state"
import { apiPost } from "../orchestrator/starguard-client"
import { assignTask, captureGitDiff, checkA11yScan, checkColorContrast, checkDeployStatus, compileToWiki, generateFeature, generateFile, generateMermaidDiagram, getEntityConnections, getSepoliaDeployments, getWikiHealth, gitBranchAction, gitCommitPush, gitStatus, googleSearch, investigateCodebase, lintWiki, listTasks, queryChatKnowledgeBase, queryKnowledgeBase, readFileContent, readObsidianNote, readWikiPage, rollbackDeploy, runA11yAudit, runLint, runTests, runTypeCheck, scheduleTask, searchObsidianVault, searchWiki, spawnAgent, suggestRepairLinks, triggerVercelDeploy, updateWikiFromSession, visionAnalyze, writeWiki } from "./codebase-tools"
import { bridge } from "../../../server/routes/nomadworks-bridge"
import { buildLifecycleDAG, executeDAG } from "../orchestrator/dag-engine"
import { callMcpToolDispatch, isMcpToolName } from "./mcp-tools-helper"
import { checkAgentReputation } from "./reputation-checker"
import { checkTaskStatus, createLinearChain, createTask, delegateToAgent, findRepoRoot, requestApproval, voiceAskUserConfirm, voiceAskUserPickOne } from "./voice-orchestrator-tools"
import { formatParseSummary, parseInput, resolveActions } from "./commands-router"
import { getTokidappSocket, getUserIdFromSessionId, tokidappSessionId } from "../../../server/ws-socket-registry"
import { voiceToolRefusal } from "./voice-tool-guard"
import { relayTaskEvent } from "./openai-realtime-relay"

/** Shared by OpenAI Realtime and Ornith engines — keep signatures identical. */
export async function executeTool(
  name: string,
  argsStr: string,
  config: {
    workspaceRoot: string
    starguardBase: string
    sessionId?: string  // e.g. "voice_<userId>" — used for progress callbacks
    sendFn?: (msg: string) => void  // For ClickFlow tools that need to send WS messages to client
  },
): Promise<string> {
  const refusal = voiceToolRefusal(name, config.sessionId)
  if (refusal) {
    console.warn(`[openai-realtime-exec] ${name}: ${refusal}`)
    return refusal
  }
  try {
    switch (name) {
      case "investigate_codebase": {
        const { query } = JSON.parse(argsStr)
        return await investigateCodebase(query, config.workspaceRoot)
      }

      case "query_knowledge_base": {
        const { query = "", domain, category } = JSON.parse(argsStr)
        return await queryKnowledgeBase(query, domain, category)
      }

      case "query_chat_knowledge_base": {
        const { query = "", collection, topK } = JSON.parse(argsStr)
        return await queryChatKnowledgeBase(query, collection, topK)
      }

      case "get_sepolia_deployments": {
        return await getSepoliaDeployments()
      }

      case "run_tests": {
        return await runTests(config.workspaceRoot)
      }

      case "git_status": {
        return await gitStatus(config.workspaceRoot)
      }

      case "get_project_state": {
        const { scope = "full", detail = "summary" } = JSON.parse(argsStr)
        const baseUrl = config.starguardBase || "https://tokenizin.com"
        const isLocal = baseUrl.includes("localhost") || baseUrl.includes("127.0.0.1")
        const apiBase = isLocal ? "http://localhost:3000" : baseUrl
        try {
          const res = await fetch(`${apiBase}/api/project-state?scope=${scope}&detail=${detail}`, {
            signal: AbortSignal.timeout(8000),
          })
          if (!res.ok) {
            // Fallback: read project state directly from filesystem
            const { execSync } = await import("child_process")
            const cwd = config.workspaceRoot
            const branch = execSync("git branch --show-current", { cwd, encoding: "utf-8" }).trim()
            const lastCommit = execSync('git log -1 --format="%h %s"', { cwd, encoding: "utf-8" }).trim()
            return `Project state (filesystem fallback):\nBranch: ${branch}\nLast commit: ${lastCommit}\nNote: API at ${apiBase} returned ${res.status}.`
          }
          const data = await res.json()
          // Format for the assistant
          const parts: string[] = []
          if (data.git) parts.push(`Git: ${data.git.branch} — ${data.git.status} | Last: ${data.git.lastCommit}`)
          if (data.tasks) parts.push(`Tasks: ${data.tasks.active} active, ${data.tasks.done} done, ${data.tasks.blocked} blocked`)
          if (data.architecture) parts.push(`Architecture: ${data.architecture.entities} entities, ${data.architecture.health}`)
          if (data.deployments) parts.push(`Deploy: ${data.deployments.environment} (${data.deployments.status})`)
          if (data.docs) parts.push(`Docs: ${data.docs.scrCount} SCRs, vault ${data.docs.vaultHealth}`)
          return parts.join("\n") || "Project state retrieved (empty)."
        } catch (err) {
          // Final fallback: read from filesystem
          try {
            const { execSync } = await import("child_process")
            const cwd = config.workspaceRoot
            const branch = execSync("git branch --show-current", { cwd, encoding: "utf-8" }).trim()
            const lastCommit = execSync('git log -1 --format="%h %s"', { cwd, encoding: "utf-8" }).trim()
            return `Project state (fallback):\nBranch: ${branch}\nLast commit: ${lastCommit}`
          } catch {
            return `Unable to retrieve project state: ${(err as Error).message}`
          }
        }
      }

      case "generate_feature": {
        const { prompt } = JSON.parse(argsStr)
        return await generateFeature(prompt, config.workspaceRoot)
      }

      case "git_commit_push": {
        const { commitMsg } = JSON.parse(argsStr)
        return await gitCommitPush(commitMsg, config.workspaceRoot, config.starguardBase)
      }

      case "trigger_deploy": {
        return await triggerVercelDeploy(config.workspaceRoot)
      }

      case "create_ui": {
        const { title, layout, components } = JSON.parse(argsStr)
        // Build the BuilderOutput JSON that the frontend will render
        const builderOutput = {
          layout: layout || "pageShell",
          components: components || [],
        }
        // Return the BuilderOutput as a JSON string that will be wrapped in uiResource
        return JSON.stringify({
          type: "builder",
          title: title || "Generated UI",
          content: builderOutput,
        })
      }

      case "check_deploy_status": {
        return await checkDeployStatus(config.workspaceRoot)
      }

      case "spawn_agent": {
        const { prompt, context: parentContext } = JSON.parse(argsStr)
        const enrichedPrompt = parentContext
          ? `Parent context (discoveries so far):\n${parentContext}\n\nTask:\n${prompt}`
          : prompt
        return await spawnAgent(enrichedPrompt, config.starguardBase, config.workspaceRoot)
      }

      case "schedule_task": {
        const { prompt } = JSON.parse(argsStr)
        return await scheduleTask(prompt, config.starguardBase)
      }

      case "list_tasks": {
        const { filter } = JSON.parse(argsStr)
        return await listTasks(filter || "", config.starguardBase)
      }

      case "assign_task": {
        const { prompt } = JSON.parse(argsStr)
        return await assignTask(prompt, config.starguardBase)
      }

      case "check_agent_reputation": {
        const { agent_id } = JSON.parse(argsStr)
        return await checkAgentReputation(agent_id)
      }

      case "rollback_deploy": {
        return await rollbackDeploy()
      }

      case "capture_git_diff": {
        return await captureGitDiff(config.workspaceRoot)
      }

      case "run_a11y_audit": {
        const { url } = JSON.parse(argsStr)
        return await runA11yAudit(url, config.workspaceRoot)
      }

      case "check_a11y": {
        const { url } = JSON.parse(argsStr)
        return await checkA11yScan(url, config.workspaceRoot)
      }

      case "check_color_contrast": {
        const { filePath } = JSON.parse(argsStr)
        return await checkColorContrast(filePath, config.workspaceRoot)
      }

      case "read_file": {
        const { filePath } = JSON.parse(argsStr)
        return await readFileContent(filePath, config.workspaceRoot)
      }

      case "vision_analyze": {
        const { imageUrl, prompt } = JSON.parse(argsStr)
        return await visionAnalyze(imageUrl, prompt)
      }

      case "generate_diagram": {
        const { description, diagramType } = JSON.parse(argsStr)
        return await generateMermaidDiagram(description, diagramType)
      }

      case "generate_file": {
        const { type, content, fileName, title } = JSON.parse(argsStr)
        const fileResult = await generateFile({ type, content, fileName, title })
        // Return structured JSON so the tool result handler can extract
        // file metadata and send a dedicated tool_result WS message with
        // generatedFiles for DownloadableAttachment rendering.
        return JSON.stringify({
          type: "generate_file_result",
          url: fileResult.url,
          fileName: fileResult.fileName,
          fileSize: fileResult.fileSize,
          mimeType: fileResult.mimeType,
          markdownContent: fileResult.markdownContent,
          text: `${fileResult.markdownContent}\n\n_File also available for download: ${fileResult.url}_`,
        })
      }

      case "web_search": {
        const { query, numResults, sites } = JSON.parse(argsStr)
        return await googleSearch(query, numResults ?? 5, sites)
      }

      case "parse_commands": {
        const { input } = JSON.parse(argsStr)
        const parseResult = parseInput(input)
        const actions = resolveActions(parseResult)
        return JSON.stringify({
          summary: formatParseSummary(parseResult),
          hasCommands: parseResult.hasCommands,
          tags: parseResult.tags,
          cleanText: parseResult.cleanText,
          actions: actions.map((a) => ({
            actionType: a.actionType,
            targetAgent: a.targetAgent,
            commandName: a.commandName,
            commandArgs: a.commandArgs,
            instruction: a.instruction,
            confidence: a.confidence,
            requiresConfirmation: a.requiresConfirmation,
          })),
        }, null, 2)
      }

      case "read_wiki_page": {
        const { pageName } = JSON.parse(argsStr)
        return await readWikiPage(pageName)
      }

      case "search_wiki": {
        const { query } = JSON.parse(argsStr)
        return await searchWiki(query)
      }

      case "get_entity_connections": {
        const { pageName } = JSON.parse(argsStr)
        return await getEntityConnections(pageName)
      }

      case "write_to_wiki": {
        const { pageName, content, section } = JSON.parse(argsStr)
        return await writeWiki(pageName, content, section)
      }

      case "lint_wiki": {
        return await lintWiki()
      }

      case "session_summary": {
        const { sessionId: sid } = JSON.parse(argsStr)
        const session = sessions.get(sid)
        const transcriptText = session?.transcript?.join("\n") || ""
        return await updateWikiFromSession(sid, transcriptText)
      }

      case "compile_wiki": {
        const { sourcePath, dryRun = false } = JSON.parse(argsStr)
        return await compileToWiki(sourcePath, dryRun)
      }

      case "wiki_health": {
        return await getWikiHealth()
      }

      case "suggest_repairs": {
        return await suggestRepairLinks()
      }

      case "search_obsidian_vault": {
        const { query } = JSON.parse(argsStr)
        return await searchObsidianVault(query)
      }

      case "read_obsidian_note": {
        const { notePath } = JSON.parse(argsStr)
        return await readObsidianNote(notePath)
      }

      case "run_lint": {
        return await runLint(config.workspaceRoot)
      }

      case "run_typecheck": {
        return await runTypeCheck(config.workspaceRoot)
      }

      case "git_branch": {
        const { action, branchName } = JSON.parse(argsStr)
        return await gitBranchAction(action, branchName, config.workspaceRoot)
      }

      case "orchestrate": {
        const { intent, intentType = "QUERY_INFO" } = JSON.parse(argsStr)

        // Resolve orchestrator session from config.sessionId (voice_<userId>)
        // or fall back to a generated one (no tokidapp WS progress possible).
        const orchSessionId = config.sessionId || ("voice_" + Date.now())
        const orchRes = await apiPost("/api/tokidapp/orchestrator", { sessionId: orchSessionId, voiceMode: true })
        if (!orchRes.ok) {
          return "Failed to create orchestrator session."
        }
        const orchestrator = await orchRes.json()
        const orchestratorId = orchestrator.id

        // Build DAG from intent
        const { nodes, phases } = buildLifecycleDAG(
          intentType,
          intent,
          {},
        )

        const dag: DAGDefinition = {
          id: `dag_${Date.now()}`,
          nodes,
          createdAt: new Date().toISOString(),
        }

        // If the user has a tokidapp WS socket open, stream DAG progress to it
        // so the Pipeline and Causal tabs update in real time.
        const userId = config.sessionId ? getUserIdFromSessionId(config.sessionId) : null
        const tokidappSocket = userId ? getTokidappSocket(tokidappSessionId(userId)) : undefined

        const callbacks: ExecutionCallbacks = tokidappSocket
          ? {
              onNodeStart: (node) => {
                tokidappSocket.send(JSON.stringify({
                  type: "dag_node_status",
                  nodeId: node.title,
                  nodeName: node.title,
                  status: "RUNNING",
                  progress: 0,
                }))
              },
              onNodeComplete: (node) => {
                tokidappSocket.send(JSON.stringify({
                  type: "dag_node_status",
                  nodeId: node.title,
                  nodeName: node.title,
                  status: "COMPLETED",
                  progress: 100,
                  output: node.toolOutput,
                }))
              },
              onNodeFail: (node, error) => {
                tokidappSocket.send(JSON.stringify({
                  type: "dag_node_status",
                  nodeId: node.title,
                  nodeName: node.title,
                  status: "FAILED",
                  progress: 0,
                  error,
                }))
              },
              authorizeTool: async (tool) => voiceToolRefusal(tool, config.sessionId) === null,
              onApprovalRequired: async (node, ctx) => {
                // There is no approval modal over voice, so an unattended
                // "approve everything" would let a spoken sentence push to git
                // or trigger a deploy with no human in the loop. Read-only work
                // still auto-approves; anything destructive is refused and the
                // DAG stops, which is the safe direction to fail.
                const toolName = String((node as { toolName?: string }).toolName ?? "")
                if (!isDestructiveVoiceNode(toolName)) {
                  return "approved" as const
                }

                console.warn(
                  `[realtime] refusing destructive node "${node.title}" (${toolName}) on the voice path`,
                )
                tokidappSocket.send(
                  JSON.stringify({
                    type: "dag_node_status",
                    nodeId: node.title,
                    nodeName: node.title,
                    status: "BLOCKED",
                    progress: 0,
                    error:
                      `"${node.title}" needs approval and cannot be approved by voice. ` +
                      `Approve it from the Orchestration tab, or set VOICE_ALLOW_DESTRUCTIVE=true to opt in.`,
                  }),
                )
                return "rejected" as const
              },
              onBroadcast: () => {},
              onLog: () => {},
              onCausalGraphUpdate: (cNodes, cEdges) => {
                tokidappSocket.send(JSON.stringify({
                  type: "causal_graph_update",
                  causalNodes: cNodes,
                  causalEdges: cEdges,
                }))
              },
            }
          : {
              // No tokidapp WS — fall back to refusing destructive nodes.
              // Same gate as the WS-connected path: an unattended voice session
              // must never auto-approve commit_push, trigger_deploy, etc.
              onNodeStart: () => {},
              onNodeComplete: () => {},
              onNodeFail: () => {},
              authorizeTool: async (tool: string) => voiceToolRefusal(tool, config.sessionId) === null,
              onApprovalRequired: async (node: { toolName?: string; title?: string }) => {
                const toolName = String((node as { toolName?: string }).toolName ?? "")
                if (!isDestructiveVoiceNode(toolName)) {
                  return "approved" as const
                }
                console.warn(
                  `[realtime] refusing destructive node "${node.title}" (${toolName}) on the voice fallback path (no WS)`,
                )
                return "rejected" as const
              },
              onBroadcast: () => {},
              onLog: () => {},
              onCausalGraphUpdate: () => {},
            }

        const result = await executeDAG(orchestratorId, dag, callbacks)

        // Collect DAG node outputs to feed back into Realtime conversation context
        const outputEntries = Object.entries(result.outputs || {})
          .filter(([, v]) => v && typeof v === "string" && v.length < 2000)
          .slice(0, 8)
        const outputsSummary = outputEntries.length > 0
          ? "\n\nKey outputs:\n" + outputEntries.map(([k, v]) => `[${k}]: ${v.slice(0, 300)}`).join("\n")
          : ""

        if (result.success) {
          return `Orchestration complete! ${result.completedNodes} tasks completed in ${(result.durationMs / 1000).toFixed(1)}s.${outputsSummary}`
        } else {
          return `Orchestration finished with issues: ${result.failedNodes} failed, ${result.skippedNodes} skipped. ${result.error || ""}${outputsSummary}`
        }
      }

      case "nomadworks_invoke": {
        const { intent, agentType: requestedAgent, track: requestedTrack, contextDescription = "", complexity = "standard" } = JSON.parse(argsStr)
        const workspaceRoot = config.workspaceRoot
        const sessionId = config.sessionId || `voice_${Date.now()}`

        // Gather context from what the concierge has already discussed
        const context: Record<string, unknown> = {}
        if (contextDescription) context.contextDescription = contextDescription
        context.source = "concierge"
        context.sessionId = sessionId

        const result = await bridge.createTaskFile({
          intent,
          agentType: requestedAgent,
          track: requestedTrack,
          context,
          complexity,
          sessionId,
        })
        const { agentType, track } = result

        // Fan every progress event out to two places: the UI socket (Evidence /
        // Causal tabs) and the live voice conversation. Previously only the UI
        // got them, so the concierge itself never learned the task moved.
        try {
          const userId = sessionId ? sessionId.replace(/^voice_/, "") : null
          const { getTokidappSocket, tokidappSessionId } = await import("../../../server/ws-socket-registry")
          const socket = userId ? getTokidappSocket(tokidappSessionId(userId)) : undefined

          if (socket) {
            socket.send(JSON.stringify({
              type: "nomadworks_task_status",
              taskId: result.taskId,
              status: "created",
              title: intent.slice(0, 120),
              agentType,
              track,
              complexity,
            }))
          }

          // Watch regardless of whether a UI socket exists — the voice relay is
          // reason enough, and a task with no watcher reports nothing at all.
          bridge.watchTask(result.taskId, (msg) => {
            socket?.send(msg)
            relayTaskEvent(sessionId, msg)
          })
        } catch (err) {
          // Non-critical — the task file was created regardless, but say so:
          // silence here used to hide a task that would never be monitored.
          console.warn(
            `[openai-realtime] nomadworks_invoke: monitoring not attached for ${result.taskId}:`,
            (err as Error).message,
          )
        }

        return `NomadWorks task created: ${result.taskId} (${agentType}, ${track}, ${complexity}). Task file: ${result.taskFilePath}. I am monitoring it and will tell you when it progresses, blocks, or finishes. Evidence will appear in the Evidence Browser and Causal tabs once the task completes.`
      }

      // ── Voice Orchestrator Tools (Phase 1a + 1b) ──────────

      case "create_task": {
        const params = JSON.parse(argsStr)
        const repoRoot = findRepoRoot(config.workspaceRoot)
        const result = await createTask(params, repoRoot)
        return JSON.stringify(result)
      }

      case "check_task_status": {
        const { taskId } = JSON.parse(argsStr)
        const repoRoot = findRepoRoot(config.workspaceRoot)
        const result = await checkTaskStatus(taskId, repoRoot)
        return JSON.stringify(result)
      }

      case "ask_user_pick_one": {
        const params = JSON.parse(argsStr)
        if (!config.sendFn) return JSON.stringify({ status: "error", message: "No send function available" })
        return await voiceAskUserPickOne(params, config.sendFn)
      }

      case "ask_user_confirm": {
        const params = JSON.parse(argsStr)
        if (!config.sendFn) return JSON.stringify({ status: "error", message: "No send function available" })
        return await voiceAskUserConfirm(params, config.sendFn)
      }

      case "delegate_to_agent": {
        const params = JSON.parse(argsStr)
        const repoRoot = findRepoRoot(config.workspaceRoot)
        const result = await delegateToAgent(params, repoRoot, config.starguardBase)
        return JSON.stringify(result)
      }

      case "create_linear_chain": {
        const { intent } = JSON.parse(argsStr)
        const result = createLinearChain({ intent })
        return JSON.stringify(result)
      }

      case "request_approval": {
        const params = JSON.parse(argsStr)
        if (!config.sendFn) return JSON.stringify({ status: "error", message: "No send function available" })
        const result = await requestApproval(params, config.sendFn)
        return JSON.stringify(result)
      }

      default:
        // Delegate MCP-prefixed tools (mcp__<server>__<tool>) to the MCP dispatch layer
        if (isMcpToolName(name)) {
          try {
            const params = argsStr ? JSON.parse(argsStr) : {}
            return await callMcpToolDispatch(name, params, config.workspaceRoot)
          } catch (mcpErr) {
            return `MCP tool error: ${(mcpErr as Error).message}`
          }
        }
        return `Unknown tool: ${name}`
    }
  } catch (err) {
    return `Error: ${(err as Error).message}`
  }
}

// ── Realtime Session Manager ─────────────────────────────────
