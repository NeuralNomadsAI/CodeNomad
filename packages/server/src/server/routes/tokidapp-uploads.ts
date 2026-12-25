import Busboy, { type BusboyHeaders } from "@fastify/busboy"
import type { FastifyInstance } from "fastify"
import type { StarGuardJwtHandler, StarGuardPayload } from "../../auth/starguard-jwt"
import { findSessionsByRecordingFile } from "../../lib/tokidapp-queries"
import { getLocalSessionsByFile } from "./local-recordings"
import { mayUseSession, readGuest } from "./tokidapp-direct-helpers"
import { TUNNEL_PUBLIC_URL } from "./tokidapp-shared"
import { apiPost } from "../../plugins/tokidapp/orchestrator/starguard-client"
import fs from "fs"
import os from "os"
import path from "path"

// ── Recording Audio Upload & Serve ───────────────────────────
// Accepts raw audio/webm uploads, serves them back as static files.
// The existing POST /api/tokidapp/recordings handles metadata persistence.

/**
 * A guest may play an audio file if it is recorded in a session of theirs and in nobody else's,
 * so naming someone's file in a recording of one's own does not open it.
 */
async function mayPlay(guest: StarGuardPayload, filename: string): Promise<boolean> {
  if (!/^[\w-]+\.webm$/.test(filename)) return false
  const sessions = new Set([...await findSessionsByRecordingFile(filename), ...getLocalSessionsByFile(filename)])
  for (const session of sessions) if (!(await mayUseSession(guest, session))) return false
  return sessions.size > 0
}

export function registerRecordingRoutes(app: FastifyInstance, starGuardJwtHandler?: StarGuardJwtHandler) {
  const recordingsDir = path.join(os.homedir(), ".config", "codenomad", "recordings")
  fs.mkdirSync(recordingsDir, { recursive: true })

  app.register(async (instance) => {
    // Accept raw audio/webm body without breaking JSON parser on parent scope.
    // The default limit of 1 MB is only a few minutes of speech.
    instance.addContentTypeParser("audio/webm", { parseAs: "buffer", bodyLimit: 200 * 1024 * 1024 }, (_req, body, done) => done(null, body))

    // Upload raw audio → returns { blobUrl }
    instance.post("/api/tokidapp/recordings/audio", async (request, reply) => {
      try {
        const buffer = request.body as Buffer
        if (!buffer || buffer.length === 0) {
          reply.code(400)
          return { error: "Empty audio body" }
        }

        const sessionId = (request.headers["x-session-id"] || "unknown") as string
        const duration = Number(request.headers["x-duration"]) || 0
        const id = crypto.randomUUID()
        const filename = `${id}.webm`
        const filePath = path.join(recordingsDir, filename)
        fs.writeFileSync(filePath, buffer)

        return { blobUrl: `/api/tokidapp/recordings/files/${filename}` }
      } catch (error) {
        request.log.error({ err: error }, "Failed to save recording audio")
        reply.code(500)
        return { error: "Failed to save recording audio" }
      }
    })

    // Serve recorded audio file
    instance.get("/api/tokidapp/recordings/files/:filename", async (request, reply) => {
      try {
        const { filename } = request.params as { filename: string }
        const guest = await readGuest(request, starGuardJwtHandler)
        if (guest && !(await mayPlay(guest, filename))) {
          reply.code(404)
          return { error: "File not found" }
        }
        // Basic path-traversal protection
        const normalized = path.normalize(filename).replace(/^(\.\.(\/|\\|$))+/, "")
        const filePath = path.join(recordingsDir, normalized)

        if (!filePath.startsWith(recordingsDir) || !fs.existsSync(filePath)) {
          reply.code(404)
          return { error: "File not found" }
        }

        reply.type("audio/webm").send(fs.readFileSync(filePath))
      } catch (error) {
        reply.code(500)
        return { error: "Failed to serve recording" }
      }
    })
  })
}

// ── Local File Upload & Serve ────────────────────────────────
// Accepts multipart file uploads, stores to local disk, serves back.
// Supports images, PDFs, documents, text files, and common formats.
// Extraction of text content runs in background via StarGuard API.
// Vercel Blob remains as fallback when local storage is unavailable.

const ALLOWED_UPLOAD_MIME_PREFIXES = [
  "image/", "video/", "application/pdf", "application/msword",
  "application/vnd.openxmlformats-officedocument.",
  "application/vnd.ms-", "text/", "application/json", "application/xml",
  "application/zip", "application/x-tar", "application/gzip", "audio/",
]

function isAllowedUploadMime(mime: string): boolean {
  return ALLOWED_UPLOAD_MIME_PREFIXES.some((p) => mime.toLowerCase().startsWith(p))
}

