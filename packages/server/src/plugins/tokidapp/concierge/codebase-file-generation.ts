import * as fs from "fs"
import * as path from "path"

// ── File Generation ─────────────────────────────────────────

// Server public/generated directory — resolved relative to this file's location
// so it works regardless of process.cwd().
// Source: packages/server/src/plugins/tokidapp/concierge/codebase-tools.ts
// 6 levels up → packages/ (root of CodeNomad monorepo)
const CODENOMAD_ROOT = path.resolve(import.meta.dirname, "..", "..", "..", "..", "..", "..")
const GENERATED_FILES_DIR = path.resolve(CODENOMAD_ROOT, "public", "generated")
const GENERATED_FILES_BASE = `/api/tokidapp/files/generated`
/** Public tunnel URL — used to build fully-qualified download URLs.
 *  Falls back to the CodeNomad tunnel hostname. */
const TUNNEL_PUBLIC_URL = (process.env.TUNNEL_PUBLIC_URL || "https://codenomad.tokenizin.com").replace(/\/+$/, "")

/** Upload a file buffer to Vercel Blob using direct REST API.
 *  The StarWorld blob store is private — uses access: 'private' and
 *  returns a Vercel Blob URL that can be served via the /api/tokidapp/files/proxy
 *  endpoint. Falls back to null if Blob upload is unavailable.
 *  Requires BLOB_READ_WRITE_TOKEN env var. */
