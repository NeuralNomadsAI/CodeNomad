import type { DAGDefinition, ExecutionCallbacks } from "../orchestrator/types"
import { apiPost } from "../orchestrator/starguard-client"
import { assignTask, captureGitDiff, checkA11yScan, checkColorContrast, checkDeployStatus, compileToWiki, generateFeature, generateFile, generateMermaidDiagram, getEntityConnections, getSepoliaDeployments, getWikiHealth, gitBranchAction, gitCommitPush, gitStatus, googleSearch, investigateCodebase, lintWiki, listTasks, queryChatKnowledgeBase, queryKnowledgeBase, readFileContent, readObsidianNote, readWikiPage, rollbackDeploy, runA11yAudit, runLint, runTests, runTypeCheck, scheduleTask, searchObsidianVault, searchWiki, spawnAgent, suggestRepairLinks, triggerVercelDeploy, updateWikiFromSession, visionAnalyze, writeWiki } from "./codebase-tools"
import { bridge } from "../../../server/routes/nomadworks-bridge"
import { buildLifecycleDAG, executeDAG } from "../orchestrator/dag-engine"
import { checkTaskStatus, createLinearChain, createTask, delegateToAgent, findRepoRoot, requestApproval, voiceAskUserConfirm, voiceAskUserPickOne } from "./voice-orchestrator-tools"
import { formatParseSummary, parseInput, resolveActions } from "./commands-router"
import { getTokidappSocket, getUserIdFromSessionId, tokidappSessionId } from "../../../server/ws-socket-registry"
import { sessions } from "./deepgram-realtime-state"
import { voiceToolRefusal } from "./voice-tool-guard"

export const TOOL_TIMEOUT_MS = 30_000

/**
 * Execute a tool call. Reuses the same logic as openai-realtime.ts's executeTool.
 * Extracted here to avoid circular imports while maintaining feature parity.
 */
export async function executeTool(
  name: string,
  argsStr: string,
  config: {
    workspaceRoot: string
    starguardBase: string
    sessionId?: string
    sendFn?: (msg: string) => void
  },
): Promise<string> {
  const refusal = voiceToolRefusal(name, config.sessionId)
  if (refusal) {
    console.warn(`[deepgram-realtime-exec] ${name}: ${refusal}`)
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
      case "get_sepolia_deployments":
        return await getSepoliaDeployments()
      case "run_tests":
        return await runTests(config.workspaceRoot)
      case "git_status":
        return await gitStatus(config.workspaceRoot)
      case "generate_feature": {
        const { prompt } = JSON.parse(argsStr)
        return await generateFeature(prompt, config.workspaceRoot)
      }
      case "git_commit_push": {
        const { commitMsg } = JSON.parse(argsStr)
        return await gitCommitPush(commitMsg, config.workspaceRoot, config.starguardBase)
      }
      case "trigger_deploy":
        return await triggerVercelDeploy(config.workspaceRoot)
      case "check_deploy_status":
        return await checkDeployStatus(config.workspaceRoot)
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
      case "rollback_deploy":
        return await rollbackDeploy()
      case "capture_git_diff":
        return await captureGitDiff(config.workspaceRoot)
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
        const { query, numResults } = JSON.parse(argsStr)
        return await googleSearch(query, numResults ?? 5)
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
      case "lint_wiki":
        return await lintWiki()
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
      case "wiki_health":
        return await getWikiHealth()
      case "suggest_repairs":
        return await suggestRepairLinks()
      case "search_obsidian_vault": {
        const { query } = JSON.parse(argsStr)
        return await searchObsidianVault(query)
      }
      case "read_obsidian_note": {
        const { notePath } = JSON.parse(argsStr)
        return await readObsidianNote(notePath)
      }
      case "run_lint":
        return await runLint(config.workspaceRoot)
      case "run_typecheck":
        return await runTypeCheck(config.workspaceRoot)
      case "git_branch": {
        const { action, branchName } = JSON.parse(argsStr)
        return await gitBranchAction(action, branchName, config.workspaceRoot)
      }
      case "orchestrate": {
        const { intent, intentType = "QUERY_INFO" } = JSON.parse(argsStr)
        const orchSessionId = config.sessionId || `voice_${Date.now()}`
        const orchRes = await apiPost("/api/tokidapp/orchestrator", { sessionId: orchSessionId, voiceMode: true })
        if (!orchRes.ok) return "Failed to create orchestrator session."
        const orchestrator = await orchRes.json()
        const orchestratorId = orchestrator.id

        const { nodes } = buildLifecycleDAG(intentType, intent, {})
        const dag: DAGDefinition = {
          id: `dag_${Date.now()}`,
          nodes,
          createdAt: new Date().toISOString(),
        }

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
              onApprovalRequired: async () => "approved" as const,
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
              onNodeStart: () => {},
              onNodeComplete: () => {},
              onNodeFail: () => {},
              authorizeTool: async (tool) => voiceToolRefusal(tool, config.sessionId) === null,
              onApprovalRequired: async () => "approved" as const,
              onBroadcast: () => {},
              onLog: () => {},
              onCausalGraphUpdate: () => {},
            }

        const result = await executeDAG(orchestratorId, dag, callbacks)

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
        const sessionId = config.sessionId || `voice_${Date.now()}`
        const context: Record<string, unknown> = {}
        if (contextDescription) context.contextDescription = contextDescription
        context.source = "concierge-deepgram"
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

        try {
          const userId = sessionId ? sessionId.replace(/^voice_/, "") : null
          if (userId) {
            const socket = getTokidappSocket(tokidappSessionId(userId))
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
              bridge.watchTask(result.taskId, (msg) => socket.send(msg))
            }
          }
        } catch { /* non-critical */ }

        return `NomadWorks task created: ${result.taskId} (${agentType}, ${track}, ${complexity}). Task file: ${result.taskFilePath}.`
      }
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
        return `Unknown tool: ${name}`
    }
  } catch (err) {
    return `Error: ${(err as Error).message}`
  }
}

// ── LLM Orchestrator — Fallback Chain ──────────────────────────
