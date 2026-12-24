// Writes the playbook details CodeNomad's server serves to its Playbook view, from playbooks.json.
// Run after editing playbooks.json: bun crates/codenomad-missions/playbooks/export.ts
import { writeFileSync } from "node:fs"
import { exportPlaybookContract } from "./playbooks"

export const PLAYBOOK_CONTRACT_URL = new URL("../../../packages/server-rs/contracts/mission-playbooks-native.json", import.meta.url)
export const renderPlaybookContract = () => `${JSON.stringify(exportPlaybookContract(), null, 2)}\n`

if (import.meta.main) writeFileSync(PLAYBOOK_CONTRACT_URL, renderPlaybookContract())
