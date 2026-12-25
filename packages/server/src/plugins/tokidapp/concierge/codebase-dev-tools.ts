import { execFileSync, execSync } from "child_process"
import { fileURLToPath } from "url"
import { formatSearchResult, searchText } from "./text-search.js"
import * as fs from "fs"
import * as path from "path"

// ESM package — __dirname is not defined, so derive it from import.meta.url.
const __dirname = path.dirname(fileURLToPath(import.meta.url))

// ── Helpers ───────────────────────────────────────────────────

export async function captureGitDiff(workspaceRoot: string): Promise<string> {
  try {
    return execSync("git diff --cached --stat 2>/dev/null || echo '(no changes)'", {
      cwd: workspaceRoot, encoding: "utf-8", maxBuffer: 1024 * 1024,
    })
  } catch { return "(could not capture diff)" }
}

export async function checkDeployStatus(
  workspaceRoot: string,
): Promise<string> {
  try {
    const output = execSync("vercel list deployments --project starguard --limit 1 --yes 2>&1 || vercel --scope tokenizin-projects list deployments --limit 1 2>&1", {
      cwd: workspaceRoot,
      encoding: "utf-8",
      maxBuffer: 1024 * 1024,
      timeout: 15000,
    })
    const lines = output.trim().split("\n").filter(Boolean)
    const header = lines.find((l) => l.includes("vercel.app"))
    const state = lines.find((l) => l.includes("Ready") || l.includes("Building") || l.includes("Error") || l.includes("Canceled"))
    return [
      header ? `Latest: ${header}` : "",
      state ? `State: ${state.trim()}` : "",
      output.length > 0 ? `\n${output.split("\n").slice(-5).join("\n")}` : "",
    ].filter(Boolean).join("\n").trim() || "Could not fetch deploy status."
  } catch {
    return "Could not fetch deploy status."
  }
}

// ── Tool Functions ────────────────────────────────────────────

// Stop words to filter out when AI passes the full user message verbatim
export const STOP_WORDS = new Set([
  'i', 'a', 'an', 'the', 'and', 'or', 'but', 'in', 'on', 'at', 'to', 'for',
  'of', 'with', 'by', 'from', 'as', 'is', 'was', 'are', 'were', 'be', 'been',
  'being', 'has', 'have', 'had', 'do', 'does', 'did', 'will', 'would', 'could',
  'should', 'may', 'might', 'can', 'shall', 'need', 'want', 'like', 'just',
  'also', 'very', 'too', 'so', 'if', 'then', 'than', 'that', 'this', 'these',
  'those', 'it', 'its', 'my', 'your', 'our', 'we', 'he', 'she', 'they', 'me',
  'you', 'us', 'no', 'not', 'nor', 'about', 'into', 'over', 'after', 'before',
  'between', 'under', 'above', 'below', 'out', 'off', 'up', 'down', 'how',
  'what', 'when', 'where', 'which', 'who', 'whom', 'why', 'all', 'any', 'each',
  'every', 'both', 'few', 'more', 'most', 'some', 'such', 'only', 'own', 'same',
  'here', 'there', 'now', 'then', 'tell', 'show', 'find', 'look', 'read',
  'please', 'help', 'start', 'begin', 'first', 'next', 'last', 'finally',
  'step', 'through', 'across', 'along', 'around', 'back', 'because', 'been',
  'during', 'end', 'far', 'get', 'going', 'got', 'make', 'made', 'much',
  'must', 'never', 'once', 'other', 'quite', 'rather', 'really', 'still',
  'well', 'yet', 'investigate', 'search', 'examine', 'understand', 'explain',
  'describe', 'check', 'verify', 'confirm', 'ensure', 'guarantee', 'provide',
  'give', 'take', 'use', 'using', 'used', 'via', 'way', 'ways', 'thing',
  'things', 'something', 'anything', 'everything', 'nothing', 'does', 'done',
  'doing', 'going', 'gone', 'goes', 'came', 'come', 'coming', 'bring',
  'brings', 'brought', 'without', 'within', 'whether', 'while', 'whole',
  'though', 'think', 'thanks', 'thank', 'say', 'says', 'said', 'see', 'seen',
  'saw', 'know', 'known', 'knew', 'new', 'old', 'big', 'small', 'large',
  'long', 'short', 'high', 'low', 'good', 'bad', 'best', 'worst', 'better',
  'worse', 'every', 'each', 'either', 'neither', 'enough', 'else', 'ever',
  'always', 'usually', 'often', 'sometimes', 'rarely', 'seldom', 'already',
  'yet', 'just', 'about', 'almost', 'nearly', 'really', 'actually', 'pretty',
  'quite', 'rather', 'somewhat', 'total', 'completely', 'entirely',
  'absolutely', 'perfectly', 'fully', 'partially', 'partly', 'largely',
  'mainly', 'mostly', 'primarily', 'mainly', 'running', 'running',
  'walk', 'walking', 'walked', 'run', 'ran',
])

