/**
 * Task tracks: the "type of work" every NomadWorks task file carries in its `track:` frontmatter.
 *
 * Single source for the allowed values, for which agent a track goes to by default, and for the
 * acceptance criteria a deep research task starts with. The agent itself is
 * `.opencode/agent/deep_research.md`; it works from the criteria written here.
 */

export const TASK_TRACKS = ["implementation", "investigation", "spec", "deep_research"] as const

export type TaskTrack = (typeof TASK_TRACKS)[number]

export const TASK_TRACK_DESCRIPTION =
  "Type of work: implementation (code/tests), investigation (debug or look into this codebase), spec (requirements), deep_research (multi-source web and codebase research that ends in a cited report)"

/** The agent that owns the `deep_research` track. */
export const DEEP_RESEARCH_AGENT = "deep_research"

const DEFAULT_AGENT = "developer"

/**
 * Settles a task's track and agent, each of which implies the other when only one is given: the
 * deep_research track goes to the research agent, and a task for that agent is deep research.
 *
 * Input comes from sockets and from models, and the track is written into YAML, so an unknown
 * value is refused rather than saved or silently turned into implementation work.
 */
export function resolveTaskRouting(input: { track?: unknown; agentType?: string }): { track: TaskTrack; agentType: string } {
  const agentType = input.agentType?.trim()
  const track = parseTrack(input.track) ?? (agentType === DEEP_RESEARCH_AGENT ? "deep_research" : "implementation")
  return { track, agentType: agentType || (track === "deep_research" ? DEEP_RESEARCH_AGENT : DEFAULT_AGENT) }
}

function parseTrack(raw: unknown): TaskTrack | undefined {
  if (raw === undefined || raw === null || raw === "") return undefined
  const known = TASK_TRACKS.find((track) => track === raw)
  if (!known) throw new Error(`Unknown task track ${JSON.stringify(raw)}. Use one of: ${TASK_TRACKS.join(", ")}`)
  return known
}

/** What a deep research task must deliver. `taskId` names the evidence folder the bridge reads at completion. */
export function deepResearchCriteria(taskId: string): string[] {
  return [
    `The report is saved at evidences/${taskId}/SUMMARY.md and answers the question in its opening paragraph`,
    "Every factual claim cites a source that was opened, listed with its URL (or file path and line) and date",
    "Key findings rest on at least two independent sources, or are marked as single-source",
    "Established facts, emerging claims and the agent's own inference are told apart",
    "Conflicting evidence, gaps and anything that could not be verified are listed",
  ]
}
