import assert from "node:assert/strict"
import { describe, it } from "node:test"

import type { ToolState } from "../../../types/tool-state"
import type { ToolSearchTextContext } from "../types"
import { EXECUTE_FILES_LIMIT, executeData, executeOutputForRender, hasRenderableExecutePatch } from "./execute-data"
import { executeRenderer } from "./execute"

const samplePatch = [
  "Index: src/alpha.ts",
  "===================================================================",
  "--- src/alpha.ts",
  "+++ src/alpha.ts",
  "@@ -1,2 +1,2 @@",
  " const keep = true",
  "-const value = 1",
  "+const value = 2",
  "",
].join("\n")

describe("Code Mode output rendering", () => {
  it("indents a compact JSON object or array result", () => {
    assert.deepEqual(executeOutputForRender('{"a":1,"b":[true,null]}'), { text: '{\n  "a": 1,\n  "b": [\n    true,\n    null\n  ]\n}', language: "json" })
    assert.deepEqual(executeOutputForRender("[1,2]"), { text: "[\n  1,\n  2\n]", language: "json" })
  })

  it("keeps already indented results stable", () => {
    const pretty = '{\n  "a": 1\n}'
    assert.deepEqual(executeOutputForRender(pretty), { text: pretty, language: "json" })
  })

  it("keeps warning and log blocks after the indented result", () => {
    assert.deepEqual(executeOutputForRender('{"a":1}\n\nWarnings:\n- [unawaited] call\n\nLogs:\nhello'),
      { text: '{\n  "a": 1\n}\n\nWarnings:\n- [unawaited] call\n\nLogs:\nhello' })
  })

  it("leaves deeply nested results to the shared rendering without throwing", () => {
    assert.equal(executeOutputForRender(`${"[".repeat(5000)}0${"]".repeat(5000)}`), null)
    assert.equal(executeOutputForRender(`${"[".repeat(1000)}0${"]".repeat(1000)}`), null)
    // Brackets inside strings do not count as nesting.
    assert.deepEqual(executeOutputForRender(`{"a":"${"[".repeat(500)}"}`), { text: `{\n  "a": "${"[".repeat(500)}"\n}`, language: "json" })
    assert.notEqual(executeOutputForRender(`${"[".repeat(64)}0${"]".repeat(64)}`), null)
    assert.equal(executeOutputForRender(`${"[".repeat(65)}0${"]".repeat(65)}`), null)
  })

  it("renders objects with multi-line shell output as readable indented literal blocks", () => {
    assert.deepEqual(
      executeOutputForRender('{"exitCode":0,"stdout":"line 1\\n\\"quoted\\"\\nline 3","stderr":""}'),
      { text: 'exitCode: 0\nstdout: |\n  line 1\n  "quoted"\n  line 3\nstderr: ""' },
    )
    assert.deepEqual(
      executeOutputForRender('{"stdout":"line 1\\r\\nline 2\\r\\n"}\n\nLogs:\ndone'),
      { text: "stdout: |\n  line 1\n  line 2\n\nLogs:\ndone" },
    )
    assert.deepEqual(
      executeOutputForRender('{"runs":[{"cmd":"git status","stdout":"M a.ts\\nM b.ts\\n","tags":["a","b"],"meta":{},"items":[]}]}'),
      { text: "runs:\n  - cmd: git status\n    stdout: |\n      M a.ts\n      M b.ts\n    tags: [a, b]\n    meta: {}\n    items: []" },
    )
  })

  it("unwraps JSON-stringified multi-line strings and nested JSON fields", () => {
    assert.deepEqual(
      executeOutputForRender('"line 1\\n\\"quoted\\"\\nline 2"'),
      { text: 'line 1\n"quoted"\nline 2' },
    )
    assert.deepEqual(
      executeOutputForRender('"{\\"ok\\":true}"'),
      { text: '{\n  "ok": true\n}', language: "json" },
    )
    assert.deepEqual(
      executeOutputForRender('{"result":"{\\"output\\":\\"a\\\\nb\\"}"}'),
      { text: "result:\n  output: |\n    a\n    b" },
    )
  })

  it("bails out cleanly when readable expansion exceeds the output cap", () => {
    const deepMultiline = `${'{"a":'.repeat(50)}"\\n${"x\\n".repeat(9_000)}"${"}".repeat(50)}`
    assert.equal(deepMultiline.length <= 200_000, true)
    assert.equal(executeOutputForRender(deepMultiline), null)
  })

  it("leaves strings, scalars, errors and oversized output to the shared rendering", () => {
    for (const output of ["plain text", "42", "null", '"quoted"', "{not json", "Error: boom\n\nLogs:\nx", undefined, 7, `[${"1,".repeat(120_000)}1]`]) {
      assert.equal(executeOutputForRender(output), null, String(output).slice(0, 40))
    }
  })
})