function extractImageDimensions(buffer: Buffer, mimeType: string): { width: number | null; height: number | null } {
  let width: number | null = null
  let height: number | null = null
  try {
    if (mimeType === "image/jpeg" && buffer.length > 20) {
      for (let i = 0; i < buffer.length - 10; i++) {
        if (buffer[i] === 0xff && buffer[i + 1] === 0xc0) {
          height = (buffer[i + 5] << 8) | buffer[i + 6]
          width = (buffer[i + 7] << 8) | buffer[i + 8]
          break
        }
      }
    }
    if (mimeType === "image/png" && buffer.length >= 24) {
      width = (buffer[16] << 24) | (buffer[17] << 16) | (buffer[18] << 8) | buffer[19]
      height = (buffer[20] << 24) | (buffer[21] << 16) | (buffer[22] << 8) | buffer[23]
    }
    if ((mimeType === "image/gif") && buffer.length >= 10) {
      width = buffer[7] << 8 | buffer[6]
      height = buffer[9] << 8 | buffer[8]
    }
    if (mimeType === "image/webp" && buffer.length > 30) {
      const riff = new TextDecoder().decode(buffer.slice(0, 4))
      if (riff === "RIFF") {
        const vp8 = new TextDecoder().decode(buffer.slice(12, 16))
        if (vp8 === "VP8 " && buffer.length > 30) {
          width = (buffer[26] | ((buffer[27] & 0x3f) << 8))
          height = (buffer[28] | ((buffer[29] & 0x3f) << 8))
        } else if (vp8 === "VP8L" && buffer.length > 25) {
          const bits = (buffer[21] | (buffer[22] << 8) | (buffer[23] << 16) | (buffer[24] << 24)) >>> 0
          width = (bits & 0x3fff) + 1
          height = ((bits >> 14) & 0x3fff) + 1
        }
      }
    }
  } catch { /* non-fatal */ }
  return { width, height }
}

/** Uploads are named by whoever sent them, so ones a browser would run as a page get no scripts and no access to this site. */
export function uploadedFileHeaders(filePath: string): Record<string, string> {
  const headers: Record<string, string> = { "X-Content-Type-Options": "nosniff" }
  if (/\.(html?|svg|xml)$/i.test(filePath)) headers["Content-Security-Policy"] = "sandbox; script-src 'none'"
  return headers
}

