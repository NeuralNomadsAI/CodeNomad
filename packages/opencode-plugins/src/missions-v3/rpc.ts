import { Rpc, type Plugin } from "@opencode/plugin/effect"
import { Effect, Schema } from "effect"
import { MissionPlaybookSchema, listPlaybooks } from "./playbooks"
import type { MissionChangedEvent, MissionRuntimeV3 } from "./runtime"
import {
  MissionControlActionSchema,
  MissionDocV3Schema,
  MissionProfilesV3Schema,
  MissionScheduleV3Schema,
  MissionTemplateIdSchema,
  MissionTreeRollupSchema,
} from "./schema"
import { MissionStoreError } from "./store"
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
  expectedRevision: Schema.optionalKey(Schema.Number),
  parentID: Schema.optionalKey(Schema.NullOr(Schema.String)),
  title: Schema.optionalKey(Schema.String),
  objective: Schema.optionalKey(Schema.String),
  notes: Schema.optionalKey(Schema.String),
  template: Schema.optionalKey(MissionTemplateIdSchema),
  schedules: Schema.optionalKey(Schema.Array(MissionScheduleV3Schema)),
  profiles: Schema.optionalKey(MissionProfilesV3Schema),
})

const ControlInputSchema = Schema.Struct({
  missionID: Schema.String,
  action: MissionControlActionSchema,
  deleteSessions: Schema.optionalKey(Schema.Boolean),
})
const ControlOutputSchema = Schema.Struct({
  affectedIDs: Schema.Array(Schema.String),
  mission: Schema.optionalKey(MissionDocV3Schema),
})

const DeleteInputSchema = Schema.Struct({
  missionID: Schema.String,
  deleteSessions: Schema.optionalKey(Schema.Boolean),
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
    document: { input: GetInputSchema, output: Schema.Struct({ mission: MissionDocV3Schema }), errors: missionErrors },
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
): Effect.Effect<A, E> {
  return Effect.tryPromise({
    try: work,
    catch: error => {
      if (error instanceof MissionStoreError) {
        return errorFactory("mission.error", error.message, { code: error.code })
      }
      return errorFactory("mission.error", error instanceof Error ? error.message : String(error), {
        code: "internal",
      })
    },
  })
}

export function registerMissionsV3Rpc(ctx: Plugin.Context, runtime: MissionRuntimeV3) {
  return ctx.rpc.register(CODENOMAD_MISSIONS_V3_RPC, {
    inventory: input => Effect.promise(async () => inventory(await runtime.store.list(), input)),
    document: (input, call) =>
      runWithErrors(async () => {
        const mission = await runtime.store.get(input.missionID)
        if (!mission) throw new MissionStoreError("not-found", `Mission ${input.missionID} not found`)
        return { mission }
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
    update: (input, call) =>
      runWithErrors(() => runtime.updateMission(input), call.error),
    control: (input, call) =>
      runWithErrors(
        () => runtime.controlMission(input.missionID, input.action, {
          ...(input.deleteSessions !== undefined ? { deleteSessions: input.deleteSessions } : {}),
        }),
        call.error,
      ),
    delete: (input, call) =>
      runWithErrors(async () => {
        const res = await runtime.controlMission(input.missionID, "delete", {
          ...(input.deleteSessions !== undefined ? { deleteSessions: input.deleteSessions } : {}),
        })
        return { affectedIDs: res.affectedIDs }
      }, call.error),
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
