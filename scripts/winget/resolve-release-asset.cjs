#!/usr/bin/env node

const crypto = require("node:crypto")
const fs = require("node:fs")
const { Readable } = require("node:stream")

function printHelp() {
  console.log(`Usage: node scripts/winget/resolve-release-asset.cjs [options]

Options:
  --repo <owner/repo>                 GitHub repository that owns the release
  --release-id <id>                   Numeric GitHub release id
  --tag <tag>                         Release tag (used for version derivation)
  --asset-name-template <template>    Expected asset template, use {version} placeholder
  --asset-regex <regex>               Override exact-match template with a regex
  --timeout-seconds <seconds>         Total polling timeout (default: 900)
  --poll-interval-seconds <seconds>   Poll interval (default: 15)
  --token <token>                     Optional GitHub token for release API calls
  --github-output <path>              Write GitHub Actions outputs to this file
  --json                              Print JSON result to stdout
  --help                              Show this message
`)
}

function parseArgs(argv) {
  const args = {}
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index]
    if (arg === "--help") {
      args.help = true
      continue
    }
    if (arg === "--json") {
      args.json = true
      continue
    }
    if (!arg.startsWith("--")) {
      throw new Error(`Unexpected argument: ${arg}`)
    }
    const key = arg.slice(2)
    const value = argv[index + 1]
    if (!value || value.startsWith("--")) {
      throw new Error(`Missing value for --${key}`)
    }
    args[key] = value
    index += 1
  }
  return args
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms))
}

function escapeRegex(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
}

function normalizeVersionFromTag(tag) {
  if (!tag) {
    throw new Error("A release tag is required to derive the package version")
  }
  return tag.replace(/^(?:rune-)?v/, "")
}

const setupTemplate = "CodeNomad-windows-x64-{version}-setup.exe"
const legacyRuneTemplate = "CodeNomad-Rune-windows-x64-{version}-setup.exe"

function defaultInstallerTemplate(version, runeTag) {
  if (Number(version.split(".")[0]) >= 2) return setupTemplate
  return runeTag ? legacyRuneTemplate : "CodeNomad-Tauri-windows-x64-{version}.exe"
}

function installerName(template, version) {
  return template.replaceAll("{version}", () => version)
}

function buildMatcher({ tag, version, assetNameTemplate, repositoryTemplate, assetRegex }) {
  if (assetRegex) {
    return {
      description: assetRegex,
      regex: new RegExp(assetRegex),
    }
  }

  const runeTag = /^rune-v/i.test(tag)
  const template =
    assetNameTemplate || (!runeTag && repositoryTemplate) || defaultInstallerTemplate(version, runeTag)
  if (!template.includes("{version}")) {
    throw new Error("asset-name-template must include the {version} placeholder")
  }

  const expectedName = installerName(template, version)

  return {
    description: expectedName,
    regex: new RegExp(`^${escapeRegex(expectedName)}$`),
  }
}

function classifyRuneInstaller(tag, name, version) {
  const runeTag = /^rune-v/i.test(tag)
  if (runeTag || /^CodeNomad-Rune-/i.test(name)) {
    const expected = runeTag ? defaultInstallerTemplate(version, runeTag) : legacyRuneTemplate
    if (name !== installerName(expected, version)) {
      throw new Error("Rune release requires its exact Windows installer name")
    }
    return true
  }
  return name === installerName(setupTemplate, version)
}

async function githubJson(url, token, fetch, signal) {
  const response = await fetch(url, {
    signal,
    headers: {
      Accept: "application/vnd.github+json",
      "User-Agent": "CodeNomad-winget-release-automation",
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
    },
  })

  if (!response.ok) {
    const body = await response.text()
    throw new Error(`GitHub API request failed (${response.status}): ${body}`)
  }

  return response.json()
}

async function downloadAndHash(url, fetch) {
  const response = await fetch(url)
  if (!response.ok || !response.body) {
    throw new Error(`Asset download failed (${response.status})`)
  }

  const hash = crypto.createHash("sha256")
  const stream = Readable.fromWeb(response.body)

  for await (const chunk of stream) {
    hash.update(chunk)
  }

  return hash.digest("hex").toUpperCase()
}

async function main({
  argv = process.argv.slice(2),
  env = process.env,
  fetch = globalThis.fetch,
  now = Date.now,
  wait = sleep,
} = {}) {
  const args = parseArgs(argv)
  if (args.help) {
    printHelp()
    return
  }

  const repo = args.repo
  const releaseId = args["release-id"]
  const tag = args.tag
  const timeoutSeconds = Number(args["timeout-seconds"] || 900)
  const pollIntervalSeconds = Number(args["poll-interval-seconds"] || 15)

  if (!repo || !releaseId || !tag) {
    throw new Error("--repo, --release-id, and --tag are required")
  }

  const version = normalizeVersionFromTag(tag)
  const matcher = buildMatcher({
    tag,
    version,
    assetNameTemplate: args["asset-name-template"] || env.WINGET_ASSET_NAME_TEMPLATE_INPUT,
    repositoryTemplate: env.WINGET_WINDOWS_ASSET_NAME_TEMPLATE,
    assetRegex: args["asset-regex"],
  })

  const deadline = now() + timeoutSeconds * 1000
  const signal = AbortSignal.timeout(Math.ceil(timeoutSeconds * 1000))
  const releaseUrl = `https://api.github.com/repos/${repo}/releases/${releaseId}`
  const token = args.token || env.GITHUB_TOKEN || ""

  let release
  let asset

  while (now() < deadline) {
    try {
      release = await githubJson(releaseUrl, token, fetch, signal)
    } catch (error) {
      if (signal.aborted) break
      throw error
    }
    if (now() >= deadline) break
    const matches = (release.assets || []).filter(
      (candidate) => matcher.regex.test(candidate.name) && candidate.state === "uploaded" && candidate.size > 0,
    )

    if (matches.length === 1) {
      asset = matches[0]
      break
    }

    if (matches.length > 1) {
      throw new Error(`Matched multiple assets for ${matcher.description}: ${matches.map((item) => item.name).join(", ")}`)
    }

    const visibleAssets = (release.assets || []).map((item) => item.name).join(", ") || "no assets"
    console.error(`Waiting for release asset ${matcher.description} on ${repo}@${tag}; currently saw ${visibleAssets}`)
    const remaining = deadline - now()
    if (remaining > 0) await wait(Math.min(pollIntervalSeconds * 1000, remaining))
  }

  if (!asset || !release) {
    throw new Error(`Timed out after ${timeoutSeconds}s waiting for release asset ${matcher.description}`)
  }

  const isRune = classifyRuneInstaller(tag, asset.name, version)
  const sha256 = await downloadAndHash(asset.browser_download_url, fetch)
  const result = {
    asset_name: asset.name,
    asset_regex: matcher.regex.source,
    asset_sha256: sha256,
    asset_url: asset.browser_download_url,
    is_rune: isRune,
    release_url: release.html_url,
    tag_name: release.tag_name,
    version,
  }

  if (args["github-output"]) {
    const lines = Object.entries(result).map(([key, value]) => `${key}=${value}`)
    await fs.promises.appendFile(args["github-output"], `${lines.join("\n")}\n`, "utf8")
  }

  if (args.json) {
    console.log(JSON.stringify(result, null, 2))
  } else {
    console.error(`Resolved ${result.asset_name} (${result.asset_sha256})`)
  }
  return result
}

if (require.main === module) {
  main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error))
    process.exitCode = 1
  })
}

module.exports = { buildMatcher, normalizeVersionFromTag, classifyRuneInstaller, main }
