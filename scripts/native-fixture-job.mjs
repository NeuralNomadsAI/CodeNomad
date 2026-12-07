import { accessSync, constants } from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"
import { isLocalAbsolutePath, resolveLocalExecutable } from "./native-fixture-http.mjs"

export function fixtureJobExecutable({ required = process.platform === "win32" || process.platform === "darwin" } = {}) {
  const root = fileURLToPath(new URL("../", import.meta.url))
  const suffix = process.platform === "win32" ? ".exe" : ""
  const rawExe = process.env.CODENOMAD_FIXTURE_JOB_EXE
    || path.resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug", `codenomad-fixture-job${suffix}`)
  try {
    if (!isLocalAbsolutePath(rawExe)) throw new Error("Expected an absolute local path")
    const exe = resolveLocalExecutable(rawExe, "fixture job launcher")
    accessSync(exe, constants.X_OK)
    return exe
  } catch (cause) {
    if (!required) return null
    throw new Error("Build `cargo build -p codenomad-host-process --bin codenomad-fixture-job` or set CODENOMAD_FIXTURE_JOB_EXE", { cause })
  }
}
