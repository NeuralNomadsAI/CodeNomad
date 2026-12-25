import { execFileSync } from "child_process"
import * as fs from "fs"
import * as path from "path"

/** Run an npx tool on a web page without a shell. These tools exit non-zero when they find problems. */
function runPageTool(tool: string, url: string, args: string[], cwd: string, timeout: number): string {
  const { protocol, href } = new URL(url)
  if (protocol !== "http:" && protocol !== "https:") throw new Error("Only http and https URLs can be checked")
  try {
    return execFileSync("npx", [tool, href, ...args], {
      cwd, timeout, encoding: "utf-8", maxBuffer: 10 * 1024 * 1024, stdio: ["ignore", "pipe", "ignore"],
    })
  } catch (err) {
    return String((err as { stdout?: string }).stdout ?? "")
  }
}

// ── Accessibility Testing Tools ──────────────────────────────────

export async function runA11yAudit(
  url: string,
  workspaceRoot: string,
  send?: (msg: string) => void,
): Promise<string> {
  if (send) send(JSON.stringify({ type: "stream", delta: "Running accessibility audit..." }))

  try {
    const output = runPageTool(
      "lighthouse",
      url,
      ["--quiet", "--output=json", "--only-categories=accessibility", "--chrome-flags=--headless --no-sandbox"],
      workspaceRoot,
      60000,
    )

    // Parse the lighthouse JSON output
    const match = output.match(/\{[^]*\}/)
    if (!match) return "Could not parse lighthouse output. Try running from a directory with a package.json."
    
    const data = JSON.parse(match[0])
    const a11y = data?.categories?.accessibility
    if (!a11y) return "Accessibility audit did not return results."

    const score = Math.round((a11y.score ?? 0) * 100)
    const audits = data?.audits || {}
    const failedAudits: string[] = []

    for (const [key, audit] of Object.entries(audits) as [string, any][]) {
      if (audit.score !== null && audit.score < 1 && audit.score !== undefined) {
        failedAudits.push(`- ${audit.title}: ${audit.description?.split(".")[0] || "issue found"}`)
      }
    }

    return [
      `**Accessibility Score: ${score}/100**`,
      score >= 90 ? "✅ Great! Passes accessibility guidelines." :
      score >= 50 ? "⚠️ Needs improvement." :
      "❌ Significant accessibility issues found.",
      "",
      failedAudits.length > 0
        ? `Issues found (${failedAudits.length}):\n${failedAudits.slice(0, 15).join("\n")}${failedAudits.length > 15 ? `\n... and ${failedAudits.length - 15} more` : ""}`
        : "No critical issues detected.",
    ].join("\n")
  } catch (err) {
    return `Accessibility audit error: ${(err as Error).message}. Ensure lighthouse is available via npx.`
  }
}

export async function checkA11yScan(
  url: string,
  workspaceRoot: string,
  send?: (msg: string) => void,
): Promise<string> {
  if (send) send(JSON.stringify({ type: "stream", delta: "Scanning for accessibility violations..." }))

  try {
    const output = runPageTool("axe", url, ["--show-errors"], workspaceRoot, 30000)

    // Parse axe JSON output (look for JSON block)
    const jsonMatch = output.match(/\{"violations":\[[\s\S]*?"inapplicable":\[[\s\S]*?\]\}/)
    if (!jsonMatch) return "Axe scan did not return results. Try: npx axe <url>"

    const data = JSON.parse(jsonMatch[0])
    const violations = data.violations || []
    const passes = data.passes || []
    const incomplete = data.incomplete || []

    if (violations.length === 0) {
      return [
        "✅ **No accessibility violations found!**",
        `Passed ${passes.length} checks.`,
        incomplete.length > 0 ? `${incomplete.length} items need manual review.` : "",
      ].filter(Boolean).join("\n")
    }

    const summary = violations.map((v: any) =>
      `- **${v.impact.toUpperCase()}**: ${v.help} (${v.nodes.length} nodes)\n  ${v.helpUrl || ""}`
    )

    return [
      `**${violations.length} violation(s) found**`,
      "",
      ...summary,
      "",
      `Passed: ${passes.length} | Incomplete: ${incomplete.length} | Violations: ${violations.length}`,
    ].join("\n")
  } catch (err) {
    return `Axe scan error: ${(err as Error).message}. Install with: npx axe`
  }
}

export async function checkColorContrast(
  filePath: string,
  workspaceRoot: string,
): Promise<string> {
  const fullPath = path.isAbsolute(filePath) ? filePath : path.join(workspaceRoot, filePath)
  if (!fs.existsSync(fullPath)) return `File not found: ${filePath}`

  try {
    const content = fs.readFileSync(fullPath, "utf-8")

    // Extract hex/rgb color pairs from common patterns
    const colorPatterns = [
      ...content.matchAll(/(?:color|background|background-color|border-color|outline-color)\s*:\s*([^;]+)/gi),
    ]

    const colors = new Set<string>()
    for (const [, value] of colorPatterns) {
      const hexMatch = value.match(/#([0-9a-fA-F]{3,8})\b/g)
      if (hexMatch) hexMatch.forEach((c) => colors.add(c))
      const rgbMatch = value.match(/rgb[a]?\([^)]+\)/g)
      if (rgbMatch) rgbMatch.forEach((c) => colors.add(c))
    }

    if (colors.size < 2) {
      return `Found ${colors.size} color(s) in ${path.basename(fullPath)}. Need at least 2 for contrast checking.\nColors: ${Array.from(colors).join(", ")}`
    }

    return [
      `**Color Contrast Check**: ${path.basename(fullPath)}`,
      `Found ${colors.size} color value(s).`,
      "",
      "For manual contrast check:",
      "- Use https://webaim.org/resources/contrastchecker/",
      "- Normal text (AA): 4.5:1 | Large text (AA): 3:1 | AAA: 7:1",
      "",
      `Detected colors:\n${Array.from(colors).map((c) => `  - ${c}`).join("\n")}`,
    ].join("\n")
  } catch (err) {
    return `Color contrast check error: ${(err as Error).message}`
  }
}
