import { Tool, type Plugin } from "@opencode/plugin/effect"
import { Effect, Schema } from "effect"
import { renderAssignment } from "./playbooks"
import { isBlindMission } from "./runtime-helpers"
import type { MissionRuntimeV3 } from "./runtime"
import {
  MissionControlActionSchema,
  MissionEventConditionV3Schema,
  MissionNodeStatusSchema,
  MissionProfilesV3Schema,
  MissionReportOutcomeSchema,
  MissionTemplateIdSchema,
  MissionTriggerV3Schema,
  publicMission,
} from "./schema"

export const MISSION_TOOL_NAMESPACE = "mission"
export const CODENOMAD_TOOL_NAMESPACE = "codenomad"
export const MISSION_TICK_TOOL_NAME = "mission_tick"
export const MISSION_TICK_PERMISSION = "codenomad_mission_tick"

export const ALL_MISSION_TOOLS = [
  `${MISSION_TOOL_NAMESPACE}_manage`,
  `${MISSION_TOOL_NAMESPACE}_read`,
  `${MISSION_TOOL_NAMESPACE}_task`,
  `${MISSION_TOOL_NAMESPACE}_report`,
] as const
export const TASK_HIDDEN_MISSION_TOOLS = [
  `${MISSION_TOOL_NAMESPACE}_manage`,
  `${MISSION_TOOL_NAMESPACE}_task`,
] as const
export const ORDINARY_HIDDEN_MISSION_TOOLS = [
  `${MISSION_TOOL_NAMESPACE}_task`,
  `${MISSION_TOOL_NAMESPACE}_report`,
] as const
export const DESCENDANT_HIDDEN_MISSION_TOOLS = [
  `${MISSION_TOOL_NAMESPACE}_manage`,
  `${MISSION_TOOL_NAMESPACE}_task`,
  `${MISSION_TOOL_NAMESPACE}_report`,
] as const

const ManageScheduleInputSchema = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  kind: Schema.Literals(["mission", "prompt"]),
  enabled: Schema.Boolean,
  trigger: MissionTriggerV3Schema,
  prompt: Schema.optionalKey(Schema.String),
  conditions: Schema.optionalKey(Schema.Array(MissionEventConditionV3Schema)),
})

const ManageInputSchema = Schema.Struct({
  scheduleEnabled: Schema.optionalKey(Schema.Boolean),
  tokenBudget: Schema.optionalKey(Schema.Number),
  action: Schema.Literals(["create", "update", "control"]),
  missionID: Schema.optionalKey(Schema.String),
  parentID: Schema.optionalKey(Schema.NullOr(Schema.String)),
  title: Schema.optionalKey(Schema.String),
  objective: Schema.optionalKey(Schema.String),
  notes: Schema.optionalKey(Schema.String),
  template: Schema.optionalKey(MissionTemplateIdSchema),
  schedules: Schema.optionalKey(Schema.Array(ManageScheduleInputSchema)),
  profiles: Schema.optionalKey(MissionProfilesV3Schema),
  sessionID: Schema.optionalKey(Schema.String),
  start: Schema.optionalKey(Schema.Boolean),
  expectedRevision: Schema.optionalKey(Schema.Number),
  controlAction: Schema.optionalKey(MissionControlActionSchema),
  deleteSessions: Schema.optionalKey(Schema.Boolean),
})

const ReadInputSchema = Schema.Struct({
  missionID: Schema.optionalKey(Schema.String),
})

const TaskInputSchema = Schema.Struct({
  action: Schema.Literals(["create", "update", "interrupt"]),
  missionID: Schema.optionalKey(Schema.String),
  key: Schema.String,
  title: Schema.optionalKey(Schema.String),
  brief: Schema.optionalKey(Schema.String),
  role: Schema.optionalKey(Schema.String),
  blockedBy: Schema.optionalKey(Schema.Array(Schema.String)),
  status: Schema.optionalKey(MissionNodeStatusSchema),
  sessionID: Schema.optionalKey(Schema.String),
  summary: Schema.optionalKey(Schema.String),
})

const ReportInputSchema = Schema.Struct({
  missionID: Schema.optionalKey(Schema.String),
  taskKey: Schema.optionalKey(Schema.String),
  waitForChildren: Schema.optionalKey(Schema.Boolean),
  outcome: MissionReportOutcomeSchema,
  summary: Schema.String,
  evidence: Schema.optionalKey(Schema.Array(Schema.String)),
  next: Schema.optionalKey(Schema.Array(Schema.String)),
  /** The role's structured deliverable, shaped as its playbook report contract asks. */
  artifact: Schema.optionalKey(Schema.Unknown),
})

const TickInputSchema = Schema.Struct({
  missionID: Schema.String,
  scheduleID: Schema.String,
  generation: Schema.optionalKey(Schema.Number),
})

function wrapTool<T>(work: () => Promise<T>): Effect.Effect<Tool.Result, Tool.Error> {
  return Effect.tryPromise({
    try: async () => ({ content: JSON.stringify(await work(), null, 2) }),
    catch: error =>
      new Tool.Error({
        message: error instanceof Error ? error.message : String(error),
      }),
  })
}

