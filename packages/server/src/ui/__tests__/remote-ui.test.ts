import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import fs, { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { mkdir, readFile, readdir, writeFile } from "node:fs/promises"
import { createServer, type ServerResponse } from "node:http"
import { createServer as createSecureServer } from "node:https"
import type { AddressInfo } from "node:net"
import os from "node:os"
import path from "node:path"
import { getCACertificates, setDefaultCACertificates } from "node:tls"
import { afterEach, beforeEach, describe, it, type TestContext } from "node:test"
import { deflateRawSync } from "node:zlib"

import type { Logger } from "../../logger"
import { fixtureZip } from "../../panel-extensions/archive-fixture"
import { resolveHttpsOptions } from "../../server/tls"
import { resolveUi } from "../remote-ui"

const noopLogger: Logger = {
  debug: () => {},
  info: () => {},
  warn: () => {},
  error: () => {},
  trace: () => {},
  child: () => noopLogger,
  isLevelEnabled: () => false,
} as any

let tempRoot: string

beforeEach(() => {
  tempRoot = mkdtempSync(path.join(os.tmpdir(), "codenomad-ui-test-"))
})

afterEach(() => {
  rmSync(tempRoot, { recursive: true, force: true })
})

describe("resolveUi local version preference", () => {
  it("prefers bundled when bundled version is higher", async () => {
    const bundledDir = path.join(tempRoot, "bundled")
    const configDir = path.join(tempRoot, "config")
    const currentDir = path.join(configDir, "ui", "current")

    await mkdir(bundledDir, { recursive: true })
    await mkdir(currentDir, { recursive: true })

    writeFileSync(path.join(bundledDir, "index.html"), "<html>bundled</html>")
    writeFileSync(path.join(bundledDir, "ui-version.json"), JSON.stringify({ uiVersion: "0.8.1" }))

    writeFileSync(path.join(currentDir, "index.html"), "<html>current</html>")
    writeFileSync(path.join(currentDir, "ui-version.json"), JSON.stringify({ uiVersion: "0.8.0" }))

    const result = await resolveUi({
      serverVersion: "0.8.1",
      bundledUiDir: bundledDir,
      autoUpdate: false,
      configDir,
      logger: noopLogger,
    })

    assert.equal(result.source, "bundled")
    assert.equal(result.uiStaticDir, bundledDir)
    assert.equal(result.uiVersion, "0.8.1")
  })

  it("prefers bundled when bundled and downloaded versions are equal", async () => {
    const bundledDir = path.join(tempRoot, "bundled")
    const configDir = path.join(tempRoot, "config")
    const currentDir = path.join(configDir, "ui", "current")

    await mkdir(bundledDir, { recursive: true })
    await mkdir(currentDir, { recursive: true })

    writeFileSync(path.join(bundledDir, "index.html"), "<html>bundled</html>")
    writeFileSync(path.join(bundledDir, "ui-version.json"), JSON.stringify({ uiVersion: "0.8.1" }))

    writeFileSync(path.join(currentDir, "index.html"), "<html>current</html>")
    writeFileSync(path.join(currentDir, "ui-version.json"), JSON.stringify({ uiVersion: "0.8.1" }))

    const result = await resolveUi({
      serverVersion: "0.8.1",
      bundledUiDir: bundledDir,
      autoUpdate: false,
      configDir,
      logger: noopLogger,
    })

    assert.equal(result.source, "bundled")
    assert.equal(result.uiStaticDir, bundledDir)
    assert.equal(result.uiVersion, "0.8.1")
  })
})

describe("resolveUi manifest request", () => {
  it("keeps older servers on their local UI when the conversation permissions API is required", async t => {
    // The hosted remote UI manifest's floor: the UI consumes the conversation permissions API.
    const release = { minServerVersion: "1.2.0", latestServerUrl: "https://github.com/NeuralNomadsAI/CodeNomad/releases/latest" }
    const host = createServer((_request, response) => {
      response.setHeader("Content-Type", "application/json")
      response.end(JSON.stringify({ ...release, latestUIVersion: "1.2.0", sha256: "0".repeat(64),
        uiPackageURL: "https://unused.invalid/ui-1.2.0.zip" }))
    })
    await new Promise<void>(resolve => host.listen(0, "127.0.0.1", resolve))
    try {
      const manifestUrl = `http://127.0.0.1:${(host.address() as AddressInfo).port}/version.json`
      const originalFetch = globalThis.fetch
      t.mock.method(globalThis, "fetch", async (...args: Parameters<typeof fetch>) => {
        assert.equal(String(args[0]), manifestUrl, "an incompatible UI must never be downloaded")
        return originalFetch(...args)
      })
      for (const version of ["1.0.1", "1.1.0", "1.2.0", "2.0.0"]) {
        const bundledDir = path.join(tempRoot, version, "bundled")
        await mkdir(bundledDir, { recursive: true })
        writeFileSync(path.join(bundledDir, "index.html"), "<html>bundled</html>")
        writeFileSync(path.join(bundledDir, "ui-version.json"), JSON.stringify({ uiVersion: version }))
        const result = await resolveUi({ serverVersion: version, bundledUiDir: bundledDir, autoUpdate: true,
          manifestUrl, configDir: path.join(tempRoot, version, "config"), logger: noopLogger })
        assert.equal(result.supported, version === "1.2.0" || version === "2.0.0", version)
        assert.equal(result.minServerVersion, "1.2.0")
        assert.equal(result.source, "bundled")
        assert.equal(result.uiVersion, version)
      }
    } finally {
      await new Promise<void>(resolve => host.close(() => resolve()))
    }
  })

  it("identifies the server version in its User-Agent", async () => {
    const bundledDir = path.join(tempRoot, "bundled")
    await mkdir(bundledDir, { recursive: true })
    writeFileSync(path.join(bundledDir, "index.html"), "<html>bundled</html>")

    const userAgents: Array<string | undefined> = []
    const manifestHost = createServer((request, response) => {
      userAgents.push(request.headers["user-agent"])
      response.writeHead(404).end()
    })
    await new Promise<void>((resolve) => manifestHost.listen(0, "127.0.0.1", resolve))
    try {
      const { port } = manifestHost.address() as AddressInfo
      const result = await resolveUi({
        serverVersion: "1.0.0",
        bundledUiDir: bundledDir,
        autoUpdate: true,
        manifestUrl: `http://127.0.0.1:${port}/version.json`,
        configDir: path.join(tempRoot, "config"),
        logger: noopLogger,
      })

      assert.deepEqual(userAgents, ["CodeNomad-CLI/1.0.0"])
      assert.equal(result.source, "bundled")
    } finally {
      await new Promise((resolve) => manifestHost.close(resolve))
    }
  })
})

// Incompressible, so deflated entries span several 64 KiB reads of the archive.
const noise = (length: number) => {
  const bytes = Buffer.alloc(length)
  let state = 0x9e3779b9
  for (let index = 0; index < bytes.length; index++) {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0
    bytes[index] = state >>> 24
  }
  return bytes
}
const largeAsset = noise(140_000)
const wideAsset = noise(300_000)
const uiFiles = { index: "<html>downloaded</html>", version: JSON.stringify({ uiVersion: "1.1.0" }), script: "console.log(1)" }
const bundle = () => fixtureZip([
  { name: "index.html", data: uiFiles.index, deflate: true },
  { name: "ui-version.json", data: uiFiles.version },
  { name: "assets/", data: "" },
  { name: "assets/app.js", data: uiFiles.script, deflate: true },
  { name: "assets/vendor.bin", data: largeAsset, deflate: true },
  { name: "assets/empty.css", data: "", deflate: true },
])

async function localUi(root: string) {
  const bundledDir = path.join(root, "bundled"), configDir = path.join(root, "config")
  const currentDir = path.join(configDir, "ui", "current")
  for (const [dir, version] of [[bundledDir, "1.0.0"], [currentDir, "0.9.0"]] as const) {
    await mkdir(dir, { recursive: true })
    await writeFile(path.join(dir, "index.html"), `<html>${version}</html>`)
    await writeFile(path.join(dir, "ui-version.json"), JSON.stringify({ uiVersion: version }))
  }
  return { bundledDir, configDir, currentDir, uiRoot: path.join(configDir, "ui") }
}

/** An HTTPS host trusted for this test, offering UI 1.1.0 and serving the bundle through `download`. */
async function publishUi(t: TestContext, zip: Buffer, download: (response: ServerResponse) => void = response => response.end(zip)) {
  const tls = resolveHttpsOptions({ enabled: true, configDir: path.join(tempRoot, "tls"), host: "localhost", logger: noopLogger })!
  const authorities = getCACertificates()
  setDefaultCACertificates([...authorities, readFileSync(tls.caCertPath!, "utf8")])
  t.after(() => setDefaultCACertificates(authorities))
  let origin = ""
  const host = createSecureServer(tls.httpsOptions, (request, response) => {
    if (request.url !== "/ui.zip") {
      response.writeHead(200, { "content-type": "application/json" })
      response.end(JSON.stringify({ minServerVersion: "1.0.0", latestUIVersion: "1.1.0",
        uiPackageURL: `${origin}/ui.zip`, sha256: createHash("sha256").update(zip).digest("hex") }))
      return
    }
    download(response)
  })
  await new Promise<void>(resolve => host.listen(0, "127.0.0.1", resolve))
  origin = `https://localhost:${(host.address() as AddressInfo).port}`
  t.after(() => new Promise<void>(resolve => { host.closeAllConnections(); host.close(() => resolve()) }))
  return `${origin}/version.json`
}

function recordedLogger() {
  const warnings: string[] = []
  const record = (fields: object, message: string) => { warnings.push(`${message} ${String((fields as { err?: Error }).err?.message ?? "")}`) }
  const logger = { debug() {}, info() {}, trace() {}, isLevelEnabled: () => false, warn: record, error: record, child: () => logger }
  return { logger: logger as unknown as Logger, warnings }
}

describe("resolveUi remote install", () => {
  const resolve = (ui: Awaited<ReturnType<typeof localUi>>, manifestUrl: string, logger: Logger, installIdleTimeoutMs?: number) => resolveUi({
    serverVersion: "1.0.0", bundledUiDir: ui.bundledDir, autoUpdate: true, manifestUrl, configDir: ui.configDir, logger, installIdleTimeoutMs,
  })

  it("installs the downloaded interface and keeps only the new and previous copies", { timeout: 30_000 }, async t => {
    assert.ok(deflateRawSync(largeAsset).length > 2 * 65536, "the asset must span three reads")
    const ui = await localUi(tempRoot)
    const manifestUrl = await publishUi(t, bundle())

    const result = await resolve(ui, manifestUrl, recordedLogger().logger)

    assert.equal(result.source, "downloaded")
    assert.equal(result.uiVersion, "1.1.0")
    assert.equal(await readFile(path.join(result.uiStaticDir!, "index.html"), "utf8"), uiFiles.index)
    assert.equal(await readFile(path.join(ui.currentDir, "assets", "app.js"), "utf8"), uiFiles.script)
    assert.deepEqual(await readFile(path.join(ui.currentDir, "assets", "vendor.bin")), largeAsset)
    assert.equal((await readFile(path.join(ui.currentDir, "assets", "empty.css"))).length, 0)
    assert.equal(JSON.parse(await readFile(path.join(ui.uiRoot, "previous", "ui-version.json"), "utf8")).uiVersion, "0.9.0")
    assert.deepEqual((await readdir(ui.uiRoot)).sort(), ["current", "previous"])
  })

  it("keeps the local interface when the download stops making progress", { timeout: 15_000 }, async t => {
    const ui = await localUi(tempRoot)
    const zip = bundle()
    const manifestUrl = await publishUi(t, zip, response => { response.writeHead(200); response.write(zip.subarray(0, 64)) })
    const { logger, warnings } = recordedLogger()

    const result = await resolve(ui, manifestUrl, logger, 300)

    assert.equal(result.source, "bundled")
    assert.ok(warnings.some(warning => /stalled/.test(warning)), warnings.join("\n"))
    assert.deepEqual((await readdir(ui.uiRoot)).sort(), ["current"])
  })

  it("keeps the local interface when extraction stops making progress", { timeout: 15_000 }, async t => {
    const ui = await localUi(tempRoot)
    const manifestUrl = await publishUi(t, bundle())
    const { logger, warnings } = recordedLogger()
    // A disk read that never answers: every local file header request hangs.
    const read = fs.read
    t.mock.method(fs, "read", ((fd: number, buffer: Buffer, offset: number, length: number, position: number,
      callback: (error: NodeJS.ErrnoException | null, bytesRead: number) => void) =>
      length === 30 ? undefined : read(fd, buffer, offset, length, position, callback)) as typeof fs.read)

    const result = await resolve(ui, manifestUrl, logger, 300)

    assert.equal(result.source, "bundled")
    assert.ok(warnings.some(warning => /stalled/.test(warning)), warnings.join("\n"))
    assert.deepEqual((await readdir(ui.uiRoot)).sort(), ["current"])
  })

  it("installs an interface whose extraction is slow but keeps making progress", { timeout: 30_000 }, async t => {
    const ui = await localUi(tempRoot)
    const manifestUrl = await publishUi(t, fixtureZip([
      { name: "index.html", data: uiFiles.index, deflate: true },
      { name: "ui-version.json", data: uiFiles.version },
      { name: "assets/", data: "" },
      { name: "assets/vendor.bin", data: wideAsset, deflate: true },
    ]))
    // Every archive read answers late, so the entry takes longer than one idle period.
    const read = fs.read as (...args: unknown[]) => unknown
    t.mock.method(fs, "read", (...args: unknown[]) => {
      const callback = args[5] as (...results: unknown[]) => void
      read(...args.slice(0, 5), (...results: unknown[]) => { setTimeout(() => callback(...results), 200) })
    })

    const { logger, warnings } = recordedLogger()
    const result = await resolve(ui, manifestUrl, logger, 900)

    assert.equal(result.source, "downloaded", warnings.join("\n"))
    assert.deepEqual(await readFile(path.join(ui.currentDir, "assets", "vendor.bin")), wideAsset)
  })

  for (const [declared, size] of [["below", 100], ["above", largeAsset.length * 2]] as const) {
    it(`keeps the local interface when an entry declares a size ${declared} its data`, { timeout: 30_000 }, async t => {
      const ui = await localUi(tempRoot)
      const manifestUrl = await publishUi(t, fixtureZip([{ name: "index.html", data: "A".repeat(5000), deflate: true, size }]))
      const { logger, warnings } = recordedLogger()

      const result = await resolve(ui, manifestUrl, logger)

      assert.equal(result.source, "bundled")
      assert.ok(warnings.some(warning => /Failed to install remote UI/.test(warning)), warnings.join("\n"))
      assert.equal(await readFile(path.join(ui.currentDir, "index.html"), "utf8"), "<html>0.9.0</html>")
    })
  }
})
