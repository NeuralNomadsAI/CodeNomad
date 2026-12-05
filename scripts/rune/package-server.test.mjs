import assert from "node:assert/strict"
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { packageStandaloneServer } from "./package-server.mjs"

test("packageStandaloneServer creates verified .zip and .tar.gz archives", () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "cn-pkg-srv-test-"))
  try {
    const bin = path.join(root, "codenomad-rs")
    const pub = path.join(root, "public")
    const plugins = path.join(root, "plugins", "session-pruning")
    mkdirSync(pub, { recursive: true })
    mkdirSync(plugins, { recursive: true })
    writeFileSync(bin, "binary-payload")
    writeFileSync(path.join(pub, "index.html"), "<!doctype html>")
    writeFileSync(path.join(plugins, "plugin.mjs"), "export default {}")

    const tarResult = packageStandaloneServer({
      serverExe: bin,
      publicDir: pub,
      pluginsDir: path.join(root, "plugins"),
      outPath: path.join(root, "out", "CodeNomad-Server-linux-x64-1.2.1.tar.gz"),
    })
    assert.ok(tarResult.size > 0)
    assert.match(tarResult.sha256, /^[0-9a-f]{64}$/)

    if (process.platform === "win32") {
      const zipResult = packageStandaloneServer({
        serverExe: bin,
        publicDir: pub,
        pluginsDir: path.join(root, "plugins"),
        outPath: path.join(root, "out", "CodeNomad-Server-windows-x64-1.2.1.zip"),
      })
      assert.ok(zipResult.size > 0)
      assert.match(zipResult.sha256, /^[0-9a-f]{64}$/)
    }
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
