import assert from "node:assert/strict"
import { lstatSync, realpathSync } from "node:fs"
import path from "node:path"
import { isLocalAbsolutePath } from "./native-fixture-http.mjs"

export function fixturePath(root, requested) {
  const inside = value => {
    const relative = path.relative(root, value)
    return !path.isAbsolute(relative) && relative.split(path.sep)[0] !== ".."
  }
  const message = "Location is outside the private fixture root"
  assert(isLocalAbsolutePath(requested) && !requested.split(path.sep === "\\" ? /[\\/]/ : "/").includes("..")
    && inside(requested), message)
  let actual = root
  for (const component of path.relative(root, requested).split(path.sep).filter(Boolean)) {
    const next = path.join(actual, component)
    try { lstatSync(next) } catch (error) {
      if (error.code !== "ENOENT") throw error
      actual = next
      continue
    }
    actual = realpathSync.native(next)
    assert(inside(actual), message)
  }
  return actual
}

// Inspect the SDK's serialized locations at the transport, including calls
// made through raw fixture fetch, RPC, and the generated client.
export function fixtureOpenCodeFetch(root, send) {
  const directoryKey = key => /^(?:directory|cwd|.+Directory|\w+\[directory\])$/.test(key)
  return async (input, init) => {
    const request = new Request(input, { duplex: "half", ...init })
    for (const [key, value] of new URL(request.url).searchParams) {
      if (directoryKey(key)) fixturePath(root, value)
    }
    const directory = request.headers.get("x-opencode-directory")
    if (directory !== null) fixturePath(root, decodeURIComponent(directory))
    if (request.body && request.headers.get("content-type")?.split(";", 1)[0].trim().toLowerCase() === "application/json") {
      const pending = [await request.clone().json()]
      while (pending.length) {
        const value = pending.pop()
        if (!value || typeof value !== "object") continue
        for (const [key, child] of Object.entries(value)) {
          if (typeof child === "string" && directoryKey(key)) fixturePath(root, child)
          else if (child && typeof child === "object") pending.push(child)
        }
      }
    }
    return send(request)
  }
}