describe("Code Mode metadata.files parsing", () => {
  it("returns empty files when metadata.files is absent, null, or malformed", () => {
    for (const files of [undefined, null, "not-an-array", {}, 42]) {
      const state = { status: "completed", input: { code: "return 1" }, metadata: { files }, output: "1" } as unknown as ToolState
      const data = executeData(state)
      assert.deepEqual(data.files, [])
      assert.equal(data.filesTruncated, false)
    }
    assert.deepEqual(executeData(undefined).files, [])
    assert.deepEqual(executeData({ status: "pending", raw: "" } as ToolState).files, [])
  })

  it("parses valid added, modified, deleted, and renamed entries in order, including running and error states", () => {
    const contextLeadingPatch = " unchanged\n-old\n+new\n"
    const rawFiles = [
      { file: "src/alpha.ts", status: "modified", additions: 1, deletions: 1, patch: samplePatch },
      { file: "src/beta.ts", status: "added", additions: 4, deletions: 0, patch: contextLeadingPatch },
      { file: "src/gamma.ts", status: "deleted", additions: 0, deletions: 12 },
      { file: "src/delta.ts", status: "renamed" },
    ]
    for (const status of ["running", "completed", "error"] as const) {
      const state = {
        status,
        input: { code: "await tools.edit({})" },
        metadata: { files: rawFiles },
        ...(status === "completed" ? { output: "ok" } : status === "error" ? { error: "boom" } : {}),
      } as unknown as ToolState
      const data = executeData(state)
      assert.equal(data.filesTruncated, false)
      assert.deepEqual(data.files, [
        { file: "src/alpha.ts", status: "modified", additions: 1, deletions: 1, patch: samplePatch },
        { file: "src/beta.ts", status: "added", additions: 4, deletions: 0, patch: contextLeadingPatch },
        { file: "src/gamma.ts", status: "deleted", additions: 0, deletions: 12 },
        { file: "src/delta.ts", status: "renamed" },
      ])
    }
  })

  it("ignores malformed file entries and drops invalid optional stats or blank patches", () => {
    const state = {
      status: "completed",
      input: { code: "await tools.edit({})" },
      metadata: {
        files: [
          null,
          "src/string-entry.ts",
          [],
          { file: "", status: "modified" },
          { file: "   ", status: "added" },
          { file: 123, status: "modified" },
          { file: "src/no-status.ts" },
          { file: "src/unknown-status.ts", status: "copied" },
          { file: "src/good.ts", status: "modified", additions: -1, deletions: Number.NaN, patch: "   \n" },
          { file: "src/inf.ts", status: "added", additions: Number.POSITIVE_INFINITY, deletions: "3", patch: 99 },
        ],
      },
      output: "ok",
    } as unknown as ToolState
    const data = executeData(state)
    assert.deepEqual(data.files, [
      { file: "src/good.ts", status: "modified" },
      { file: "src/inf.ts", status: "added" },
    ])
    assert.equal(data.filesTruncated, false)
  })

  it("caps parsed files at EXECUTE_FILES_LIMIT and counts omitted valid files", () => {
    const rawFiles = [
      ...Array.from({ length: EXECUTE_FILES_LIMIT + 5 }, (_, index) => ({
        file: `src/file-${index}.ts`,
        status: "modified",
        additions: 1,
        deletions: 0,
      })),
      null,
      { file: "", status: "modified" },
    ]
    const state = { status: "completed", input: { code: "" }, metadata: { files: rawFiles }, output: "ok" } as unknown as ToolState
    const data = executeData(state)
    assert.equal(data.files.length, EXECUTE_FILES_LIMIT)
    assert.equal(data.files[0]?.file, "src/file-0.ts")
    assert.equal(data.files.at(-1)?.file, `src/file-${EXECUTE_FILES_LIMIT - 1}.ts`)
    assert.equal(data.omittedFiles, 5)
    assert.equal(data.filesTruncated, true)
  })

  it("distinguishes renderable unified diffs from header-only or binary patches", () => {
    assert.equal(hasRenderableExecutePatch(samplePatch), true)
    assert.equal(hasRenderableExecutePatch(`${samplePatch}${"+line\n".repeat(3000)}`), true)
    assert.equal(hasRenderableExecutePatch("Index: empty.txt\n===\n--- empty.txt\n+++ empty.txt\n"), false)
    assert.equal(hasRenderableExecutePatch("Binary files a/icon.png and b/icon.png differ\n"), false)
    assert.equal(hasRenderableExecutePatch("   \n"), false)
    assert.equal(hasRenderableExecutePatch(undefined), false)
  })
})

describe("Code Mode executeRenderer search text", () => {
  it("includes changed file paths and patch text while ignoring malformed entries", () => {
    const toolState = {
      status: "completed",
      input: { code: "await tools.edit({ path: 'src/alpha.ts' })" },
      metadata: {
        toolCalls: [{ tool: "edit", status: "completed", input: { path: "src/alpha.ts" } }],
        files: [
          { file: "src/alpha.ts", status: "modified", additions: 1, deletions: 1, patch: samplePatch },
          { file: "src/gamma.ts", status: "deleted", deletions: 12 },
          { file: "src/ignored.ts", status: "invalid", patch: "SHOULD_NOT_APPEAR" },
        ],
      },
      output: "done",
    } as unknown as ToolState
    const context = {
      toolName: "execute",
      toolState,
      toolCall: { id: "tool-1", type: "tool", tool: "execute", callID: "call-1", state: toolState },
    } as unknown as ToolSearchTextContext
    const text = executeRenderer.getSearchText?.(context).join("\n") ?? ""
    assert.match(text, /src\/alpha\.ts/)
    assert.match(text, /\+const value = 2/)
    assert.match(text, /src\/gamma\.ts/)
    assert.doesNotMatch(text, /SHOULD_NOT_APPEAR/)
  })
})