export function registerMissionsV3Tools(ctx: Plugin.Context, runtime: MissionRuntimeV3) {
  return ctx.tool.transform(editor => {
    editor.namespace({
      name: MISSION_TOOL_NAMESPACE,
      description: "Create, inspect, and coordinate CodeNomad Missions, sub-Missions, tasks, schedules, and reports.",
    })

    // 1. mission.manage (Code Mode: tools.mission.manage)
    editor.add({
      name: "manage",
      description:
        "Create, update, or control a Mission or child sub-Mission. On create, parentID defaults to the caller's Mission (pass parentID: null for an independent root), and sessionID adopts an unowned project root conversation. On update, parentID attaches, reparents, or detaches (null) an existing Mission.",
      input: ManageInputSchema,
      options: { namespace: MISSION_TOOL_NAMESPACE, codemode: true },
      execute: (input, toolCtx) =>
        wrapTool(async () => {
          const caller = await runtime.resolveSessionContext(toolCtx.sessionID)
          if (caller.role === "task" || caller.role === "descendant") {
            throw new Error("tools.mission.manage is not allowed from a task worker or Mission subagent session")
          }
          if (input.schedules?.some(s => (s as { kind?: string }).kind === "shell")) {
            throw new Error("Shell schedules are not allowed via tools.mission.manage")
          }
          const callerMissionID = caller.role === "coordinator" ? caller.missionID : undefined
          if (input.action === "create") {
            if (!input.title || !input.objective) {
              throw new Error("tools.mission.manage(create) requires title and objective")
            }
            const resolvedParentID =
              input.parentID !== undefined ? input.parentID : (callerMissionID ?? null)
            return publicMission(await runtime.createMission({
              ...(input.tokenBudget !== undefined ? { tokenBudget: input.tokenBudget } : {}),
              parentID: resolvedParentID,
              title: input.title,
              objective: input.objective,
              ...(input.notes !== undefined ? { notes: input.notes } : {}),
              ...(input.template !== undefined ? { template: input.template } : {}),
              ...(input.schedules !== undefined ? { schedules: input.schedules } : {}),
              ...(input.profiles !== undefined ? { profiles: input.profiles } : {}),
              ...(input.sessionID !== undefined ? { sessionID: input.sessionID } : {}),
              ...(input.start !== undefined ? { start: input.start } : {}),
            }))
          }
          const targetID = input.missionID ?? callerMissionID
          if (!targetID) throw new Error("missionID is required outside a Mission session")
          if (input.action === "update") {
            return publicMission(await runtime.updateMission({
              missionID: targetID,
              ...(input.scheduleEnabled !== undefined ? { scheduleEnabled: input.scheduleEnabled } : {}),
              ...(input.expectedRevision !== undefined ? { expectedRevision: input.expectedRevision } : {}),
              ...(input.parentID !== undefined ? { parentID: input.parentID } : {}),
              ...(input.title !== undefined ? { title: input.title } : {}),
              ...(input.objective !== undefined ? { objective: input.objective } : {}),
              ...(input.notes !== undefined ? { notes: input.notes } : {}),
              ...(input.template !== undefined ? { template: input.template } : {}),
              ...(input.schedules !== undefined ? { schedules: input.schedules } : {}),
              ...(input.profiles !== undefined ? { profiles: input.profiles } : {}),
            }))
          }
          if (!input.controlAction) {
            throw new Error("tools.mission.manage(control) requires controlAction")
          }
          const result = await runtime.controlMission(targetID, input.controlAction, {
            expectedRevision: input.expectedRevision, deleteSessions: input.deleteSessions,
          })
          return result.mission ? { ...result, mission: publicMission(result.mission) } : result
        }),
    })

    // 2. mission.read (Code Mode: tools.mission.read)
    editor.add({
      name: "read",
      description:
        "Inspect the current Mission (or any missionID in the project) with computed tree rollups, schedules, runs, and recent reports.",
      input: ReadInputSchema,
      options: { namespace: MISSION_TOOL_NAMESPACE, codemode: true },
      execute: (input, toolCtx) =>
        wrapTool(async () => {
          const caller = await runtime.resolveSessionContext(toolCtx.sessionID)
          // Compare's runs and blind judge must not see the Mission (objective, models): only its coordinator reads it.
          if ((caller.role === "task" || caller.role === "descendant") && caller.missionID) {
            const own = (await runtime.readTree(caller.missionID)).mission
            if (own && isBlindMission(own)) throw new Error("tools.mission.read is not available to Compare tasks")
          }
          const result = await runtime.readTree(input.missionID ?? caller.missionID, toolCtx.sessionID)
          return { ...result, mission: result.mission && publicMission(result.mission), tree: result.tree.map(publicMission) }
        }),
    })

    // 3. mission.task (Code Mode: tools.mission.task)
    editor.add({
      name: "task",
      description: "Create, update, or interrupt a task node inside the current or specified Mission.",
      input: TaskInputSchema,
      options: { namespace: MISSION_TOOL_NAMESPACE, codemode: true },
      execute: (input, toolCtx) =>
        wrapTool(async () => {
          const caller = await runtime.resolveSessionContext(toolCtx.sessionID)
          if (caller.role !== "coordinator") {
            throw new Error("tools.mission.task is only allowed from a Mission coordinator session")
          }
          const missionID = input.missionID ?? caller.missionID
          if (!missionID) throw new Error("missionID is required outside a Mission session")
          const mission = publicMission(await runtime.manageTask({
            missionID,
            action: input.action,
            key: input.key,
            ...(input.title !== undefined ? { title: input.title } : {}),
            ...(input.brief !== undefined ? { brief: input.brief } : {}),
            ...(input.role !== undefined ? { role: input.role } : {}),
            ...(input.blockedBy !== undefined ? { blockedBy: input.blockedBy } : {}),
            ...(input.status !== undefined ? { status: input.status } : {}),
            ...(input.sessionID !== undefined ? { sessionID: input.sessionID } : {}),
            ...(input.summary !== undefined ? { summary: input.summary } : {}),
          }))
          // An open task comes back with the text its subagent must receive: role contract, deliverable, safety.
          const node = mission.nodes.find(n => n.kind === "task" && n.key === input.key)
          const open = node && node.status !== "completed" && node.status !== "cancelled" && node.status !== "failed"
          return open
            ? {
                mission,
                assignment: renderAssignment(mission.template, node.role ?? "specialist", {
                  missionID: mission.id, objective: mission.objective, taskKey: node.key, title: node.title,
                  brief: node.brief, blockedBy: node.blockedBy,
                }),
              }
            : { mission }
        }),
    })

    // 4. mission.report (Code Mode: tools.mission.report)
    editor.add({
      name: "report",
      description:
        "Report a task or Mission outcome. A coordinator can request waitForChildren on Mission progress. End the turn if waitingForChildren is true.",
      input: ReportInputSchema,
      options: { namespace: MISSION_TOOL_NAMESPACE, codemode: true },
      execute: (input, toolCtx) =>
        wrapTool(async () => {
          const caller = await runtime.resolveSessionContext(toolCtx.sessionID)
          if (caller.role !== "coordinator" && caller.role !== "task") {
            throw new Error("tools.mission.report is only allowed from a Mission coordinator or assigned task worker session")
          }
          if (caller.role === "task") {
            if (input.waitForChildren) throw new Error("Only the coordinator can wait for sub-Missions")
            if (input.missionID !== undefined && input.missionID !== caller.missionID) {
              throw new Error("Task worker sessions can only report on their assigned Mission")
            }
            if (input.taskKey !== undefined && input.taskKey !== caller.taskKey) {
              throw new Error("Task worker sessions can only report on their assigned task")
            }
            // A task gets a receipt only: the Mission document (objective, models) stays with the coordinator.
            const { report } = await runtime.report({
              callerSessionID: toolCtx.sessionID,
              missionID: caller.missionID,
              taskKey: caller.taskKey,
              workerTaskID: caller.taskID,
              workerOrder: caller.workerOrder,
              outcome: input.outcome,
              summary: input.summary,
              ...(input.evidence !== undefined ? { evidence: input.evidence } : {}),
              ...(input.next !== undefined ? { next: input.next } : {}),
              ...(input.artifact !== undefined ? { artifact: input.artifact } : {}),
            })
            return { report }
          }
          const result = await runtime.report({
            callerSessionID: toolCtx.sessionID,
            waitForChildren: input.waitForChildren,
            ...(input.missionID !== undefined ? { missionID: input.missionID } : {}),
            ...(input.taskKey !== undefined ? { taskKey: input.taskKey } : {}),
            outcome: input.outcome,
            summary: input.summary,
            ...(input.evidence !== undefined ? { evidence: input.evidence } : {}),
            ...(input.next !== undefined ? { next: input.next } : {}),
            ...(input.artifact !== undefined ? { artifact: input.artifact } : {}),
          })
          return { ...result, mission: publicMission(result.mission),
            ...(input.waitForChildren ? { waitingForChildren: result.mission.autonomy
              ? result.mission.autonomy.phase === "children"
              : !!result.mission.goal?.childWait && !result.mission.goal.childWait.interrupted } : {}) }
        }),
    })

    // 5. Internal Code Mode tick tool: codenomad.mission_tick
    editor.add({
      name: MISSION_TICK_TOOL_NAME,
      description: "Internal CodeNomad Mission schedule tick invoked by OpenCode Automations.",
      input: TickInputSchema,
      options: {
        namespace: CODENOMAD_TOOL_NAMESPACE,
        codemode: true,
        permission: MISSION_TICK_PERMISSION,
      },
      execute: (input, toolCtx) => wrapTool(() => runtime.handleScheduleTick(input.missionID, input.scheduleID, {
        sessionID: toolCtx.sessionID, automation: toolCtx.automation, generation: input.generation,
      })),
    })
  })
}