export async function investigateCodebase(
  query: string,
  workspaceRoot: string,
  send?: (msg: string) => void,
): Promise<string> {
  if (send) send(JSON.stringify({ type: "stream", delta: "Searching the codebase..." }))

  try {
    const result = searchText(
      query,
      {
        roots: [workspaceRoot],
        extensions: [".ts", ".tsx", ".js", ".jsx", ".css", ".json"],
        excludeDirs: [
          "node_modules", ".next", ".git", "dist", "build", "coverage",
          ".turbo", "playwright-report", "test-results", "codenomad",
        ],
        maxFiles: 12,
        snippetsPerFile: 3,
      },
      STOP_WORDS,
    )
    return formatSearchResult(result, { relativeTo: workspaceRoot, label: "file(s)" })
  } catch (err) {
    return `Codebase search failed: ${(err as Error).message}`
  }
}

export async function generateFeature(
  prompt: string,
  workspaceRoot: string,
  send?: (msg: string) => void,
): Promise<string> {
  if (send) send(JSON.stringify({ type: "stream", delta: "Generating feature..." }))

  const filesCreated: string[] = []

  try {
    if (/page|route/i.test(prompt)) {
      const match = prompt.match(/(\w+)\s*page/i) || prompt.match(/add\s+(?:a\s+)?(\w+)/i)
      const pageName = match ? match[1].toLowerCase() : "new-feature"
      const dir = path.join(workspaceRoot, "src", "app", pageName)
      fs.mkdirSync(dir, { recursive: true })

      const pageContent = [
        "'use client'",
        "",
        `export default function ${pageName.charAt(0).toUpperCase() + pageName.slice(1)}Page() {`,
        "  return (",
        `    <div className="p-8">`,
        `      <h1 className="text-2xl font-bold text-white">${pageName.charAt(0).toUpperCase() + pageName.slice(1)}</h1>`,
        `      <p className="text-gray-400 mt-2">Generated by TokiDAPP Concierge</p>`,
        "    </div>",
        "  )",
        "}",
        "",
      ].join("\n")

      fs.writeFileSync(path.join(dir, "page.tsx"), pageContent)
      filesCreated.push(`src/app/${pageName}/page.tsx`)
    }

    if (/component/i.test(prompt)) {
      const match = prompt.match(/(\w+)\s*component/i) || prompt.match(/component\s+(\w+)/i)
      const compName = match ? match[1] : "GeneratedComponent"
      const compPascal = compName.charAt(0).toUpperCase() + compName.slice(1)

      const componentContent = [
        "'use client'",
        "",
        `export function ${compPascal}({ className = "" }: { className?: string }) {`,
        "  return (",
        `    <div className={\`p-4 rounded-xl border border-white/10 bg-white/5 \${className}\`}>`,
        `      <p className="text-gray-400">${compPascal}</p>`,
        "    </div>",
        "  )",
        "}",
        "",
      ].join("\n")

      const compDir = path.join(workspaceRoot, "src", "components")
      fs.mkdirSync(compDir, { recursive: true })
      fs.writeFileSync(path.join(compDir, `${compPascal}.tsx`), componentContent)
      filesCreated.push(`src/components/${compPascal}.tsx`)
    }

    if (filesCreated.length === 0) {
      return "Please be more specific. Try: 'Add a metrics page' or 'Create a Dashboard component'"
    }

    return [
      `Created ${filesCreated.length} file(s):`,
      "",
      ...filesCreated.map((f) => `- ${f}`),
      "",
      "Run `bun run type-check` to verify.",
    ].join("\n")
  } catch (err) {
    return `Error: ${(err as Error).message}`
  }
}

