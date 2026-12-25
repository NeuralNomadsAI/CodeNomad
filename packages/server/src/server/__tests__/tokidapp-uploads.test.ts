/** Where uploaded and generated files end up, and what a browser may do with an uploaded one. */
import { afterAll, beforeEach, describe, expect, mock, test } from "bun:test"
import Fastify from "fastify"
import fs from "fs"
import { SignJWT } from "jose"
import os from "os"
import path from "path"
import { StarGuardJwtHandler } from "../../auth/starguard-jwt"
import { sqliteDb } from "./sqlite-db"

const home = fs.mkdtempSync(path.join(os.tmpdir(), "uploads-"))
mock.module("os", () => ({ ...os, default: { ...os, homedir: () => home }, homedir: () => home }))
// Generated files go to the repository's own directory, so writing there is only recorded
const generated: string[] = []
const isGenerated = (file: unknown) => /[/\\]public[/\\]generated/.test(String(file))
const { mkdirSync, statSync, writeFileSync } = fs
const stubs = {
  mkdirSync: (dir: any, ...rest: any[]) => isGenerated(dir) ? undefined : mkdirSync(dir, ...rest),
  statSync: (file: any, ...rest: any[]) => isGenerated(file) ? { size: 1 } : (statSync as any)(file, ...rest),
  writeFileSync: (file: any, data: any, ...rest: any[]) => isGenerated(file) ? void generated.push(String(file)) : writeFileSync(file, data, ...rest),
}
mock.module("fs", () => ({ ...fs, ...stubs, default: { ...fs, ...stubs } }))
const { sqlite, db } = sqliteDb()
sqlite.run(`CREATE TABLE "TokiDAPPSession" (id TEXT, userId TEXT)`)
sqlite.run(`INSERT INTO "TokiDAPPSession" VALUES ('mine', 'guest'), ('theirs', 'other')`)
const real = await import("../../lib/db")
mock.module("../../lib/db", () => ({ ...real, getTokidappDb: () => db }))

const saved = { owners: process.env.CODENOMAD_OWNER_EMAILS, blob: process.env.BLOB_READ_WRITE_TOKEN }
process.env.CODENOMAD_OWNER_EMAILS = "owner@example.com"
delete process.env.BLOB_READ_WRITE_TOKEN
const realFetch = globalThis.fetch
globalThis.fetch = (async () => new Response("{}")) as any

const { registerFileUploadRoutes } = await import("../routes/tokidapp-uploads")
const { registerTokidappRoutes } = await import("../routes/tokidapp-routes")
const { generateFile } = await import("../../plugins/tokidapp/concierge/codebase-file-generation")

const SECRET = "tokidapp-uploads-test-secret-1234567890"
const jwt = new StarGuardJwtHandler(SECRET, {} as any)
const app = Fastify()
registerFileUploadRoutes(app, jwt)
registerTokidappRoutes(app, jwt)
await app.ready()
const uploads = path.join(home, ".config", "codenomad", "uploads")

afterAll(async () => {
  globalThis.fetch = realFetch
  for (const [name, value] of [["CODENOMAD_OWNER_EMAILS", saved.owners], ["BLOB_READ_WRITE_TOKEN", saved.blob]] as const) {
    if (value === undefined) delete process.env[name]
    else process.env[name] = value
  }
  await app.close()
  fs.rmSync(home, { recursive: true, force: true })
})
beforeEach(() => { for (const f of fs.readdirSync(uploads)) fs.rmSync(path.join(uploads, f), { recursive: true }) })

const files = () => (fs.readdirSync(home, { recursive: true, withFileTypes: true }) as fs.Dirent[]).filter((f) => f.isFile()).length

