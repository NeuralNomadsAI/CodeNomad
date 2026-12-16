import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { mkdir, writeFile } from "node:fs/promises"
import path from "node:path"

export async function request(fetch, route, { method = "GET", body, status = 200 } = {}) {
  const response = await fetch(route, {
    method,
    ...(body === undefined ? {} : { headers: { "content-type": "application/json" }, body: JSON.stringify(body) }),
  })
  const raw = await response.text()
  assert.equal(response.status, status, `${method} ${route}: ${raw}`)
  return raw ? JSON.parse(raw) : undefined
}

export function git(env, cwd, ...args) {
  return execFileSync("git", ["-c", "core.hooksPath=", "-c", "commit.gpgsign=false",
    "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", ...args], {
    cwd, env: { ...env, GIT_ALLOW_PROTOCOL: "file" }, windowsHide: true, encoding: "utf8", timeout: 10_000,
  }).trim()
}

export async function initRepository(env, directory, file = "fixture.txt") {
  await mkdir(path.dirname(path.join(directory, file)), { recursive: true })
  await writeFile(path.join(directory, file), `${path.basename(directory)}\n`)
  git(env, directory, "init", "--quiet", "--template=", "-b", "main")
  git(env, directory, "add", "--", file)
  git(env, directory, "commit", "--quiet", "-m", "Fixture")
}