export async function runTests(
  workspaceRoot: string,
  send?: (msg: string) => void,
  timeout?: number,
): Promise<string> {
  if (send) send(JSON.stringify({ type: "stream", delta: "Running tests..." }))

  try {
    const startTime = Date.now()
    let output: string
    try {
      output = execSync("bun run test 2>&1", {
        cwd: workspaceRoot, encoding: "utf-8", maxBuffer: 1024 * 1024, timeout: timeout ?? 120000,
      })
    } catch (e: any) {
      output = e.stdout || e.message || "Test execution failed"
    }

    const duration = ((Date.now() - startTime) / 1000).toFixed(1)
    const passMatch = output.match(/(\d+)\s+passed/i)
    const failMatch = output.match(/(\d+)\s+failed/i)
    const passed = passMatch ? passMatch[1] : "?"
    const failed = failMatch ? failMatch[1] : "0"

    return [
      `Tests completed in ${duration}s`,
      `Passed: ${passed} | Failed: ${failed}`,
      failed !== "0" ? "Some tests failed." : "All tests passing!",
      "",
      "--- Last 20 lines ---",
      output.split("\n").slice(-20).join("\n"),
    ].join("\n")
  } catch (err) {
    return `Error: ${(err as Error).message}`
  }
}

export async function gitStatus(workspaceRoot: string): Promise<string> {
  try {
    const branch = execSync("git rev-parse --abbrev-ref HEAD", { cwd: workspaceRoot, encoding: "utf-8" }).trim()
    const status = execSync("git status --short", { cwd: workspaceRoot, encoding: "utf-8" }).trim()
    const log = execSync("git log --oneline -5", { cwd: workspaceRoot, encoding: "utf-8" }).trim()
    const filesChanged = status ? status.split("\n").length : 0

    return [
      `Branch: ${branch}`,
      `Uncommitted: ${filesChanged} file(s)`,
      status ? `\n${status}` : "\n   (clean)",
      "",
      "--- Recent commits ---",
      log,
    ].join("\n")
  } catch (err) {
    return `Error: ${(err as Error).message}`
  }
}

export async function gitCommitPush(
  commitMsg: string,
  workspaceRoot: string,
  starguardBase: string,
  send?: (msg: string) => void,
): Promise<string> {
  if (send) send(JSON.stringify({ type: "stream", delta: "Committing changes..." }))

  try {
    const diff = await captureGitDiff(workspaceRoot)
    const branch = execSync("git rev-parse --abbrev-ref HEAD", { cwd: workspaceRoot, encoding: "utf-8" }).trim()
    execSync("git add -A", { cwd: workspaceRoot, encoding: "utf-8" })
    // No shell: the message comes from users and models
    execFileSync("git", ["commit", "-m", commitMsg], { cwd: workspaceRoot, encoding: "utf-8" })

    if (send) send(JSON.stringify({ type: "stream", delta: "Pushing to remote..." }))
    execFileSync("git", ["push", "origin", branch], { cwd: workspaceRoot, encoding: "utf-8", timeout: 30000 })

    const hash = execSync("git rev-parse HEAD", { cwd: workspaceRoot, encoding: "utf-8" }).trim()

    // Store diff as blob if starguardBase configured
    try {
      await fetch(`${starguardBase}/api/tokidapp/deploy-status`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          action: "store_diff",
          commitHash: hash,
          commitMsg,
          diff,
          branch,
        }),
      })
    } catch { /* non-critical */ }

    return `Committed and pushed: ${hash.slice(0, 7)} on ${branch}\n\nFiles changed:\n${diff}`
  } catch (err) {
    return `Git error: ${(err as Error).message}`
  }
}

