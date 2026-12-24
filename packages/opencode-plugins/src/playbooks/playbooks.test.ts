import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import { describe, it } from "node:test"
import { PLAYBOOK_CONTRACT_URL, renderPlaybookContract } from "../../scripts/export-mission-playbooks"

describe("mission playbooks", () => {
  it("serve CodeNomad's Playbook view exactly what the engine sends", () => {
    assert.equal(
      readFileSync(PLAYBOOK_CONTRACT_URL, "utf8").replace(/\r\n/g, "\n"),
      renderPlaybookContract(),
      "Regenerate with: bun packages/opencode-plugins/scripts/export-mission-playbooks.ts",
    )
  })
})