export function registerFileUploadRoutes(app: FastifyInstance, starGuardJwtHandler?: StarGuardJwtHandler) {
  const uploadsDir = path.join(os.homedir(), ".config", "codenomad", "uploads")
  fs.mkdirSync(uploadsDir, { recursive: true })

  // Scoped plugin for file upload (needs multipart/form-data content type parser)
  // to avoid Fastify trying to parse the body before busboy can read the raw stream.
  app.register(async (instance) => {
    // Pass multipart bodies through as raw buffers so busboy can parse them
    instance.addContentTypeParser("multipart/form-data", { parseAs: "buffer", bodyLimit: 210 * 1024 * 1024 }, (_req, body, done) => done(null, body))

    // Upload file to local storage
    // POST /api/tokidapp/files/upload-local
    instance.post("/api/tokidapp/files/upload-local", async (request, reply) => {
      try {
        // Parse multipart form using busboy from the already-parsed body buffer.
        // Fastify consumed the raw stream via addContentTypeParser; we create a
        // Readable from the parsed buffer and pipe that through busboy.
        const bodyBuffer = request.body as Buffer
        if (!bodyBuffer || bodyBuffer.length === 0) {
          reply.code(400)
          return { error: "Empty request body" }
        }

        const { Readable } = await import("stream")
        const busboy = new Busboy({
          headers: request.raw.headers as unknown as BusboyHeaders,
          limits: { fileSize: 200 * 1024 * 1024, files: 1 }, // 200 MB max
        })

        const result = await new Promise<{
        fields: Record<string, string>
        fileBuffer: Buffer | null
        filename: string | null
        mimeType: string | null
      }>((resolve, reject) => {
        const ctx = { fields: {} as Record<string, string>, fileBuffer: null as Buffer | null, filename: null as string | null, mimeType: null as string | null }

        busboy.on("file", (fieldname, stream, filename, _encoding, mimeType) => {
          const chunks: Buffer[] = []
          stream.on("data", (chunk: Buffer) => chunks.push(chunk))
          stream.on("end", () => {
            ctx.fileBuffer = Buffer.concat(chunks)
            ctx.filename = filename
            ctx.mimeType = mimeType
          })
          stream.on("error", reject)
        })

        busboy.on("field", (fieldname, value) => {
          ctx.fields[fieldname] = value
        })

        busboy.on("finish", () => resolve(ctx))
        busboy.on("error", reject)

        // Pipe the parsed body buffer through busboy for field/file extraction
        Readable.from(bodyBuffer).pipe(busboy)
      })

      if (!result.fileBuffer || !result.filename || !result.mimeType) {
        reply.code(400)
        return { error: "No file provided in upload" }
      }

      if (!isAllowedUploadMime(result.mimeType)) {
        reply.code(400)
        return { error: `File type "${result.mimeType}" is not supported` }
      }

      const sessionId = result.fields.sessionId
      if (!sessionId) {
        reply.code(400)
        return { error: "sessionId field is required" }
      }
      // It names a folder below, so it must be one
      if (/[/\\\0]/.test(sessionId) || sessionId === "." || sessionId === "..") {
        reply.code(400)
        return { error: "sessionId is not valid" }
      }
      const guest = await readGuest(request, starGuardJwtHandler)
      if (guest && !(await mayUseSession(guest, sessionId))) {
        reply.code(404)
        return { error: "Session not found" }
      }

      // Sanitize filename and build storage path
      const safeName = result.filename.replace(/[/\\]/g, "_").slice(0, 200)
      const timestamp = Date.now()
      const storedFile = `${timestamp}-${safeName}`
      const sessionDir = path.join(uploadsDir, sessionId)
      fs.mkdirSync(sessionDir, { recursive: true })
      const filePath = path.join(sessionDir, storedFile)
      fs.writeFileSync(filePath, result.fileBuffer)

      // Extract image dimensions for image types
      const { width, height } = result.mimeType.startsWith("image/")
        ? extractImageDimensions(result.fileBuffer, result.mimeType)
        : { width: null, height: null }

      // Fire background extraction via StarGuard extract endpoint
      // This creates the TokiDAPPFileArtifact in StarGuard's database
      const tunnelUrl = `${TUNNEL_PUBLIC_URL}/api/tokidapp/files/local/${sessionId}/${storedFile}`
      extractInBackground(tunnelUrl, safeName, result.mimeType, result.fileBuffer.length, sessionId, result.fileBuffer)

      return {
        url: `local://${sessionId}/${storedFile}`,
        fileName: safeName,
        fileSize: result.fileBuffer.length,
        mimeType: result.mimeType,
        width,
        height,
      }
    } catch (error) {
      request.log.error({ err: error }, "Local file upload failed")
      reply.code(500)
      return { error: "Failed to upload file" }
    }
  })
  }) // end scoped plugin

  // Serve uploaded file from local storage
  // GET /api/tokidapp/files/local/:sessionId/:filename
  app.get("/api/tokidapp/files/local/:sessionId/:filename", async (request, reply) => {
    try {
      const { sessionId, filename } = request.params as { sessionId: string; filename: string }
      const relative = path.join(sessionId, filename)
      const normalized = path.normalize(relative).replace(/^(\.\.(\/|\\|$))+/, "")
      const filePath = path.join(uploadsDir, normalized)

      if (!filePath.startsWith(uploadsDir) || !fs.existsSync(filePath)) {
        reply.code(404)
        return { error: "File not found" }
      }

      const ext = path.extname(filename).toLowerCase()
      const mimeMap: Record<string, string> = {
        ".png": "image/png", ".jpg": "image/jpeg", ".jpeg": "image/jpeg",
        ".gif": "image/gif", ".webp": "image/webp", ".svg": "image/svg+xml",
        ".bmp": "image/bmp", ".pdf": "application/pdf",
        ".docx": "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ".doc": "application/msword",
        ".xlsx": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ".xls": "application/vnd.ms-excel", ".txt": "text/plain", ".csv": "text/csv",
        ".json": "application/json", ".xml": "application/xml", ".md": "text/markdown",
        ".mp4": "video/mp4", ".webm": "video/webm", ".mp3": "audio/mpeg",
        ".wav": "audio/wav", ".ogg": "audio/ogg",
        ".zip": "application/zip", ".tar": "application/x-tar", ".gz": "application/gzip",
        ".js": "application/javascript", ".ts": "application/typescript",
        ".tsx": "application/typescript", ".py": "text/x-python",
        ".html": "text/html", ".css": "text/css",
      }
      const contentType = mimeMap[ext] || "application/octet-stream"

      return reply
        .type(contentType)
        .headers({
          "Cache-Control": "private, max-age=86400",
          ...uploadedFileHeaders(filename),
        })
        .send(fs.readFileSync(filePath))
    } catch (error) {
      reply.code(500)
      return { error: "Failed to serve file" }
    }
  })

  // GET /api/tokidapp/files/generated/:filename
  // Serves files generated by the concierge (Mermaid diagrams, documents, etc.)
  app.get("/api/tokidapp/files/generated/:filename", async (request, reply) => {
    try {
      const { filename } = request.params as { filename: string }
      // Path matches codebase-tools.ts generateFile
      const codenomadRoot = path.resolve(import.meta.dirname, "..", "..", "..", "..", "..", "..")
      const generatedDir = path.resolve(codenomadRoot, "public", "generated")
      const normalized = path.normalize(filename).replace(/^(\.\.(\/|\\|$))+/, "")
      const filePath = path.join(generatedDir, normalized)

      if (!filePath.startsWith(generatedDir) || !fs.existsSync(filePath)) {
        reply.code(404)
        return { error: "Generated file not found" }
      }

      const ext = path.extname(filename).toLowerCase()
      const mimeMap: Record<string, string> = {
        ".mmd": "text/plain", ".svg": "image/svg+xml", ".txt": "text/plain",
        ".md": "text/markdown", ".json": "application/json",
        ".js": "application/javascript", ".ts": "application/typescript",
        ".tsx": "application/typescript", ".py": "text/x-python",
        ".html": "text/html", ".css": "text/css",
        ".pdf": "application/pdf", ".png": "image/png",
        ".jpg": "image/jpeg", ".jpeg": "image/jpeg",
      }
      const contentType = mimeMap[ext] || "application/octet-stream"

      return reply
        .type(contentType)
        .headers({
          "Cache-Control": "private, max-age=86400",
          "X-Content-Type-Options": "nosniff",
          "Content-Disposition": `attachment; filename="${filename}"`,
        })
        .send(fs.readFileSync(filePath))
    } catch (error) {
      reply.code(500)
      return { error: "Failed to serve generated file" }
    }
  })
}

