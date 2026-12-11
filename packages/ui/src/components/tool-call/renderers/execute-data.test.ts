import assert from "node:assert/strict"
import { describe, it } from "node:test"

import { executeOutputForRender } from "./execute-data"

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
