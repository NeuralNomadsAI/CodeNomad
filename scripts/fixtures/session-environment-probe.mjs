import { writeFile } from "node:fs/promises"
import path from "node:path"

export function writeProbe(project, variable) {
  return writeFile(path.join(project, "probe.cjs"), `
    require("node:fs").writeFileSync(process.argv[2], JSON.stringify({
      value: process.env.${variable} ?? null,
      tmpdir: require("node:os").tmpdir(),
      path: Boolean(process.env.PATH),
    }))
  `)
}

export function probeCommand(label, bash) {
  // The pinned Bun is the OpenCode executable in Bun mode, even when node is absent.
  const args = `probe.cjs ${label}.json`
  const ps = value => `'${value.replaceAll("'", "''")}'`
  if (process.platform === "win32" && !bash) {
    return `${globalThis.Bun ? "$env:BUN_BE_BUN='1'; " : ""}& ${ps(process.execPath)} ${args}`
  }
  const runtime = bash ? process.execPath.replaceAll("\\", "/") : process.execPath
  const command = `${globalThis.Bun ? "BUN_BE_BUN=1 " : ""}'${runtime.replaceAll("'", "'\\''")}' ${args}`
  return bash ? `& ${ps(bash)} -c ${ps(command)}` : command
}