async function uploadToVercelBlob(
  fileBuffer: Buffer,
  fileName: string,
  contentType: string,
): Promise<string | null> {
  const token = process.env.BLOB_READ_WRITE_TOKEN
  if (!token) return null

  try {
    // Vercel Blob REST API — private access is the default when 'access' is omitted
    const res = await fetch("https://api.vercel.com/v1/blob/upload", {
      method: "PUT",
      headers: {
        Authorization: `Bearer ${token}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        files: [{ data: fileBuffer.toString("base64"), filename: fileName, content_type: contentType }],
      }),
    })
    if (!res.ok) return null
    const data = await res.json()
    // Private store returns a URL that requires a token to read directly.
    // We still return it so the proxy endpoint can serve it.
    return data?.url || data?.blobUrl || data?.blobs?.[0]?.url || null
  } catch {
    return null
  }
}

/** Generate a downloadable file from Mermaid source or other content.
 *
 *  Supported types:
 *  - "mermaid_svg": Renders Mermaid source to SVG and saves it as a file.
 *    Returns a downloadable URL and file metadata.
 *  - "document": Creates a text document file.
 *  - "code": Creates a code snippet file.
 *
 *  The function:
 *  1. Writes the file to the local generated directory
 *  2. Attempts to upload to Vercel Blob (if BLOB_READ_WRITE_TOKEN is set)
 *  3. Returns a fully-qualified HTTPS URL + markdown-wrapped content for chat rendering
 */
export async function generateFile(options: {
  type: "mermaid_svg" | "document" | "code"
  content: string
  fileName?: string
  title?: string
}): Promise<{
  url: string
  fileName: string
  fileSize: number
  mimeType: string
  content: string
  /** Markdown-wrapped content suitable for inline chat rendering.
   *  For mermaid_svg: wraps in ```mermaid block.
   *  For documents/code: wraps in ``` block with appropriate language tag. */
  markdownContent: string
}> {
  const { type, content, title } = options
  // The name comes from a model or a chat user: only its last part counts, so it cannot leave the directory
  const baseName = options.fileName?.split(/[/\\]/).pop()?.trim()
  const requestedName = baseName && !/^\.+$/.test(baseName) ? baseName : undefined
  const timestamp = Date.now()
  const safeTitle = (title || "file").replace(/[^a-zA-Z0-9_-]/g, "_")
  const sanitized = content.replace(/^```(?:mermaid|svg|typescript|javascript|python|solidity|bash)?\s*\n?/gm, "").replace(/```\s*$/gm, "").trim()

  let fileName: string
  let mimeType: string
  let fileContent: string
  let languageTag: string

  switch (type) {
    case "mermaid_svg": {
      fileName = `${safeTitle}-${timestamp}.mmd`
      mimeType = "text/plain"
      fileContent = sanitized
      languageTag = "mermaid"
      break
    }
    case "document": {
      fileName = requestedName || `${safeTitle}-${timestamp}.txt`
      mimeType = "text/plain"
      fileContent = sanitized
      languageTag = ""
      break
    }
    case "code": {
      const ext = requestedName?.includes(".") ? requestedName.split(".").pop() : "txt"
      fileName = requestedName || `${safeTitle}-${timestamp}.${ext}`
      mimeType = "text/plain"
      fileContent = sanitized
      languageTag = ext === "txt" ? "" : ext || ""
      break
    }
    default:
      fileName = `${safeTitle}-${timestamp}.txt`
      mimeType = "text/plain"
      fileContent = sanitized
      languageTag = ""
  }

  // Ensure generated directory exists
  fs.mkdirSync(GENERATED_FILES_DIR, { recursive: true })

  // Write the file locally (always — for local serving fallback)
  const filePath = path.join(GENERATED_FILES_DIR, fileName)
  fs.writeFileSync(filePath, fileContent, "utf-8")
  const stat = fs.statSync(filePath)
  const fileBuffer = Buffer.from(fileContent, "utf-8")

  // Attempt to upload to Vercel Blob for a persistent, globally-accessible URL
  let publicUrl: string | null = null
  try {
    publicUrl = await uploadToVercelBlob(fileBuffer, fileName, mimeType)
  } catch {
    // Non-fatal — fall through to tunnel URL
  }

  // Use the tunnel URL as primary (always accessible, no auth required).
  // Blob URL (if available) is used for fallback via proxy endpoint.
  const primaryUrl = `${TUNNEL_PUBLIC_URL}${GENERATED_FILES_BASE}/${fileName}`
  const finalUrl = publicUrl || primaryUrl

  // Build markdown-wrapped content for inline chat rendering
  // Always use the tunnel URL in the download link (it's directly accessible)
  const downloadLine = `📎 [Download ${fileName}](${primaryUrl})`
  let markdownContent: string

  if (type === "mermaid_svg") {
    markdownContent = `\`\`\`mermaid\n${fileContent}\n\`\`\`\n\n---\n${downloadLine}`
  } else if (languageTag) {
    markdownContent = `\`\`\`${languageTag}\n${fileContent}\n\`\`\`\n\n---\n${downloadLine}`
  } else {
    markdownContent = `${fileContent}\n\n---\n${downloadLine}`
  }

  return {
    url: finalUrl,
    fileName,
    fileSize: stat.size,
    mimeType,
    content: fileContent,
    markdownContent,
  }
}

/** Upload a generated file to Vercel Blob and return a proxy URL.
 *  Requires BLOB_READ_WRITE_TOKEN to be set. Falls back to local URL
 *  if Blob token is not available.
 *  @deprecated Use generateFile() which handles Blob upload automatically. */
export async function uploadGeneratedFile(filePath: string): Promise<{
  url: string
  fileName: string
  fileSize: number
  mimeType: string
}> {
  const blobToken = process.env.BLOB_READ_WRITE_TOKEN
  if (!blobToken) {
    // Fallback: local file path
    const fileName = path.basename(filePath)
    const stat = fs.statSync(filePath)
    return { url: `${GENERATED_FILES_BASE}/${fileName}`, fileName, fileSize: stat.size, mimeType: "application/octet-stream" }
  }

  try {
    const fileBuffer = fs.readFileSync(filePath)
    const fileName = path.basename(filePath)
    const blob = await fetch("https://api.vercel.com/v1/blob/upload", {
      method: "POST",
      headers: {
        Authorization: `Bearer ${blobToken}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        files: [{ data: fileBuffer.toString("base64"), filename: fileName }],
      }),
    })

    if (!blob.ok) {
      throw new Error(`Blob upload failed: ${blob.status}`)
    }

    const data = await blob.json()
    const blobUrl = data?.url || data?.blobUrl || data?.blobs?.[0]?.url || ""

    if (!blobUrl) {
      throw new Error("No URL returned from Blob upload")
    }

    const stat = fs.statSync(filePath)
    return { url: blobUrl, fileName, fileSize: stat.size, mimeType: "application/octet-stream" }
  } catch {
    // Fallback to local path
    const fileName = path.basename(filePath)
    const stat = fs.statSync(filePath)
    return { url: `${GENERATED_FILES_BASE}/${fileName}`, fileName, fileSize: stat.size, mimeType: "application/octet-stream" }
  }
}