export async function triggerVercelDeploy(
  workspaceRoot: string,
  send?: (msg: string) => void,
): Promise<string> {
  if (send) send(JSON.stringify({ type: "stream", delta: "Triggering Vercel deploy..." }))

  try {
    const output = execSync("vercel deploy --prod --yes 2>&1", {
      cwd: workspaceRoot,
      encoding: "utf-8",
      maxBuffer: 1024 * 1024,
      timeout: 300000,
    })
    const urlMatch = output.match(/https:\/\/[^\s]+\.vercel\.app/)
    const url = urlMatch ? urlMatch[0] : "(see build output)"
    return `Deploy triggered. Preview: ${url}\n\nBuild output:\n${output.split("\n").slice(-10).join("\n")}`
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err)
    return `Deploy error: ${msg}`
  }
}

// ── Read File ────────────────────────────────────────────────────

export async function readFileContent(
  filePath: string,
  workspaceRoot: string,
  send?: (msg: string) => void,
): Promise<string> {
  const fullPath = path.isAbsolute(filePath) ? filePath : path.join(workspaceRoot, filePath)
  if (!fs.existsSync(fullPath)) return `File not found: ${filePath}`
  
  try {
    const stat = fs.statSync(fullPath)
    if (stat.isDirectory()) {
      const entries = fs.readdirSync(fullPath)
      return [
        `📁 **${filePath}/** (directory, ${entries.length} entries)`,
        "",
        ...entries.map((e) => {
          const isDir = fs.statSync(path.join(fullPath, e)).isDirectory()
          return `${isDir ? "📁" : "📄"} ${e}${isDir ? "/" : ""}`
        }),
      ].join("\n")
    }

    const content = fs.readFileSync(fullPath, "utf-8")
    const lines = content.split("\n")
    
    // Truncate very large files
    const maxLines = 200
    const truncated = lines.length > maxLines
    const display = truncated ? lines.slice(0, maxLines) : lines

    if (send) send(JSON.stringify({ type: "stream", delta: `Reading ${path.basename(fullPath)} (${display.length} of ${lines.length} lines)...` }))

    return [
      `📄 **${filePath}** (${lines.length} lines, ${(stat.size / 1024).toFixed(1)}KB)`,
      "",
      "```",
      ...display,
      truncated ? `... (${lines.length - maxLines} more lines. Use a more specific search to narrow down.)` : "",
      "```",
    ].filter(Boolean).join("\n")
  } catch (err) {
    return `Error reading file: ${(err as Error).message}`
  }
}

// ── Lint & TypeScript ────────────────────────────────────────────

export async function runLint(
  workspaceRoot: string,
  send?: (msg: string) => void,
): Promise<string> {
  if (send) send(JSON.stringify({ type: "stream", delta: "Running linter..." }))

  try {
    let output: string
    try {
      output = execSync("bun run lint 2>&1 || true", {
        cwd: workspaceRoot, encoding: "utf-8", maxBuffer: 1024 * 1024, timeout: 60000,
      })
    } catch (e: any) {
      output = e.stdout || e.message || "Lint execution failed"
    }

    const lines = output.split("\n").filter(Boolean)
    const errorCount = lines.filter((l) => l.includes("error")).length
    const warningCount = lines.filter((l) => l.includes("warning")).length

    return [
      `**Lint Results**`,
      `Errors: ${errorCount} | Warnings: ${warningCount}`,
      errorCount + warningCount === 0 ? "✅ Clean!" : "",
      "",
      ...lines.slice(-30),
    ].filter(Boolean).join("\n")
  } catch (err) {
    return `Lint error: ${(err as Error).message}`
  }
}

