import { controlResumeAdmissionID } from "./receipt-identity"

export function missionActorResumeInput(missionID: string, operationID: string, sessionID: string, coordinatorID: string, interrupted = "") {
  return { sessionID, id: controlResumeAdmissionID(operationID, sessionID),
    text: sessionID === coordinatorID
      ? `Start or resume existing mission ${missionID}. Inspect its map and playbook, use saved results, and continue coordination autonomously. Do not create a replacement mission. Resume existing queued assignments rather than duplicate them.${interrupted}`
      : `Resume your interrupted assignments in existing mission ${missionID}. Inspect the mission map and your transcript first; continue unfinished work without repeating completed actions, then report normally.`,
    description: "CodeNomad mission start/resume", delivery: "queue" as const, resume: true as const,
    metadata: { "codenomad.mission": { version: 1, missionID, kind: "lifecycle", operationID } } }
}
