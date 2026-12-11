import { Schema } from "effect"
import type { MissionTemplateId } from "./schema"

export const MissionPlaybookSchema = Schema.Struct({
  id: Schema.Literals(["custom", "debug", "wayfinder", "delivery", "compare"]),
  name: Schema.String,
  summary: Schema.String,
  roles: Schema.Array(Schema.String),
  guidance: Schema.Array(Schema.String),
})
export type MissionPlaybook = typeof MissionPlaybookSchema.Type

export const PLAYBOOKS: Readonly<Record<MissionTemplateId, MissionPlaybook>> = Object.freeze({
  custom: {
    id: "custom",
    name: "Custom",
    summary: "General-purpose recursive Mission for coordinating tasks, schedules, and sub-Missions.",
    roles: ["specialist"],
    guidance: [
      "Break large objectives into small, verifiable task nodes (`tools.mission.task`) or autonomous child sub-Missions (`tools.mission.manage`).",
      "Express real prerequisites with `blockedBy` and run independent work in parallel.",
      "Close out every task or pass with `tools.mission.report` containing concrete evidence and clear next steps.",
    ],
  },
  debug: {
    id: "debug",
    name: "Debug",
    summary: "Reproduce a defect, isolate its root cause, land the minimal fix, and verify independently.",
    roles: ["review-standards", "review-spec", "validator", "diagnostician", "implementer", "resolver"],
    guidance: [
      "Start with a reliable reproduction or failing test before editing production code.",
      "Form explicit hypotheses and narrow the fault to a root cause rather than patching symptoms.",
      "Delegate an independent verification pass on the fix and capture exact command output in `tools.mission.report` evidence.",
    ],
  },
  wayfinder: {
    id: "wayfinder",
    name: "Wayfinder",
    summary: "Resolve high-uncertainty planning maps through bounded decision nodes and parallel frontier research.",
    roles: ["cartographer", "research", "prototype", "grilling", "decision"],
    guidance: [
      "Model open questions and design decisions as bounded nodes; launch independent frontier inquiries in parallel.",
      "Record trade-offs, verified constraints, and recommendations in each `tools.mission.report`.",
      "Flag decisions requiring human input with outcome `blocked` and concise options rather than guessing.",
    ],
  },
  delivery: {
    id: "delivery",
    name: "Delivery",
    summary: "Ship a well-scoped feature or refactor in cohesive vertical slices with continuous verification.",
    roles: ["business-analyst", "technical-architect", "tech-lead", "developer", "qa-engineer", "ui-ux-designer"],
    guidance: [
      "Sequence contract/schema changes first, then fan out independent implementation and test slices.",
      "Keep diffs focused and verify typecheck, unit tests, and integration checks before reporting completion.",
      "Spawn child sub-Missions (`tools.mission.manage`) for substantial subsystems that warrant their own plan or schedule.",
    ],
  },
  compare: {
    id: "compare",
    name: "Compare",
    summary: "Evaluate alternative designs or implementations in parallel against explicit rubric criteria.",
    roles: ["model-a", "model-b", "comparator"],
    guidance: [
      "Give the model-a and model-b nodes the exact same contract, constraints, and acceptance checks.",
      "Run both model tasks concurrently in isolated workspaces/branches whenever edits are involved.",
      "Use a dedicated comparator task blocked by both models to score results and recommend a winner with evidence.",
    ],
  },
})

export function getPlaybook(template: MissionTemplateId): MissionPlaybook {
  return PLAYBOOKS[template]
}

export function listPlaybooks(): MissionPlaybook[] {
  return Object.values(PLAYBOOKS)
}

export function formatPlaybookHint(template: MissionTemplateId): string {
  const playbook = PLAYBOOKS[template]
  const roles = playbook.roles.join(", ")
  const bullets = playbook.guidance.map(line => `- ${line}`).join("\n")
  return `Playbook: ${playbook.name} (roles: ${roles})\n${bullets}`
}
