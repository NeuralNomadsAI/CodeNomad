import assert from "node:assert/strict"
import { execFile } from "node:child_process"
import { mkdir, readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { promisify } from "node:util"
import { fixtureToolEnvironment } from "../native-product-fixture.mjs"

const exec = promisify(execFile)

export async function publishPackage(registry, root, manifest, source) {
  const staging = path.join(root, "staging", `${manifest.name.replaceAll("/", "-")}-${manifest.version}`)
  const pkg = path.join(staging, "package")
  await mkdir(pkg, { recursive: true })
  await writeFile(path.join(pkg, "package.json"), JSON.stringify(manifest))
  await writeFile(path.join(pkg, "index.js"), source)
  const archive = path.join(staging, "package.tgz")
  await exec("tar", ["-czf", archive, "package"], {
    cwd: staging, env: await fixtureToolEnvironment(root), windowsHide: true, timeout: 10_000,
  })
  const bytes = await readFile(archive)
  assert(bytes.length)
  registry.publish(manifest.name, manifest.version, bytes, manifest)
}
