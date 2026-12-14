import { fixtureToolEnvironment } from "../native-product-fixture.mjs"
import { git } from "./workspaces-native.mjs"

export async function initScenarioRepository(root, directory) {
  const env = await fixtureToolEnvironment(root)
  git(env, directory, "init", "--quiet", "--template=")
  return env
}
