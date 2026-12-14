/// <reference path="../docs/panel-scripts/codenomad.d.ts" />
import assert from "node:assert/strict"
import { test } from "node:test"
import { fileURLToPath } from "node:url"
import ts from "typescript"
import type { image } from "@rune/ui"
import { imageReadInputSchema } from "../packages/opencode-plugins/src/opencode/session-pruning/assets-gallery-contract"

test("panel image targets require the same file coordinates as imageRead", () => {
  type Props = Parameters<typeof image>[0]
  const digest = "a".repeat(64), label = "Preview", sessionID = "ses_test"
  const full: Props = { label, target: { digest, messageID: "msg_test", part: 0, index: 1 } }
  // @ts-expect-error A digest alone cannot locate a file in the transcript.
  const incomplete: Props = { label, target: { digest } }
  assert.equal(imageReadInputSchema.safeParse({ sessionID, target: full.target }).success, true)
  assert.equal(imageReadInputSchema.safeParse({ sessionID, target: incomplete.target }).success, false)

  // Bun strips types, so check the same examples with the panel author's compiler.
  const program = ts.createProgram([fileURLToPath(import.meta.url)], {
    strict: true, noEmit: true, skipLibCheck: true, target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ESNext, moduleResolution: ts.ModuleResolutionKind.Bundler, types: ["node"],
  })
  const diagnostics = ts.getPreEmitDiagnostics(program)
  assert.equal(diagnostics.length, 0, ts.formatDiagnostics(diagnostics, ts.createCompilerHost(program.getCompilerOptions())))
})
