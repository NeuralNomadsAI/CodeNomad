import { Rpc, type Plugin } from "@opencode/plugin/effect"
import { createHash } from "node:crypto"
import { Effect, Schema } from "effect"
import { MissionPlaybookSchema, listPlaybooks } from "./playbooks"
import type { MissionChangedEvent, MissionRuntimeV3 } from "./runtime"
import {
  MissionControlActionSchema,
  MissionDocV3Schema,
  type MissionDocV3,
  MissionProfilesV3Schema,
  MissionScheduleV3Schema,
  MissionTemplateIdSchema,
  MissionTreeRollupSchema,
  publicMission,
  stableToken,
} from "./schema"
import { MissionRevisionConflict, MissionStoreError } from "./store"
import { inventory, InventoryInput, InventoryOutput } from "./inventory"

export const CODENOMAD_MISSIONS_V3_RPC_ID = "codenomad.missions" as const

const MissionErrorDataSchema = Schema.Struct({
  code: Schema.String,
})

const MissionChangedSchema = Schema.Struct({
  missionID: Schema.String,
  rootID: Schema.String,
  revision: Schema.Number,
})

const MissionListItemSchema = Schema.Struct({
  mission: MissionDocV3Schema,
  rollup: MissionTreeRollupSchema,
})

const ListInputSchema = Schema.Struct({})
const ListOutputSchema = Schema.Struct({
  missions: Schema.Array(MissionListItemSchema),
})

const GetInputSchema = Schema.Struct({
  missionID: Schema.String,
})
const compact = Schema.optionalKey(Schema.Boolean)
const DocumentInput = Schema.Struct({
  ...GetInputSchema.fields, compact,
  panel: Schema.optionalKey(Schema.Boolean),
  briefKey: Schema.optionalKey(Schema.String),
})
const DocumentOutput = Schema.Struct({
  mission: Schema.Struct({ ...MissionDocV3Schema.fields, stopPending: Schema.optionalKey(Schema.Boolean) }),
  briefs: Schema.optionalKey(Schema.Array(Schema.Struct({ characters: Schema.Number, digest: Schema.String }))),
})

// Keep the full document for native callers. Compatibility controls need identities and counts only.
function receipt(doc: MissionDocV3): MissionDocV3 {
  return {
    ...doc, reports: [],
    nodes: doc.nodes.map(({ summary: _, ...node }) => ({ ...node, brief: "" })),
    runs: doc.runs.map(({ summary: _, ...run }) => run),
    schedules: doc.schedules.map(({ checkpoints: _, ...schedule }) => schedule),
  }
}

function documentView(doc: MissionDocV3, input: typeof DocumentInput.Type): typeof DocumentOutput.Type {
  if (input.compact) return { mission: receipt(doc) }
  if (!input.panel) return { mission: doc }
  const mission = publicMission(doc)
  // The pending header only needs the interruption state, not the native goal or run history.
  const visible = "stopPending" in mission ? pendingHeader(mission) : mission
  const { briefKey } = input
  let removed = 0
  const nodes = doc.nodes.map(node => {
    // Rust validates the projected task key again before returning content.
    const selected = briefKey === node.key || (briefKey?.startsWith("v3-") && briefKey === `v3-${stableToken(node.key, 61)}`)
    if (selected || !node.brief) return node
    removed += node.brief.length
    return { ...node, brief: "" }
  })
  // A JSON brief costs at least one byte per UTF-16 unit. The array wrapper costs
  // 12 bytes and each descriptor (43-byte digest, safe integer, comma) at most 87.
  if (removed <= 12 + 87 * nodes.length) return { mission: visible }
  return {
    mission: { ...visible, nodes },
    briefs: doc.nodes.map(({ brief }) => ({
      characters: brief.length, digest: createHash("sha256").update(brief, "utf16le").digest("base64url"),
    })),
  }
}

function pendingHeader({ goal: _, ...doc }: MissionDocV3) {
  return { ...doc, stopPending: true, runs: [], schedules: [] }
}
const GetOutputSchema = Schema.Struct({
  mission: MissionDocV3Schema,
  tree: Schema.Array(MissionDocV3Schema),
  rollup: MissionTreeRollupSchema,
})

const CreateInputSchema = Schema.Struct({
  tokenBudget: Schema.optionalKey(Schema.Number),
  parentID: Schema.optionalKey(Schema.NullOr(Schema.String)),
  title: Schema.String,
  objective: Schema.String,
  notes: Schema.optionalKey(Schema.String),
  template: Schema.optionalKey(MissionTemplateIdSchema),
  schedules: Schema.optionalKey(Schema.Array(MissionScheduleV3Schema)),
  profiles: Schema.optionalKey(MissionProfilesV3Schema),
  sessionID: Schema.optionalKey(Schema.String),
  start: Schema.optionalKey(Schema.Boolean),
  autoReport: Schema.optionalKey(Schema.Boolean),
})

const UpdateInputSchema = Schema.Struct({
  scheduleEnabled: Schema.optionalKey(Schema.Boolean),
  missionID: Schema.String,
  compact,
  expectedRevision: Schema.optionalKey(Schema.Number),
  parentID: Schema.optionalKey(Schema.NullOr(Schema.String)),
  title: Schema.optionalKey(Schema.String),
  objective: Schema.optionalKey(Schema.String),
  notes: Schema.optionalKey(Schema.String),
  template: Schema.optionalKey(MissionTemplateIdSchema),
  schedules: Schema.optionalKey(Schema.Array(MissionScheduleV3Schema)),
  profiles: Schema.optionalKey(MissionProfilesV3Schema),
})

