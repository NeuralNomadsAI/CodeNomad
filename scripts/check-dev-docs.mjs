import { existsSync, readFileSync, readdirSync } from "node:fs"
import { resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { marked } from "marked"

const root = fileURLToPath(new URL("../", import.meta.url))
const docs = resolve(root, "dev-docs")
const { scripts } = JSON.parse(readFileSync(resolve(root, "package.json"), "utf8"))
const errors = new Set()
const files = readdirSync(docs).filter(name => name.endsWith(".md"))

for (const name of files) {
  const file = resolve(docs, name)
  const tokens = marked.lexer(readFileSync(file, "utf8"))
  marked.walkTokens(tokens, token => {
    if (token.type === "codespan") {
      const ref = token.text
      if (/^(packages|crates|scripts)\/[\w./-]+\.(rs|ts|mjs)$/.test(ref) && !ref.includes("/dist/")) {
        if (!existsSync(resolve(root, ref))) errors.add(`${name}: missing source ${ref}`)
      }
      if (/^(test|check|build):[\w:-]+$/.test(ref) && !Object.hasOwn(scripts, ref)) {
        errors.add(`${name}: missing package script ${ref}`)
      }
    }
    if (token.type === "link" || token.type === "image") {
      const target = token.href.split(/[?#]/, 1)[0]
      if (!target || /^(?:[a-z][\w+.-]*:|\/\/)/i.test(target)) return
      try {
        const path = resolve(target.startsWith("/") ? root : docs, decodeURIComponent(target.replace(/^\//, "")))
        if (!existsSync(path)) errors.add(`${name}: missing target ${target}`)
      } catch {
        errors.add(`${name}: invalid target ${target}`)
      }
    }
  })
}

for (const error of errors) console.error(error)
console.log(`Checked ${files.length} developer guides: ${errors.size} missing references.`)
if (errors.size) process.exitCode = 1
