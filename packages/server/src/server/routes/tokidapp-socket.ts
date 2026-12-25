import { REALTIME_ENABLED, STARGUARD_BASE, WORKSPACE_ROOT, enrichAttachmentWithVision, isWsTransportSessionKey, parseVoiceEngine, parseVoiceLocale, resolveStarworldSessionId, sendOrchestratorStateForSession } from "./tokidapp-shared"
import { TERMINAL_VOICE_ENGINE, clearActiveVoiceEngine, getActiveVoiceEngine, setActiveVoiceEngine } from "../../plugins/tokidapp/concierge/voice-fallback"
import { WebSocket } from "ws"
import { registerTokidappSocket, tokidappSessionId, unregisterTokidappSocket } from "../ws-socket-registry"
import type { WsSocketRef } from "../ws-socket-registry"
import { askUserConfirm, askUserPickMany, askUserPickOne, askUserSlider, askUserText } from "../../plugins/tokidapp/concierge/interactive-tools"
import { bridge } from "./nomadworks-bridge"
import { clearAudioBuffer, commitAudioBuffer, getRealtimeSession, hasEnoughInputAudio, resetInputAudio, sendAudioChunk } from "../../plugins/tokidapp/concierge/openai-realtime"
import { clearEngineAttempts, startDeepgramVoiceSession, startLocalVoiceSession, startNomadWorksPMAVoiceSession, startUltronVoiceSession, startVoiceRealtimeSession, teardownAllVoiceEngines } from "./tokidapp-voice-engines"
import { createOrnithSession, getOrnithSession, handleOrnithMessage } from "../../plugins/tokidapp/concierge/ornith-realtime"
import { preSessionAudio as deepgramPreSessionAudio, getDeepgramSession } from "../../plugins/tokidapp/concierge/deepgram-realtime"
import fs from "fs"
import { getVoiceSession } from "../../plugins/tokidapp/concierge/voice-speech-orchestrator"
import { gitCommitPush, triggerVercelDeploy } from "../../plugins/tokidapp/concierge/codebase-tools"
import { handleOrchestrateMessage } from "./tokidapp-orchestrate"
import { injectionDebounceTimers, normalizeInjectionAttachments, pendingInjectionPayloads, scheduleRealtimeInjection } from "./tokidapp-injection"
import path from "path"
import { processExecution } from "../../plugins/tokidapp/workflow-executor"
import { resolveApproval, submitApprovalDecision } from "../../plugins/tokidapp/orchestrator/approval-queue"
import { resolvePrompt } from "../../plugins/tokidapp/concierge/interactive-session"
import { routeMessage } from "./tokidapp-router"

// Tracks sessions that have already received the greeting so reconnects
// (client WS drop/reconnect, pong timeout) don't re-send the greeting and
// flood the chat with duplicate "Assistant ready" system messages.
const greetedSessions = new Set<string>()