const DeleteInputSchema = Schema.Struct({
  missionID: Schema.String,
  expectedRevision: Schema.optionalKey(Schema.Number),
  deleteSessions: Schema.optionalKey(Schema.Boolean),
  deleteManagedSessions: Schema.optionalKey(Schema.Boolean),
})
const ControlInputSchema = Schema.Struct({
  ...DeleteInputSchema.fields,
  compact,
  action: MissionControlActionSchema,
  graceful: Schema.optionalKey(Schema.Boolean),
})
const ControlOutputSchema = Schema.Struct({
  affectedIDs: Schema.Array(Schema.String),
  mission: Schema.optionalKey(MissionDocV3Schema),
})

const DeleteOutputSchema = Schema.Struct({
  affectedIDs: Schema.Array(Schema.String),
})

const PlaybooksInputSchema = Schema.Struct({})
const PlaybooksOutputSchema = Schema.Struct({
  playbooks: Schema.Array(MissionPlaybookSchema),
})

const missionErrors = {
  "mission.error": MissionErrorDataSchema,
} as const

export const CODENOMAD_MISSIONS_V3_RPC = Rpc.define({
  id: CODENOMAD_MISSIONS_V3_RPC_ID,
  methods: {
    inventory: { input: InventoryInput, output: InventoryOutput },
    document: { input: DocumentInput, output: DocumentOutput, errors: missionErrors },
    list: { input: ListInputSchema, output: ListOutputSchema },
    get: { input: GetInputSchema, output: GetOutputSchema, errors: missionErrors },
    create: { input: CreateInputSchema, output: MissionDocV3Schema, errors: missionErrors },
    update: { input: UpdateInputSchema, output: MissionDocV3Schema, errors: missionErrors },
    control: { input: ControlInputSchema, output: ControlOutputSchema, errors: missionErrors },
    delete: { input: DeleteInputSchema, output: DeleteOutputSchema, errors: missionErrors },
    playbooks: { input: PlaybooksInputSchema, output: PlaybooksOutputSchema },
  },
  events: {
    changed: { schema: MissionChangedSchema },
  },
})

function runWithErrors<A, E>(
  work: () => Promise<A>,
  errorFactory: (type: "mission.error", message: string, data: { readonly code: string }) => E,
  control?: { readonly missionID: string; readonly expectedRevision?: number },
): Effect.Effect<A, E> {
  return Effect.tryPromise({
    try: work,
    catch: error => {
      if (error instanceof MissionStoreError) {
        const stale = error instanceof MissionRevisionConflict && error.missionID === control?.missionID
          && error.expectedRevision === control.expectedRevision
        return errorFactory("mission.error", error.message, { code: stale ? "revision-conflict" : error.code })
      }
      return errorFactory("mission.error", error instanceof Error ? error.message : String(error), {
        code: "internal",
      })
    },
  })
}

export function registerMissionsV3Rpc(ctx: Plugin.Context, runtime: MissionRuntimeV3) {
  return ctx.rpc.register(CODENOMAD_MISSIONS_V3_RPC, {
    inventory: input => Effect.promise(async () => {
      if (input.missionID === undefined) return inventory(await runtime.store.list(), input)
      const doc = await runtime.store.get(input.missionID)
      return inventory(doc ? [doc] : [], input)
    }),
    document: (input, call) =>
      runWithErrors(async () => {
        const mission = await runtime.readDocument(input.missionID, input.compact)
        if (!mission) throw new MissionStoreError("not-found", `Mission ${input.missionID} not found`)
        return documentView(mission, input)
      }, call.error),
    list: () =>
      Effect.promise(async () => ({ missions: await runtime.listWithRollups() })),
    get: (input, call) =>
      runWithErrors(async () => {
        const result = await runtime.readTree(input.missionID)
        if (!result.mission || !result.rollup) {
          throw new MissionStoreError("not-found", `Mission ${input.missionID} not found`)
        }
        return { mission: result.mission, tree: result.tree, rollup: result.rollup }
      }, call.error),
    create: (input, call) =>
      runWithErrors(() => runtime.createMission(input), call.error),
    update: ({ compact, ...input }, call) =>
      runWithErrors(async () => {
        const doc = await runtime.updateMission(input)
        return compact ? receipt(doc) : doc
      }, call.error),
    control: (input, call) =>
      runWithErrors(async () => {
        const result = await runtime.controlMission(input.missionID, input.action, input)
        return input.compact && result.mission ? { ...result, mission: receipt(result.mission) } : result
      }, call.error, input),
    delete: (input, call) =>
      runWithErrors(async () => {
        const res = await runtime.controlMission(input.missionID, "delete", input)
        return { affectedIDs: res.affectedIDs }
      }, call.error, input),
    playbooks: () =>
      Effect.succeed({ playbooks: listPlaybooks() }),
  })
}

export function emitMissionChanged(
  registration: { readonly events: { readonly emit: (name: "changed", data: MissionChangedEvent) => Effect.Effect<void, unknown> } },
  event: MissionChangedEvent,
): void {
  void Effect.runPromise(registration.events.emit("changed", event).pipe(Effect.catch(() => Effect.void)))
}
