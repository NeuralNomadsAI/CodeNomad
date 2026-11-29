import { Suspense, createMemo, lazy, type Accessor } from "solid-js"
import { useI18n } from "../lib/i18n"
import type { ClientPart } from "../types/message"
import { messageStoreBus } from "../stores/message-v2/bus"

const LazyToolCall = lazy(() => import("./tool-call"))

/** A user-run shell message renders through the shared shell tool renderer, so
 * the command, its output and its status share the card users know from the
 * agent's shell tool calls. */
export default function ShellMessageCard(props: {
  part: Extract<ClientPart, { type: "shell" }>
  instanceId: string
  sessionId: string
  messageId?: string
  isActive?: Accessor<boolean>
  onContentRendered?: () => void
}) {
  const { t } = useI18n()
  // The record owns the part's revision, so the card's caches and reconciliation
  // stay keyed to the store like every other transcript row.
  const record = createMemo(() => props.messageId
    ? messageStoreBus.getOrCreate(props.instanceId).getMessage(props.messageId) : undefined)
  const messageVersion = createMemo(() => record()?.revision ?? 0)
  const partVersion = createMemo(() => record()?.parts[props.part.id ?? ""]?.revision ?? 0)
  const failure = createMemo(() => {
    const part = props.part
    if (part.status === "killed") return t("messageBlock.shell.cancelled")
    if (part.status === "timeout") return t("messageBlock.shell.timeout")
    if (part.status === "exited" && part.exit !== undefined && part.exit !== 0)
      return t("messageBlock.shell.exitCode", { code: String(part.exit) })
    return undefined
  })
  const toolPart = createMemo(() => {
    const part = props.part
    const error = failure()
    const status = part.status === "running" ? "running" : error ? "error" : "completed"
    return {
      id: part.id,
      type: "tool" as const,
      tool: "shell",
      callID: part.id,
      sessionID: part.sessionID,
      messageID: part.messageID,
      time: part.time,
      state: {
        status,
        input: { command: part.command },
        metadata: part.output === undefined ? {} : { output: part.output },
        ...(error === undefined ? {} : { error }),
        ...(status === "completed" ? { output: part.output ?? "" } : {}),
      },
    }
  })
  return (
    <Suspense fallback={<div class="tool-call tool-call-loading" />}>
      <LazyToolCall
        toolCall={toolPart() as never}
        toolCallId={props.part.id}
        messageId={props.messageId}
        messageVersion={messageVersion()}
        partVersion={partVersion()}
        instanceId={props.instanceId}
        sessionId={props.sessionId}
        isActive={props.isActive}
        ignoreToolVisibility={true}
        onContentRendered={props.onContentRendered}
      />
    </Suspense>
  )
}
