// Run alone with the pinned Bun. The verifier and packaging commands never leave this process.
import { afterAll, expect, mock, spyOn, test } from "bun:test"
import path from "node:path"

const argv = process.argv
const output = spyOn(console, "log").mockImplementation(() => {})
let current, requested
mock.module("node:child_process", () => ({
  execFileSync(command, args) {
    if (command === "mock-verifier" && args[0] === "status") return `{"serial":${current},"key":"fixture"}`
    if (command === path.resolve("mock-binary") && args[0] === "--version") return "2.0.0"
    if (command === "pwsh" || command === "bash") {
      requested = command === "pwsh" ? args[args.indexOf("-Serial") + 1] : args[7]
      return "mock-release"
    }
    throw new Error(`Unexpected external command: ${command}`)
  },
}))
afterAll(() => {
  process.argv = argv
  mock.restore()
})

const max = (1n << 64n) - 1n
for (const serial of [42n, 9007199254740992n, 9007199254740993n, max - 1n, max]) {
  test(`next-release handles serial ${serial} exactly`, async () => {
    current = serial
    requested = undefined
    process.argv = ["bun", "next-release.mjs", "--trust", "mock-trust", "--binary", "mock-binary",
      "--plugins", "mock-plugins", "--out", "mock-out", "--tool", "mock-verifier", "--key", "mock-key"]
    const result = import(`../next-release.mjs?serial=${serial}`)
    if (serial === max) {
      await expect(result).rejects.toThrow(/serial/)
      expect(requested).toBeUndefined()
      return
    }
    await result
    expect(requested).toBe(String(serial + 1n))
    expect(output.mock.lastCall[0]).toContain(`"serial":${requested},`)
  })
}