/** Run text extraction on a locally-stored file in the background.
 *  For text-based files, extracts directly. For images, uses OpenAI vision API.
 *  For complex formats, delegates to the StarGuard extract endpoint. */
async function extractInBackground(
  fileUrl: string,
  fileName: string,
  mimeType: string,
  fileSize: number,
  sessionId: string,
  _buffer: Buffer,
): Promise<void> {
  try {
    // Text-based files: extract directly from buffer
    const textMimePrefixes = [
      "text/", "application/json", "application/xml", "application/javascript",
      "application/typescript", "application/yaml", "application/toml",
    ]
    const codeExtensions = [
      ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs",
      ".py", ".rs", ".go", ".rb", ".java", ".kt", ".swift",
      ".cpp", ".c", ".h", ".hpp",
      ".yaml", ".yml", ".toml", ".json", ".xml",
      ".sh", ".bash", ".zsh", ".fish",
      ".sql", ".graphql", ".gql",
      ".css", ".scss", ".less", ".html", ".svelte", ".vue",
      ".md", ".mdx", ".rst", ".txt",
      ".env", ".gitignore", ".dockerfile",
      ".prisma", ".zmodel",
    ]
    const ext = path.extname(fileName).toLowerCase()
    const isTextExtractable = textMimePrefixes.some((p) => mimeType.startsWith(p))
      || codeExtensions.includes(ext)
    const isImage = mimeType.startsWith("image/")

    let text = ""
    const metadata: Record<string, unknown> = {}

    if (isTextExtractable) {
      // Direct text extraction for simple formats
      text = _buffer.toString("utf-8")
      metadata.encoding = "utf-8"
      metadata.extractionMethod = "direct"
    } else if (isImage) {
      // For images, delegate to StarGuard extract endpoint which uses OpenAI vision API
      // The endpoint will fetch the image via the tunnel URL
    }

    // Create artifact via StarGuard extract endpoint
    const body: Record<string, unknown> = {
      fileName,
      mimeType,
      fileSize,
      sessionId,
      localUrl: fileUrl,
    }
    if (isTextExtractable && text) {
      // For simple text files, we already extracted — pass as extractedText
      body.extractedText = text.slice(0, 100_000)
      body.metadata = metadata
      body.status = "extracted"
    }

    // Call StarGuard extract endpoint (which also accepts localUrl for fetching)
    const res = await apiPost("/api/tokidapp/files/extract", body)
    if (!res.ok) {
      const errText = await res.text().catch(() => "unknown")
      console.error(`[file-upload] Background extraction failed for ${fileName}: HTTP ${res.status} ${errText}`)
    }
  } catch (err) {
    console.error(`[file-upload] Background extraction error for ${fileName}:`, err)
  }
}
