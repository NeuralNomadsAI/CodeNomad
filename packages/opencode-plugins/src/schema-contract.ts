import { Cause, Exit, Schema, type StandardSchema } from "effect"

export type DeepMutable<T> =
  T extends ReadonlyArray<infer U> ? Array<DeepMutable<U>> :
  T extends Record<string, unknown> ? { -readonly [K in keyof T]: DeepMutable<T[K]> } :
  T

export interface ContractSchema<Out, In = Out, S extends Schema.Codec<any, any> = Schema.Codec<any, any>>
  extends StandardSchema.StandardSchemaV1<In, Out> {
  readonly schema: S
  parse(value: unknown): Out
  safeParse(value: unknown): { readonly success: true; readonly data: Out } | { readonly success: false; readonly error: Error }
}

export type ContractOutput<S> = S extends ContractSchema<infer Out, any, any> ? Out : never

const STRICT_PARSE_OPTIONS = { onExcessProperty: "error" } as const

/**
 * Wraps an Effect Schema into a strict StandardSchemaV1 + `.parse`/`.safeParse` contract.
 * Exposing a plain StandardSchemaV1 object (not an Effect Schema AST) ensures OpenCode's
 * RPC runtime always invokes `~standard.validate` with the configured `onExcessProperty`.
 */
export function contractSchema<S extends Schema.Codec<any, any>>(
  schema: S,
  parseOptions: { readonly onExcessProperty?: "error" | "ignore" } = STRICT_PARSE_OPTIONS,
): ContractSchema<DeepMutable<S["Type"]>, DeepMutable<S["Encoded"]>, S> {
  const decode = Schema.decodeUnknownSync(schema)
  const decodeExit = Schema.decodeUnknownExit(schema)
  const standard = Schema.toStandardSchemaV1(schema, { parseOptions })["~standard"]
  return {
    "~standard": standard as StandardSchema.StandardSchemaV1.Props<DeepMutable<S["Encoded"]>, DeepMutable<S["Type"]>>,
    schema,
    parse(value: unknown) {
      return decode(value, parseOptions) as DeepMutable<S["Type"]>
    },
    safeParse(value: unknown) {
      const exit = decodeExit(value, parseOptions)
      if (Exit.isSuccess(exit)) return { success: true, data: exit.value as DeepMutable<S["Type"]> }
      const error = Cause.squash(exit.cause)
      return { success: false, error: error instanceof Error ? error : new Error(String(error)) }
    },
  }
}

/** Object schema that allows and preserves unknown properties even under `onExcessProperty: "error"`. */
export const passthroughStruct = <F extends Schema.Struct.Fields>(fields: F) =>
  Schema.StructWithRest(Schema.Struct(fields), [Schema.Record(Schema.String, Schema.Unknown)])

export const safeInt = Schema.Finite.check(Schema.isInt())
export const nonNegativeInt = safeInt.check(Schema.isGreaterThanOrEqualTo(0))
export const positiveInt = safeInt.check(Schema.isGreaterThan(0))
export const intRange = (minimum: number, maximum: number) => safeInt.check(Schema.isBetween({ minimum, maximum }))

export const strRange = (minimum: number, maximum: number) =>
  Schema.String.check(Schema.isMinLength(minimum), Schema.isMaxLength(maximum))
export const strMax = (maximum: number) => Schema.String.check(Schema.isMaxLength(maximum))
export const strExact = (length: number) => Schema.String.check(Schema.isMinLength(length), Schema.isMaxLength(length))
export const hex64 = Schema.String.check(Schema.isPattern(/^[a-f0-9]{64}$/))

const ISO_DATETIME_OFFSET = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.\d+)?(?:Z|[+-](\d{2}):(\d{2}))$/

/** Strict RFC 3339 datetime with timezone offset (`Z` or `±HH:MM`) and calendar-date validation. */
export function isIsoDateTimeWithOffset(value: string): boolean {
  const match = ISO_DATETIME_OFFSET.exec(value)
  if (!match) return false
  const year = Number(match[1]), month = Number(match[2]), day = Number(match[3])
  const hour = Number(match[4]), minute = Number(match[5]), second = Number(match[6])
  if (month < 1 || month > 12 || day < 1 || day > 31 || hour > 23 || minute > 59 || second > 59) return false
  if (match[7] !== undefined && (Number(match[7]) > 23 || Number(match[8]) > 59)) return false
  const date = new Date(0)
  date.setUTCFullYear(year, month - 1, day)
  return date.getUTCFullYear() === year && date.getUTCMonth() === month - 1 && date.getUTCDate() === day
}

export const isoDateTimeOffset = Schema.String.check(
  Schema.makeFilter(isIsoDateTimeWithOffset, { expected: "an ISO 8601 datetime with timezone offset" }),
)