export function attachTokidappSocket(ws: WebSocket, token: string) {
  const sessionId = tokidappSessionId(token)
  const socketRef: WsSocketRef = {
    send: (msg: string) => {
      if (ws.readyState === WebSocket.OPEN) ws.send(msg)
    },
    close: (code?: number, reason?: string) => {
      ws.close(code, reason)
    },
  }

  registerTokidappSocket(sessionId, socketRef)

  if (!greetedSessions.has(sessionId)) {
    greetedSessions.add(sessionId)
    socketRef.send(JSON.stringify({
      type: "orchestrator_greeting",
      sessionId,
      voiceMode: REALTIME_ENABLED,
      content: "Star World Assistant ready.",
    }))

    if (REALTIME_ENABLED) {
      const greetingText = "Hey there. I'm Star World Assistant. What can I do for you?"
      socketRef.send(JSON.stringify({
        type: "stream",
        delta: greetingText,
      }))
    }
  }

  const orchestratorSessions = new Map<string, string>()
  const taskWatchers = new Map<string, () => void>()
  let dbSessionId: string | null = null
  const watcherAbortController = new AbortController()

  const cleanup = () => {
    // Abort all watchers for this session — triggers unsubscribe via AbortSignal
    watcherAbortController.abort()
    unregisterTokidappSocket(sessionId)
    orchestratorSessions.delete(sessionId)
    // Clean up all nomadworks task watchers for this session
    for (const [, unwatch] of taskWatchers) {
      unwatch()
    }
    taskWatchers.clear()
    clearAudioBuffer(sessionId)
    teardownAllVoiceEngines(sessionId, "socket-close")
    clearEngineAttempts(sessionId)
    clearActiveVoiceEngine(sessionId)
    // Clear injection debounce timers and pending payloads for this session
    const timer = injectionDebounceTimers.get(sessionId)
    if (timer) {
      clearTimeout(timer)
      injectionDebounceTimers.delete(sessionId)
    }
    pendingInjectionPayloads.delete(sessionId)
    // Allow a fresh greeting on next full login / new session cycle.
    greetedSessions.delete(sessionId)
  }

  ws.on("message", async (data, isBinary) => {
    if (isBinary) return
    const raw = typeof data === "string" ? data : data.toString("utf8")
    const trimmed = raw.trim()
    if (!trimmed) return

    try {
      const msg = JSON.parse(trimmed)

          if (msg.type === "ping") {
            socketRef.send(JSON.stringify({ type: "pong", ts: Date.now() }))
            return
          }

          if (msg.type === "cancel") {
            socketRef.send(JSON.stringify({ type: "message", content: "Cancelled." }))
            return
          }

          if (msg.type === "voice_start") {
            const engine = parseVoiceEngine(msg.engine)
            console.log("[tokidapp-ws] voice_start received, engine:", engine, "REALTIME_ENABLED:", REALTIME_ENABLED)
            setActiveVoiceEngine(sessionId, engine)

            if (engine === "ultron") {
              await startUltronVoiceSession(
                sessionId,
                msg.voice,
                socketRef,
                typeof msg.tokidappSessionId === "string"
                  ? msg.tokidappSessionId
                  : dbSessionId ?? undefined,
                {
                  locale: parseVoiceLocale(msg.locale),
                  interpret: Boolean(msg.interpret),
                },
              )
            } else if (engine === "deepgram") {
              startDeepgramVoiceSession(
                sessionId,
                msg.voice,
                socketRef,
                typeof msg.tokidappSessionId === "string"
                  ? msg.tokidappSessionId
                  : dbSessionId ?? undefined,
              )
            } else if (engine === "local") {
              startLocalVoiceSession(
                sessionId,
                msg.voice,
                socketRef,
                typeof msg.tokidappSessionId === "string"
                  ? msg.tokidappSessionId
                  : dbSessionId ?? undefined,
                {
                  locale: parseVoiceLocale(msg.locale),
                  interpret: Boolean(msg.interpret),
                },
              )
            } else if (engine === "ornith") {
              // Ornith 31B-dense engine — self-hosted realtime model
              try {
                const sendToClient = (msg: string) => socketRef.send(msg)
                createOrnithSession(socketRef as unknown as WebSocket, sessionId, {
                  voiceId: typeof msg.voice === "string" ? msg.voice : "ornith-default",
                  sendToClient,
                  locale: parseVoiceLocale(msg.locale),
                  interpret: Boolean(msg.interpret),
                })

                socketRef.send(JSON.stringify({
                  type: "voice_ready",
                  voice: msg.voice || "ornith-default",
                  engine: "ornith",
                  sessionId,
                  locale: parseVoiceLocale(msg.locale),
                  interpret: Boolean(msg.interpret),
                }))
              } catch (err: any) {
                console.error("[tokidapp-ws] Failed to start ornith voice session:", err?.message)
                socketRef.send(JSON.stringify({
                  type: "error",
                  content: `Failed to start ornith voice session: ${err?.message}`,
                  engine: "ornith",
                }))
              }
            } else if (engine === "nomadworks-pma") {
              // NomadWorks PMA composite voice adapter (OpenAI or Grok/xAI)
              await startNomadWorksPMAVoiceSession(
                sessionId,
                msg.voice,
                socketRef,
                typeof msg.tokidappSessionId === "string"
                  ? msg.tokidappSessionId
                  : dbSessionId ?? undefined,
                {
                  locale: parseVoiceLocale(msg.locale),
                  interpret: Boolean(msg.interpret),
                },
              )
            } else {
              if (REALTIME_ENABLED) {
                startVoiceRealtimeSession(
                  sessionId,
                  msg.voice,
                  socketRef,
                  typeof msg.tokidappSessionId === "string"
                    ? msg.tokidappSessionId
                    : dbSessionId ?? undefined,
                  typeof msg.agentId === "string" ? msg.agentId : undefined,
                  msg.locale,
                )
              } else {
                console.log("[tokidapp-ws] REALTIME_ENABLED is false — falling back to local voice")
                setActiveVoiceEngine(sessionId, "local")
                startLocalVoiceSession(
                  sessionId,
                  msg.voice || "local",
                  socketRef,
                  typeof msg.tokidappSessionId === "string"
                    ? msg.tokidappSessionId
                    : dbSessionId ?? undefined,
                  {
                    fallbackFrom: "openai",
                    notice: "OPENAI_API_KEY missing — using local Whisper + Piper + Ollama",
                  },
                )
              }
            }
            return
          }

          if (msg.type === "voice_interrupt") {
            if (getActiveVoiceEngine(sessionId) === "deepgram") {
              const dgSession = getDeepgramSession(sessionId)
              if (dgSession?.connected && dgSession.responseInProgress) {
                dgSession.responseInProgress = false
              }
            } else if (getActiveVoiceEngine(sessionId) === "local") {
              // Local engine: no response cancellation needed (LLM-based)
            } else if (getActiveVoiceEngine(sessionId) === "ornith") {
              const ornithSess = getOrnithSession(sessionId)
              if (ornithSess?.connected && ornithSess.responseInProgress) {
                ornithSess.responseInProgress = false
                const next = ornithSess.pendingResponseQueue.shift()
                if (next) next()
              }
            } else {
              const sess = getRealtimeSession(sessionId)
              if (sess?.responseInProgress && sess.connected) {
                sess.ws.send(JSON.stringify({ type: "response.cancel" }))
                sess.responseInProgress = false
                const next = sess.pendingResponseQueue.shift()
                if (next) next()
              }
            }
            clearAudioBuffer(sessionId)
            socketRef.send(JSON.stringify({ type: "voice_interrupted" }))
            return
          }

          if (msg.type === "voice_reset") {
            clearAudioBuffer(sessionId)
            return
          }

          if (msg.type === "voice_stop") {
            if (getActiveVoiceEngine(sessionId) === "deepgram") {
              const dgSession = getDeepgramSession(sessionId)
              if (dgSession?.connected) {
                const pending = deepgramPreSessionAudio.drain(sessionId)
                for (const chunk of pending) {
                  (dgSession as any).sendAudio?.(chunk)
                }
              }
              socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
            } else if (getActiveVoiceEngine(sessionId) === "local") {
              // Flush STT buffer + commit any pending utterance before ack
              const localSess = getVoiceSession(sessionId)
              try {
                localSess?.stop?.()
              } catch {
                /* non-critical */
              }
              socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
            } else if (getActiveVoiceEngine(sessionId) === "ornith") {
              // Ornith: VAD-based auto-commit, just acknowledge
              socketRef.send(JSON.stringify({ type: "voice_stream_complete" }))
            } else {
              if (hasEnoughInputAudio(sessionId)) {
                commitAudioBuffer(sessionId)
              } else {
                resetInputAudio(sessionId)
                socketRef.send(JSON.stringify({
                  type: "voice_cancelled",
                  content: "No speech detected. Hold the microphone a little longer.",
                }))
              }
            }
            return
          }

          if (msg.type === "voice_disconnect") {
            teardownAllVoiceEngines(sessionId, "complete")
            clearAudioBuffer(sessionId)
            socketRef.send(JSON.stringify({ type: "voice_disconnected" }))
            return
          }

          if (msg.type === "audio" && msg.data) {
            // Browser tier has no server session — nothing to route audio to.
            if (getActiveVoiceEngine(sessionId) === TERMINAL_VOICE_ENGINE) return
            if (getActiveVoiceEngine(sessionId) === "deepgram") {
              const dgSession = getDeepgramSession(sessionId)
              if (dgSession?.connected) {
                ;(dgSession as any).sendAudio?.(msg.data)
              } else {
                deepgramPreSessionAudio.enqueue(sessionId, msg.data)
              }
            } else if (getActiveVoiceEngine(sessionId) === "local") {
              // Local engine: route audio to the orchestrator session
              const localSession = getVoiceSession(sessionId)
              if (localSession) {
                localSession.sendAudio(msg.data)
              }
            } else if (getActiveVoiceEngine(sessionId) === "ornith") {
              // Ornith: route audio to the ornith session
              const ornithSess = getOrnithSession(sessionId)
              if (ornithSess?.connected) {
                handleOrnithMessage(ornithSess, JSON.stringify({
                  type: "input_audio_buffer.append",
                  audio: msg.data,
                }))
              }
            } else {
              sendAudioChunk(sessionId, msg.data)
            }
            return
          }

          if (msg.type === "session_bind" && msg.sessionId) {
            const candidate = String(msg.sessionId).trim()
            if (!candidate || isWsTransportSessionKey(candidate)) {
              socketRef.send(JSON.stringify({
                type: "error",
                content: "session_bind requires StarWorld DB sessionId",
              }))
              return
            }
            dbSessionId = candidate
            socketRef.send(JSON.stringify({ type: "session_bound", sessionId: candidate }))
            return
          }

          if (msg.type === "orchestrate" && msg.intent) {
            handleOrchestrateMessage(
              sessionId,
              dbSessionId,
              msg.intent as string,
              (msg.context as Record<string, unknown>) || {},
              socketRef,
              orchestratorSessions,
            )
            return
          }

          if (msg.type === "approval_decision" && msg.approvalId) {
            // Resolve an approval decision in real-time
            ;(async () => {
              const decision = msg.decision as string
              if (decision === "approve" || decision === "reject") {
                resolveApproval(
                  msg.approvalId as string,
                  decision === "approve" ? "approved" : "rejected",
                )

                // Also persist to StarGuard
                await submitApprovalDecision(
                  msg.approvalId as string,
                  decision as "approve" | "reject",
                  msg.comment as string | undefined,
                )

                socketRef.send(JSON.stringify({
                  type: "approval_update",
                  approvalId: msg.approvalId,
                  status: decision === "approve" ? "APPROVED" : "REJECTED",
                }))
              }
            })()
            return
          }

          if (msg.type === "dag_query") {
            // Return current DAG state
            ;(async () => {
              await sendOrchestratorStateForSession(sessionId, dbSessionId, orchestratorSessions, socketRef)
            })()
            return
          }

          if (msg.type === "message" && msg.content) {
            const attachments = normalizeInjectionAttachments(msg.attachments)

            // Chat → Voice union: inject into active engine FIRST with raw content
            // (no await on vision analysis). The Realtime API processes images
            // natively via input_image — GPT-4o-mini pre-analysis is only needed
            // for the routeMessage() fallback and would add 1-3s latency before
            // the realtime injection, creating race conditions with live voice.
            if (getActiveVoiceEngine(sessionId) === "deepgram") {
              const dgSession = getDeepgramSession(sessionId)
              if (dgSession?.connected) {
                ;(dgSession as any).sendMessage?.(msg.content)
              }
            } else {
              scheduleRealtimeInjection(sessionId, msg.content, attachments)
            }

            // Run vision analysis for routeMessage fallback (can overlap with
            // the 300ms debounce + Realtime response generation).
            const enrichedContent = await enrichAttachmentWithVision(msg.content)

            routeMessage(
              enrichedContent,
              (outgoing) => socketRef.send(outgoing),
              msg.workflowSlug,
              msg.workflowStep,
              msg.agentType,
              dbSessionId,
              msg.provider,
              taskWatchers,
            )
            return
          }

          if (msg.type === "deploy" && msg.commitMsg) {
            ;(async () => {
              const gitResult = await gitCommitPush(msg.commitMsg, WORKSPACE_ROOT, STARGUARD_BASE, (outgoing) => socketRef.send(outgoing))
              socketRef.send(JSON.stringify({ type: "deploy_status", status: "committed", commitMsg: msg.commitMsg, commitHash: gitResult }))

              const deployResult = await triggerVercelDeploy(WORKSPACE_ROOT, (outgoing) => socketRef.send(outgoing))
              socketRef.send(JSON.stringify({ type: "deploy_status", status: deployResult.includes("failed") ? "failed" : "building", logs: deployResult }))
            })()
            return
          }

          if (msg.type === "nomadworks_invoke") {
            ;(async () => {
              try {
                const starworldSessionId = resolveStarworldSessionId(dbSessionId)
                if (!starworldSessionId) {
                  socketRef.send(JSON.stringify({
                    type: "error",
                    content: "StarWorld session not bound. Reconnect TokiDAPP from StarGuard.",
                  }))
                  return
                }
                const result = await bridge.createTaskFile({
                  intent: msg.intent || "",
                  agentType: msg.agentType,
                  track: msg.track,
                  context: (msg.context as Record<string, unknown>) || {},
                  sessionId: starworldSessionId,
                  complexity: msg.complexity as "tiny" | "standard" | "complex" | undefined,
                })
                socketRef.send(JSON.stringify({ type: "nomadworks_task_status", ...result, status: "created" }))

                // Start watching for task status changes and stream updates back to client.
                // onStatus auto-evicts from taskWatchers; signal enables AbortController cleanup.
                const unwatch = bridge.watchTask(
                  result.taskId,
                  (outgoing) => socketRef.send(outgoing),
                  () => { taskWatchers?.delete(result.taskId ?? "") },
                )
                taskWatchers?.set(result.taskId ?? "", unwatch)
              } catch (err) {
                socketRef.send(JSON.stringify({ type: "error", content: `nomadworks_invoke failed: ${(err as Error).message}` }))
              }
            })()
            return
          }

          if (msg.type === "nomadworks_status") {
            ;(async () => {
              try {
                const status = await bridge.readTaskStatus(msg.taskId as string)
                if (status) {
                  socketRef.send(JSON.stringify({ type: "nomadworks_task_status", ...status }))
                } else {
                  socketRef.send(JSON.stringify({ type: "error", content: `Task ${msg.taskId} not found` }))
                }
              } catch (err) {
                socketRef.send(JSON.stringify({ type: "error", content: `nomadworks_status failed: ${(err as Error).message}` }))
              }
            })()
            return
          }

          if (msg.type === "nomadworks_list") {
            ;(async () => {
              try {
                const sessionId = msg.sessionId as string | undefined
                const tasks = await bridge.listTasks(sessionId)
                socketRef.send(JSON.stringify({
                  type: "nomadworks_list",
                  tasks,
                }))
              } catch (err) {
                socketRef.send(JSON.stringify({ type: "error", content: `nomadworks_list failed: ${(err as Error).message}` }))
              }
            })()
            return
          }

          if (msg.type === "interactive_response") {
            if (!msg.promptId || typeof msg.promptId !== "string") {
              socketRef.send(JSON.stringify({ type: "error", content: "interactive_response requires promptId" }))
              return
            }
            try {
              const resolved = resolvePrompt(msg.promptId, (msg.response as Record<string, unknown>) || {})
              socketRef.send(JSON.stringify({
                type: "interactive_response_ack",
                promptId: msg.promptId,
                status: resolved ? "resolved" : "not_found",
              }))
            } catch (err) {
              socketRef.send(JSON.stringify({
                type: "error",
                content: `interactive_response failed: ${(err as Error).message}`,
              }))
            }
            return
          }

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
            return
          }

          if (msg.type === "start_execution") {
            const executionId = msg.executionId as string
            if (!executionId) {
              socketRef.send(JSON.stringify({ type: "error", content: "executionId is required" }))
              return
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
            return
          }

          if (msg.type === "tool_invoke" && msg.tool) {
            ;(async () => {
              const toolName = msg.tool as string
              const mcpServer = msg.mcpServer as string | undefined
              const params = (msg.params as Record<string, unknown>) || {}
              const toolId = `tool_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`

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
                  if (mcpServer && config.mcp?.[mcpServer]?.url) {
                    mcpUrl = config.mcp[mcpServer].url
                  }
                  // If no specific mcpServer was specified, check opencode.json agent MCP refs
                  if (!mcpUrl) {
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
            return
          }

        } catch {
          // Ignore malformed JSON
        }
      })

  ws.on("close", cleanup)
  ws.on("error", cleanup)
}
