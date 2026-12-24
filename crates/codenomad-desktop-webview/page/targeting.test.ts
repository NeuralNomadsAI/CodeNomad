import assert from "node:assert/strict"
import { test } from "node:test"
import { performAction } from "./actions"
import { operationDriver } from "./driver"
import { keyChord } from "./keys"

for (const failure of ["hit-test", "missing hit", "resolve blocker", "missing confirmation", "overlay on hover"]) {
  test(`click never presses an unconfirmed target: ${failure}`, async () => {
    const checkpoint = async () => {}
    const events: string[] = []
    const driver = operationDriver("cdp", async op => {
      switch (op.op) {
        case "resolve":
          if (failure === "resolve blocker" && op.node === 2) throw new Error("Cannot resolve blocker")
          return { handle: `h${op.node}` }
        case "call":
          if (op.function === "receives" && failure === "missing confirmation") return {}
          return { value: op.function === "receives" ? "Overlay" : null }
        case "geometry": return { quads: [[10, 10, 30, 10, 30, 30, 10, 30]] }
        case "viewport": return { width: 100, height: 100 }
        case "hit-test":
          if (failure === "hit-test") throw new Error("Hit test failed")
          if (failure === "missing hit") return {}
          return { node: failure === "overlay on hover" && !events.length ? 1 : 2 }
        case "pointer": events.push(op.event.type)
      }
      return {}
    }, checkpoint)
    const result = await performAction({ driver, checkpoint, markAutomation: false },
      { kind: "click", ref: "e1", backendNodeId: 1 }).catch(error => error)
    assert.ok(!events.includes("mousePressed"), `Unexpected input: ${events.join(", ")}`)
    assert.ok(result instanceof Error)
  })
}

test("Shift on the US number and punctuation rows types the shifted character", () => {
  const events = ["Shift+a", "Shift+1", "Shift+/"].map(chord => keyChord(chord, "win32")[1])
  assert.deepEqual(events.map(event => [event.code, event.key, event.text]),
    [["KeyA", "A", "A"], ["Digit1", "!", "!"], ["Slash", "?", "?"]])
})