export async function runTypeCheck(
  workspaceRoot: string,
  send?: (msg: string) => void,
): Promise<string> {
  if (send) send(JSON.stringify({ type: "stream", delta: "Running TypeScript type check..." }))

  try {
    const startTime = Date.now()
    let output: string
    
    // Try bun first, fall back to npx tsc
    try {
      output = execSync("bun run type-check 2>&1 || bunx tsc --noEmit 2>&1 || npx --yes tsc --noEmit 2>&1", {
        cwd: workspaceRoot, encoding: "utf-8", maxBuffer: 1024 * 1024, timeout: 120000,
      })
    } catch (e: any) {
      output = e.stdout || e.message || "Type check failed"
    }

    const duration = ((Date.now() - startTime) / 1000).toFixed(1)
    const errorMatch = output.match(/Found\s+(\d+)\s+error/i) || output.match(/(\d+)\s+error/i)
    const errors = errorMatch ? parseInt(errorMatch[1]) : 0

    const clean = output.includes(" TS") === false || output.trim() === ""
    
    return [
      `**TypeScript Type Check** (${duration}s)`,
      errors > 0 ? `Found ${errors} type error(s).` : "✅ No type errors!",
      "",
      ...(errors > 0 ? output.split("\n").slice(-20) : []),
    ].join("\n")
  } catch (err) {
    return `Type check error: ${(err as Error).message}`
  }
}

// ── Git Branch ───────────────────────────────────────────────────

/** Throws unless `name` is a valid branch name, which also rules out git options such as "-f". */
function assertBranchName(name: string, cwd: string): void {
  try {
    execFileSync("git", ["check-ref-format", `refs/heads/${name}`], { cwd, stdio: "ignore" })
    if (!name.startsWith("-")) return
  } catch { /* reported below */ }
  throw new Error(`"${name}" is not a valid branch name`)
}

export async function gitBranchAction(
  action: string,
  branchName: string | undefined,
  workspaceRoot: string,
): Promise<string> {
  try {
    if (branchName) assertBranchName(branchName, workspaceRoot)
    switch (action) {
      case "list": {
        const branches = execSync("git branch", { cwd: workspaceRoot, encoding: "utf-8" })
        const current = execSync("git rev-parse --abbrev-ref HEAD", { cwd: workspaceRoot, encoding: "utf-8" }).trim()
        return [
          `**Branches** (current: ${current})`,
          "",
          branches.split("\n").map((b) => b.trim()).filter(Boolean).map((b) =>
            b.startsWith("*") ? `* **${b.slice(2)}**` : `  ${b}`
          ).join("\n"),
        ].join("\n")
      }

      case "create": {
        if (!branchName) return "Branch name required for create action."
        execFileSync("git", ["checkout", "-b", branchName], { cwd: workspaceRoot, encoding: "utf-8" })
        return `✅ Created and switched to branch: \`${branchName}\``
      }

      case "switch": {
        if (!branchName) return "Branch name required for switch action."
        // "--": never fall back to reverting files that share the name
        execFileSync("git", ["checkout", branchName, "--"], { cwd: workspaceRoot, encoding: "utf-8" })
        return `✅ Switched to branch: \`${branchName}\``
      }

      case "delete": {
        if (!branchName) return "Branch name required for delete action."
        execFileSync("git", ["branch", "-d", branchName], { cwd: workspaceRoot, encoding: "utf-8" })
        return `✅ Deleted branch: \`${branchName}\``
      }

      default:
        return `Unknown git branch action: ${action}. Supported: list, create, switch, delete`
    }
  } catch (err) {
    return `Git branch error: ${(err as Error).message}`
  }
}

// ── Sepolia Deployments ──────────────────────────────────────────

/** Return known Sepolia testnet contract addresses for the StarCARD ecosystem. */
export async function getSepoliaDeployments(): Promise<string> {
  try {
    const filePath = path.join(__dirname, "../../../../../src/data/sepolia-deployments.ts")
    const absPath = path.resolve(filePath)
    if (!fs.existsSync(absPath)) {
      return "Sepolia deployments file not found."
    }
    const content = fs.readFileSync(absPath, "utf-8")
    // Extract just the deployment map
    const mapMatch = content.match(/(?:export\s+)?(?:const|let|var)\s+\w+\s*=\s*({[\s\S]*?})\s*(?:as\s+const)?\s*;?/m)
    if (mapMatch) {
      return `Sepolia deployments:\n\n\`\`\`\n${mapMatch[1].slice(0, 2000)}\n\`\`\``
    }
    return `Sepolia deployments file found but could not parse.\n\n\`\`\`\n${content.slice(0, 2000)}\n\`\`\``
  } catch (err) {
    return `Error reading deployments: ${(err as Error).message}`
  }
}
