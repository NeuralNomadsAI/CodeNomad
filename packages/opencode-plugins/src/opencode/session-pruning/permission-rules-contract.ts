import { Schema } from "effect"
import { contractSchema } from "../../schema-contract"

export const sessionPermissionRules = contractSchema(Schema.Array(Schema.Struct({
  action: Schema.String,
  resource: Schema.String,
  effect: Schema.Literals(["allow", "ask", "deny"]),
})))
