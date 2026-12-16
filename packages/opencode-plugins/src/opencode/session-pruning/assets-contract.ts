import { Schema } from "effect"
import { contractSchema, hex64, intRange, strMax, strRange, type ContractOutput } from "../../schema-contract"

const Id = strRange(1, 256)
export const ASSET_URI_LIMIT = 8 * 1024 * 1024
export const assetTargetSchema = contractSchema(Schema.Struct({
  messageID: Id,
  part: intRange(0, 100000),
  index: intRange(0, 100000),
  digest: hex64,
}))
export const assetsInputSchema = contractSchema(Schema.Struct({ sessionID: Id, cursor: Schema.optional(strMax(4096)) }))
export const assetReadInputSchema = contractSchema(Schema.Struct({ sessionID: Id, target: assetTargetSchema.schema }))
const blocked = Schema.Struct({ status: Schema.Literal("blocked"), reason: strMax(80) })
export const assetsResultSchema = contractSchema(Schema.Union([
  blocked,
  Schema.Struct({
    status: Schema.Literal("page"),
    entries: Schema.Array(Schema.Struct({
      target: assetTargetSchema.schema,
      name: strMax(256),
      tool: strMax(256),
      mime: strMax(128),
      available: Schema.Boolean,
    })).check(Schema.isMaxLength(64)),
    cursor: Schema.NullOr(strMax(4096)),
  }),
]))
export const assetReadResultSchema = contractSchema(Schema.Union([
  blocked,
  Schema.Struct({
    status: Schema.Literal("asset"),
    mime: Schema.String.check(Schema.isPattern(/^[\w.+-]+\/[\w.+-]+$/), Schema.isMaxLength(128)),
    uri: strMax(ASSET_URI_LIMIT),
  }).check(Schema.makeFilter(isEmbeddedAsset)),
]))
export function isEmbeddedAsset(file: { mime: string; uri: string }): boolean {
  if (typeof file.mime !== "string" || typeof file.uri !== "string" || file.uri.length > ASSET_URI_LIMIT
    || file.mime.length > 128 || !/^[\w.+-]+\/[\w.+-]+$/.test(file.mime)) return false
  const prefix = `data:${file.mime};base64,`, body = file.uri.slice(prefix.length)
  if (!file.uri.startsWith(prefix) || !body.length || body.length % 4 || !/^[A-Za-z0-9+/]*={0,2}$/.test(body)) return false
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
  return body.endsWith("==") ? (alphabet.indexOf(body.at(-3)!) & 15) === 0
    : body.endsWith("=") ? (alphabet.indexOf(body.at(-2)!) & 3) === 0 : true
}
export type AssetTarget = ContractOutput<typeof assetTargetSchema>
export type AssetsResult = ContractOutput<typeof assetsResultSchema>
export type AssetReadResult = ContractOutput<typeof assetReadResultSchema>
