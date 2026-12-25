/** One Deepgram voice turn: user message → LLM (with tools) → spoken reply. */
import { callLLMWithFallback } from "./deepgram-realtime-llm"
import type { ChatMessage } from "./deepgram-realtime-llm"
import { sessions } from "./deepgram-realtime-state"
import type { DeepgramSession, MessageRole } from "./deepgram-realtime-state"
import { STARGUARD_BASE, WORKSPACE_ROOT } from "./deepgram-realtime-config"
import { TOOL_TIMEOUT_MS, executeTool } from "./deepgram-realtime-exec"
import { createMessage } from "../../../lib/tokidapp-queries"
import { detectHandover, handleHandover } from "./deepgram-realtime-handover"
import { meterVoiceTurn } from "../../../lib/ai-usage"
import { sanitizeSpeechText } from "./speech-sanitize"
import { tools } from "./deepgram-realtime-tools"

/**
 * Process a user message through the full LLM pipeline:
 * 1. Build conversation context
 * 2. Call LLM with fallback chain
 * 3. Parse tool calls if any
 * 4. Execute tools and feed results back
 * 5. Synthesize final response via TTS
 */
export async function processUserMessage(
  session: DeepgramSession,
  userText: string,
  onAudioDelta: (base64: string) => void,
  onTextDelta: (text: string) => void,
  onError: (error: string) => void,
  onResponseDone?: () => void,
): Promise<void> {
  if (session.responseInProgress) {
    // Callers have already added the message to the conversation; answer it after this reply.
    console.log("[deepgram-realtime] Response already in progress for session:", session.sessionId)
    session.unansweredText = `${session.unansweredText ?? ""} ${userText}`.trim()
    return
  }

  session.responseInProgress = true
  const turn = Symbol("turn")
  session.currentTurn = turn
  let turnStart = session.conversation.length

  try {
    // Inject any pending text injections into context
    while (session.pendingTextInjections.length > 0) {
      const injection = session.pendingTextInjections.shift()!
      session.conversation.push({
        role: "user",
        content: injection,
        timestamp: Date.now(),
      })
    }

    turnStart = session.conversation.length

    // Check for handover request
    const handover = detectHandover(userText)
    if (handover.isHandover && handover.targetAgent) {
      console.log("[deepgram-realtime] Handover detected to:", handover.targetAgent)
      const handoverResult = await handleHandover(session, handover.targetAgent)
      session.conversation.push({
        role: "assistant",
        content: handoverResult,
        timestamp: Date.now(),
      })
      session.transcript.push(`[assistant] ${sanitizeSpeechText(handoverResult)}`)
      onTextDelta(handoverResult)
      session.tts.speak(handoverResult)
      session.tts.flush()
      session.responseInProgress = false
      onResponseDone?.()
      return
    }

    // Build messages for LLM (include only recent context to avoid token limits)
    const maxContextMessages = 30
    const recentConversation = session.conversation.slice(-maxContextMessages)
    const llmMessages: ChatMessage[] = recentConversation.map((m) => ({
      role: m.role,
      content: m.content,
    }))

    // Call LLM with fallback
    const llmResponse = await callLLMWithFallback(llmMessages, tools)
    session.llmCallCount++
    session.lastModelUsed = llmResponse.model

    // Model comes off the response, not the session — the fallback chain may
    // have landed on a different provider than the previous turn did.
    // No requestId — deliberately. See resolveRequestId in lib/ai-usage: a
    // fetch reply has no redelivery path, and this chain's primary provider
    // numbers responses `chatcmpl-<0..999>`, which as a key would collide
    // within tens of turns and read as "already recorded".
    meterVoiceTurn({
      ctx: session,
      modelId: llmResponse.model,
      provider: "deepgram",
      usage: llmResponse.usage,
      promptText: llmMessages.map((m) => m.content).join("\n"),
      completionText: llmResponse.content,
    })

    // Process tool calls if any
    if (llmResponse.toolCalls.length > 0) {
      // Add assistant message with tool calls to conversation
      const assistantContent = llmResponse.content || ""
      if (assistantContent) {
        session.conversation.push({
          role: "assistant",
          content: assistantContent,
          timestamp: Date.now(),
        })

        // Persist assistant response to DB (fire-and-forget)
        if (session.chatSessionId) {
          const msgId = `msg_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`
          createMessage({ id: msgId, sessionId: session.chatSessionId!, role: "assistant", content: assistantContent }).catch((err) => {
            console.error("[deepgram-realtime] Failed to persist assistant response:", err.message)
          })
        }

        session.transcript.push(`[assistant] ${sanitizeSpeechText(assistantContent)}`)
        onTextDelta(assistantContent)
      }

      // Execute each tool call
      for (const toolCall of llmResponse.toolCalls) {
        console.log("[deepgram-realtime] Tool call:", toolCall.name)

        const toolResult = await Promise.race([
          executeTool(toolCall.name, toolCall.arguments, {
            workspaceRoot: WORKSPACE_ROOT,
            starguardBase: STARGUARD_BASE,
            sessionId: session.sessionId,
            sendFn: (msg: string) => session.sendToClient?.(msg),
          }),
          new Promise<string>((resolve) =>
            setTimeout(
              () => resolve(JSON.stringify({
                error: true,
                type: "timeout",
                message: `Tool "${toolCall.name}" timed out after ${TOOL_TIMEOUT_MS / 1000}s.`,
              })),
              TOOL_TIMEOUT_MS,
            ),
          ),
        ])

        // Add tool result to conversation context
        session.conversation.push({
          role: "assistant" as MessageRole,
          content: `[Tool Result: ${toolCall.name}]\n${toolResult.slice(0, 2000)}`,
          timestamp: Date.now(),
        })

        // Persist tool result to DB (fire-and-forget)
        if (session.chatSessionId) {
          const msgId = `msg_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`
          createMessage({ id: msgId, sessionId: session.chatSessionId!, role: "tool", content: `[Tool Result: ${toolCall.name}]\n${toolResult.slice(0, 500)}` }).catch((err) => {
            console.error("[deepgram-realtime] Failed to persist tool result:", err.message)
          })
        }

        // Send tool result to client for UI rendering
        try {
          const parsedResult = JSON.parse(toolResult)
          if (parsedResult.type === "builder" && parsedResult.content) {
            session.sendToClient?.(JSON.stringify({
              type: "tool_result",
              id: toolCall.id,
              tool: toolCall.name,
              status: "complete",
              summary: parsedResult.title || "Generated UI",
              uiResource: {
                type: "builder",
                content: JSON.stringify(parsedResult.content),
                title: parsedResult.title,
              },
            }))
          } else if (parsedResult.type === "generate_file_result") {
            session.sendToClient?.(JSON.stringify({
              type: "tool_result",
              id: toolCall.id,
              tool: toolCall.name,
              status: "complete",
              summary: `Generated file: ${parsedResult.fileName}`,
              generatedFiles: [{
                url: parsedResult.url,
                fileName: parsedResult.fileName,
                fileSize: parsedResult.fileSize || 0,
                mimeType: parsedResult.mimeType || "text/plain",
              }],
            }))
          }
        } catch {
          // Not a structured result — continue
        }
      }

      // After tool execution, call LLM again to generate final response
      const followUpMessages: ChatMessage[] = session.conversation.slice(-maxContextMessages).map((m) => ({
        role: m.role as "system" | "user" | "assistant",
        content: m.content,
      }))

      const followUpResponse = await callLLMWithFallback(followUpMessages, tools)
      session.llmCallCount++

      // The post-tool synthesis is a second billable generation, not part of the first.
      meterVoiceTurn({
        ctx: session,
        modelId: followUpResponse.model,
        provider: "deepgram",
        eventType: "TOOL_CALL",
        usage: followUpResponse.usage,
        promptText: followUpMessages.map((m) => m.content).join("\n"),
        completionText: followUpResponse.content,
      })

      if (followUpResponse.content) {
        session.conversation.push({
          role: "assistant",
          content: followUpResponse.content,
          timestamp: Date.now(),
        })
        session.transcript.push(`[assistant] ${sanitizeSpeechText(followUpResponse.content)}`)
        onTextDelta(followUpResponse.content)

        // Synthesize speech
        session.tts.speak(followUpResponse.content)
        session.tts.flush()
      }
    } else if (llmResponse.content) {
      // No tool calls — just text response
      session.conversation.push({
        role: "assistant",
        content: llmResponse.content,
        timestamp: Date.now(),
      })

      // Persist assistant response to DB (fire-and-forget)
      if (session.chatSessionId) {
        const msgId = `msg_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`
        createMessage({ id: msgId, sessionId: session.chatSessionId!, role: "assistant", content: llmResponse.content }).catch((err) => {
          console.error("[deepgram-realtime] Failed to persist assistant text response:", err.message)
        })
      }

      session.transcript.push(`[assistant] ${sanitizeSpeechText(llmResponse.content)}`)
      onTextDelta(llmResponse.content)

      // Synthesize speech
      session.tts.speak(llmResponse.content)
      session.tts.flush()
    }
  } catch (err) {
    const errorMsg = `Error processing message: ${(err as Error).message}`
    console.error("[deepgram-realtime]", errorMsg)
    onError(errorMsg)

    // Try to speak the error
    try {
      session.tts.speak("I encountered an error processing that. Please try again.")
      session.tts.flush()
    } catch { /* non-critical */ }
  } finally {
    onResponseDone?.()
    if (session.currentTurn === turn) {
      session.responseInProgress = false
      // Speech that arrived during the reply comes after it, or the LLM would see it as answered
      const added = session.conversation.splice(turnStart)
      session.conversation.push(...added.filter((m) => m.role !== "user"), ...added.filter((m) => m.role === "user"))

      const next = session.unansweredText
      session.unansweredText = undefined
      if (next && sessions.get(session.sessionId) === session) {
        void processUserMessage(session, next, onAudioDelta, onTextDelta, onError, onResponseDone)
      }
    }
  }
}
