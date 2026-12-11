import { Index, Show, createMemo, untrack } from "solid-js"
import type { ToolRenderer } from "../types"
import { defaultRenderer } from "./default"
import { executeData, executeOutputForRender, executeSummary, hasRenderableExecutePatch, type ExecuteFileDiff } from "./execute-data"
import { getApplyPatchFileChange, getApplyPatchFileCopyText } from "./apply-patch-data"
import { formatUnknownForCopy, formatUnknownForRender, hasVisibleText, limitToolTitleForRender } from "../utils"
import { getDefaultToolSearchText } from "../search-text"
import { sessions } from "../../../stores/session-state"

function sameExecuteFile(left: ExecuteFileDiff, right: ExecuteFileDiff): boolean {
  return left.file === right.file
    && left.status === right.status
    && left.additions === right.additions
    && left.deletions === right.deletions
    && left.patch === right.patch
}

export const executeRenderer: ToolRenderer = {
  tools: ["execute"],
  getTitle({ toolState, t }) {
    const data = executeData(toolState())
    const summary = executeSummary(data.calls)
    return limitToolTitleForRender(`${t("toolCall.execute.script")}${summary ? ` · ${summary}` : ""}`)
  },
  getSearchText(context) {
    const data = executeData(context.toolState)
    return [
      ...getDefaultToolSearchText(context),
      data.code,
      ...data.calls.flatMap(call => [call.tool, formatUnknownForCopy(call.input)?.text ?? ""]),
      ...data.files.flatMap(file => (file.patch ? [file.file, file.patch] : [file.file])),
    ]
  },
  getOutputChrome: defaultRenderer.getOutputChrome,
  renderBody(context) {
    const data = createMemo(() => executeData(context.toolState()))
    const directory = createMemo(() => sessions().get(context.instanceId)?.get(context.sessionId)?.location?.directory)
    // Completed results only: a running call's partial output keeps the shared rendering.
    const formattedOutput = createMemo(() => {
      const state = context.toolState()
      return state?.status === "completed" ? executeOutputForRender((state as { output?: unknown }).output) : null
    })
    const markdown = (text: string, language: string, key: string) => hasVisibleText(text) ? context.renderMarkdown({
      content: text, codeLanguage: language,
      cacheKey: `execute-${key}`, disableHighlight: context.toolState()?.status === "running",
      wrap: context.outputWrapEnabled?.() ?? true,
    }) : null
    const renderFile = (file: ExecuteFileDiff, index: number) => {
      const dir = directory()
      const change = getApplyPatchFileChange(file, dir)
      const path = change.path || context.t("toolCall.applyPatch.fileFallback", { number: index + 1 })
      const label = limitToolTitleForRender(
        context.t(change.status ? `toolCall.applyPatch.${change.status}` : "toolCall.diff.label.withPath", { path }),
      )
      if (hasRenderableExecutePatch(file.patch)) {
        const patch = file.patch
        // Untrack renderDiff setup so partVersion bumps on live progress ticks do not
        // tear down unchanged file cards; inner theme/mode/wrap memos stay reactive.
        return untrack(() => context.renderDiff(
          { diffText: patch, copyText: patch, filePath: file.file },
          {
            label,
            getCopyText: () => getApplyPatchFileCopyText(file, directory()),
            cacheKey: `execute-file:${index}`,
            disableScrollTracking: true,
          },
        ))
      }
      return (
        <div class="execute-file-summary">
          <span class="tool-call-diff-toolbar-label">{label}</span>
          <Show when={file.additions !== undefined || file.deletions !== undefined}>
            <span class="execute-file-stats">
              <Show when={file.additions !== undefined}>
                <span class="execute-file-additions">+{file.additions}</span>
              </Show>
              <Show when={file.deletions !== undefined}>
                <span class="execute-file-deletions">-{file.deletions}</span>
              </Show>
            </span>
          </Show>
        </div>
      )
    }
    return <div class="tool-call-execute">
      <Show when={data().code}>{code => <section aria-label={context.t("toolCall.execute.script")}>
        {markdown(code(), "javascript", "script")}
      </section>}</Show>
      <Show when={data().calls.length}>
        <section aria-label={context.t("toolCall.execute.calls")}>
          <ol class="execute-calls"><Index each={data().calls.slice(0, 200)}>{(call, index) =>
            <li><details><summary>
              <span class="execute-call-name">{call().tool}</span>
              <span class="execute-call-status" data-status={call().status}>{context.t(`toolCall.status.${call().status}`)}</span>
            </summary><Show when={call().input}>{input => markdown(formatUnknownForRender(input())?.text ?? "", "json", `call-${index}`)}</Show>
            </details></li>
          }</Index></ol>
          <Show when={data().calls.length > 200}><p>{context.t("toolCall.execute.more", { count: data().calls.length - 200 })}</p></Show>
        </section>
      </Show>
      <Show when={data().files.length}>
        <section class="tool-call-apply-patch execute-files" aria-label={context.t("toolCall.diff.label")}>
          <Index each={data().files}>{(item, index) => {
            const file = createMemo(() => item(), undefined, { equals: sameExecuteFile })
            return <div class="tool-call-apply-patch-file">{renderFile(file(), index)}</div>
          }}</Index>
          <Show when={data().omittedFiles > 0}>
            <p role="status">{context.t(data().omittedFiles === 1 ? "toolCall.execute.moreFiles.one" : "toolCall.execute.moreFiles.other", { count: data().omittedFiles })}</p>
          </Show>
        </section>
      </Show>
      <Show when={data().failed}><p class="execute-call-status" data-status="error">{context.t("toolCall.status.error")}</p></Show>
      <Show when={formattedOutput()} fallback={defaultRenderer.renderBody(context)}>
        {output => context.renderMarkdown({ content: output().text, codeLanguage: output().language ?? "",
          cacheKey: "execute-output", wrap: context.outputWrapEnabled?.() ?? true })}
      </Show>
      <Show when={data().truncated}><p>{context.t("toolCall.execute.truncated")} <span>{data().outputPath}</span></p></Show>
    </div>
  },
}