/** `user` null is an owner signed in by session, whose requests carry no token. */
async function upload(user: string | null, sessionId: string, name = "a.txt", type = "text/plain") {
  const form = new FormData()
  form.set("sessionId", sessionId)
  form.set("file", new File(["hello"], name, { type }))
  const body = new Response(form)
  const headers: Record<string, string> = { "content-type": body.headers.get("content-type")! }
  if (user) {
    headers.authorization = `Bearer ${await new SignJWT({ userId: user, email: `${user}@example.com`, role: "USER" })
      .setProtectedHeader({ alg: "HS256" }).setExpirationTime("1h").sign(new TextEncoder().encode(SECRET))}`
  }
  return app.inject({ method: "POST", url: "/api/tokidapp/files/upload-local", headers, payload: Buffer.from(await body.arrayBuffer()) })
}

describe("uploads", () => {
  test("a session ID that is a path is refused to everyone, and nothing is written", async () => {
    for (const user of ["guest", "owner", null]) {
      for (const id of ["..", ".", "../..", "../../../evil", "mine/../..", "a\\b", "/tmp/evil"]) {
        expect((await upload(user, id)).statusCode).toBe(400)
      }
    }
    expect(files()).toBe(0)
  })

  test("a guest uploads only to their own chat; owners to any", async () => {
    expect((await upload("guest", "theirs")).statusCode).toBe(404)
    expect((await upload("guest", "missing")).statusCode).toBe(404)
    expect(files()).toBe(0)
    for (const [user, id] of [["guest", "mine"], ["owner", "theirs"], [null, "theirs"]] as const) {
      const res = await upload(user, id)
      expect(res.statusCode).toBe(200)
      expect(fs.readFileSync(path.join(uploads, res.json().url.slice("local://".length)), "utf-8")).toBe("hello")
    }
  })

  test("an uploaded page cannot run scripts here; other files are served as before", async () => {
    const policies = async (name: string, type: string) => {
      const { url } = (await upload("guest", "mine", name, type)).json()
      const both = [`/files/local/${url.slice("local://".length)}`, `/files/proxy?blobUrl=${encodeURIComponent(url)}`]
      return Promise.all(both.map(async (u) => {
        const res = await app.inject({ method: "GET", url: `/api/tokidapp${u}` })
        expect(res.body).toBe("hello")
        expect(res.headers["x-content-type-options"]).toBe("nosniff")
        return res.headers["content-security-policy"]
      }))
    }
    for (const [name, type] of [["a.html", "text/html"], ["a.SVG", "image/svg+xml"], ["a.xml", "text/xml"]]) {
      for (const policy of await policies(name, type)) expect(policy).toStartWith("sandbox;")
    }
    for (const [name, type] of [["a.png", "image/png"], ["a.pdf", "application/pdf"]]) {
      expect(await policies(name, type)).toEqual([undefined, undefined])
    }
  })
})

test("a generated file keeps only the last part of its name", async () => {
  for (const type of ["code", "document"] as const) {
    for (const fileName of ["../../packages/server/src/index.ts", "/etc/index.ts", "..\\..\\index.ts", "index.ts"]) {
      expect((await generateFile({ type, content: "x", fileName })).fileName).toBe("index.ts")
    }
    for (const fileName of ["..", "a/..", "a/", undefined]) {
      expect((await generateFile({ type, content: "x", fileName, title: "t" })).fileName).toMatch(/^t-\d+\.txt$/)
    }
  }
  expect(generated).toHaveLength(16)
  for (const file of generated) expect(path.dirname(file)).toEndWith(path.join("public", "generated"))
})

test("a voice conversation of many minutes can be saved and played back", async () => {
  const { registerRecordingRoutes } = await import("../routes/tokidapp-uploads")
  const app = Fastify()
  registerRecordingRoutes(app)
  const audio = Buffer.alloc(5 * 1024 * 1024, 1)
  const saved = await app.inject({ method: "POST", url: "/api/tokidapp/recordings/audio", headers: { "content-type": "audio/webm" }, payload: audio })
  expect(saved.statusCode).toBe(200)
  const played = await app.inject({ method: "GET", url: saved.json().blobUrl })
  expect(played.rawPayload.length).toBe(audio.length)
  await app.close()
})
