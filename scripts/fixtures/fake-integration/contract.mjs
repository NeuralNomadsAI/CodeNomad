import assert from "node:assert/strict"
import { readFile } from "node:fs/promises"
import Ajv2020 from "ajv/dist/2020.js"

const load = async name => JSON.parse(await readFile(new URL(`./vendor/${name}.schema.json`, import.meta.url), "utf8"))
const [markerSchema, rpcSchema] = await Promise.all([load("marker"), load("rpc")])
const ajv = new Ajv2020()
const marker = ajv.compile(markerSchema)
ajv.addSchema(rpcSchema)

export function assertIntegrationMarker(value, label) {
  assert(marker(value), `${label}: ${ajv.errorsText(marker.errors)}`)
}

export function assertIntegrationRpcOutput(method, value) {
  const validate = ajv.getSchema(`${rpcSchema.$id}#/$defs/${method}.output`)
  assert(validate, `missing integration RPC schema for ${method}`)
  assert(validate(value), `${method}.output: ${ajv.errorsText(validate.errors)}`)
}
