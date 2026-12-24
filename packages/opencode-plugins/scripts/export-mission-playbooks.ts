// Writes the playbook details CodeNomad's server serves to its Playbook view, from the engine's ../src/playbooks/playbooks.json.
// Run after editing playbooks.json: bun packages/opencode-plugins/scripts/export-mission-playbooks.ts
import { writeFileSync } from "node:fs"
import { exportPlaybookContract } from "../src/playbooks/playbooks"

export const PLAYBOOK_CONTRACT_URL = new URL("../../server-rs/contracts/mission-playbooks-native.json", import.meta.url)
export const renderPlaybookContract = () => `${JSON.stringify(exportPlaybookContract(), null, 2)}\n`

if (import.meta.main) writeFileSync(PLAYBOOK_CONTRACT_URL, renderPlaybookContract())
