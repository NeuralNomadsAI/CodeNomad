import { describe, expect, it } from "bun:test"
import { destructiveVoiceRefusal, isDestructiveVoiceTool } from "../voice-tool-guard"

describe("voice-tool-guard", () => {
  it("flags destructive tools when opt-in is off", () => {
    expect(isDestructiveVoiceTool("git_commit_push")).toBe(true)
    expect(isDestructiveVoiceTool("investigate_codebase")).toBe(false)
  })

  it("returns a refusal message naming the tool", () => {
    expect(destructiveVoiceRefusal("trigger_deploy")).toContain("trigger_deploy")
  })
})