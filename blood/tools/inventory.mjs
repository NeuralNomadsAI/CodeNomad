// Lists every route, event and agent tool of the Rust server and of the Blood one, from their sources.
// Usage: node blood/tools/inventory.mjs [--all | --json] [--rust <repository>]
// Without --all: only what one side declares and the other does not. --rust reads the Rust sources of another checkout.
import { readFileSync, readdirSync } from "node:fs"
import { join, relative } from "node:path"
import { fileURLToPath } from "node:url"

const root = fileURLToPath(new URL("../..", import.meta.url))
const other = process.argv.indexOf("--rust")
const rustRoot = other < 0 ? root : process.argv[other + 1]
const sources = (folder, ext, from = root) => readdirSync(join(from, folder), { recursive: true })
  .map((f) => join(folder, f).replaceAll("\\", "/"))
  .filter((f) => f.endsWith(ext) && !/(^|\/|_)(tests?|fake_tests|regression\w*|fixture)(\/|\.|_)|\/bench\.rs$|_tests\.|form_fixture|proof_read|mutation_race/.test(f))
  // Inline test modules close a Rust file.
  .map((f) => [f, readFileSync(join(from, f), "utf8").replaceAll("\r", "").split(/\n#\[cfg\(test\)\]\n(?:pub )?mod \w+ ?\{/)[0]])

const rust = [...sources("packages/server-rs/src", ".rs", rustRoot), ...sources("crates/codenomad-missions/src", ".rs", rustRoot)]
const blood = [...sources("blood/server", ".blood"), ...sources("blood/missions", ".blood")]

// Tool definitions a Rust file takes from a JSON file beside it.
for (const [file, text] of [...rust])
  for (const m of text.matchAll(/include_str!\("(\w+\.json)"\)/g)) {
    const json = join(file, "..", m[1]).replaceAll("\\", "/")
    rust.push([json, readFileSync(join(rustRoot, json), "utf8")])
  }

const constants = (files) => {
  const all = new Map()
  for (const [file, text] of files)
    for (const m of text.matchAll(/\b(?:const|let) (\w+)(?:: &str|: str)? = "([^"\n]*\/[^"\n]*)"/g)) {
      all.set(`${file}:${m[1]}`, m[2])
      if (/^[A-Z_]+$/.test(m[1])) all.set(m[1], m[2])
    }
  // One constant named after another.
  for (const [file, text] of files)
    for (const m of text.matchAll(/\bconst (\w+): &str = [\w:]*::(\w+);/g))
      if (all.has(m[2])) all.set(`${file}:${m[1]}`, all.get(m[2]))
  return all
}
// The argument list that opens at `at`, by its parentheses, strings skipped.
const group = (text, at) => {
  for (let i = at, depth = 0; i < text.length; i++) {
    if (text[i] === '"') while (++i < text.length && text[i] !== '"') i += text[i] === "\\"
    else if (text[i] === "(") depth++
    else if (text[i] === ")" && --depth === 0) return text.slice(at + 1, i)
  }
  return ""
}
const shape = (path) => path.replace(/\{\*\w+\}|\/\*$/g, (s) => (s.startsWith("/") ? "/*" : "*")).replace(/\{\w+\}|:\w+/g, ":x")
const routes = new Map()
const add = (side, method, path, file) => {
  const key = `${method} ${shape(path)}`
  const found = routes.get(key) ?? routes.set(key, {}).get(key)
  found[side] ??= relative(side === "rust" ? "packages/server-rs/src" : "blood", file).replaceAll("\\", "/")
}

const rustConst = constants(rust)
for (const [file, text] of rust)
  for (const m of text.matchAll(/\.route(?=\()/g)) {
    const args = group(text, m.index + m[0].length)
    const head = /^\s*(?:"([^"]*)"|([\w:]+))\s*,/.exec(args)
    if (!head) continue
    const path = head[1] ?? rustConst.get(`${file}:${head[2]}`) ?? rustConst.get(head[2].split("::").at(-1))
    if (!path) throw new Error(`${file}: unknown route ${head[2]}`)
    // What `.fallback(...)` answers is the refusal of the other methods, not a route.
    const rest = args.slice(head[0].length).replace(/\.fallback(?=\()[\s\S]*$/, "")
    const methods = [...rest.matchAll(/(?:^|[\s.:])(get|post|put|patch|delete|any)\(/g)].map((x) => x[1].toUpperCase())
    for (const method of methods) add("rust", method, path, file)
  }

const bloodConst = constants(blood)
for (const [file, text] of blood) {
  // A name or a literal, with `$NAME` inside, as this file writes it.
  const value = (word) => {
    const literal = word.startsWith('"') ? word.slice(1, -1) : bloodConst.get(`${file}:${word}`) ?? bloodConst.get(word)
    return literal?.replace(/\$\{?(\w+)\}?/g, (_, name) => (name !== "pattern" && value(name)) || `$${name}`)
  }
  // A route written with `$pattern` is one per first word of the list it is read from.
  const paths = (path) => path.includes("$pattern") ? [.../for \(pattern, \w+\) in \[([^\]]*)\]/.exec(text)[1].matchAll(/\("([\w/-]+)"/g)].map((p) => path.replace("$pattern", p[1])) : [path]
  for (const m of text.matchAll(/\bex\.on\(\.(\w+), ("[^"\n]*"|(?!full\b)\w+)\)/g))
    if (value(m[2])) for (const path of paths(value(m[2]))) add("blood", m[1].toUpperCase(), path, file)
  // `let full: str = "…"` before `ex.on(.Post, full)`.
  for (const m of text.matchAll(/let full: str = ("[^"\n]*")[\s\S]{0,80}?ex\.on\(\.(\w+), full\)/g))
    for (const path of paths(value(m[1]))) add("blood", m[2].toUpperCase(), path, file)
  // Missions keeps its routes in a table.
  if (file.endsWith("missions/routes.blood")) {
    const [, a, b, all, one] = /let \((\w+), (\w+)\) = \("([^"]*)", "([^"]*)"\)/.exec(text)
    for (const m of text.matchAll(/\(\.(\w+), ("[^"\n]*"|\w+)(?:\.clone\(\))?,/g)) {
      const path = (m[2].startsWith('"') ? m[2].slice(1, -1) : m[2]).replace(new RegExp(`^(\\$)?${a}\\b`), all).replace(new RegExp(`^(\\$)?${b}\\b`), one)
      if (path.startsWith("/")) add("blood", m[1].toUpperCase(), path, file)
    }
  }
  // The three bridges read `METHOD head` under their own name.
  if (file.endsWith("bridge/routes.blood"))
    for (const m of text.matchAll(/route == "(\w+) ([^"]+)"/g))
      for (const [name, places] of [["telegram", "chats"], ["slack", "channels"], ["discord", "channels"]])
        add("blood", m[1], `/api/${name}/${m[2].replace("$places", places).replace("*", ":x")}`, file)
}
// Event types: the dotted `type` of what a file that publishes writes.
const events = new Map()
for (const [file, text] of rust) {
  if (!/\bemit\w*\(|publish/.test(text) || /\/speech\//.test(file)) continue
  for (const m of text.matchAll(/"type"\s*:\s*"([a-zA-Z]+\.[a-zA-Z._]+)"/g)) events.set(m[1], relative("packages/server-rs/src", file))
}
const bloodText = blood.map(([, text]) => text.replaceAll('\\"', '"')).join("\n")

// Agent tools: a `name` followed by what describes a tool, with its definition when it is written as plain JSON.
const tools = (files) => {
  const found = new Map()
  for (const [file, text] of files) {
    // A Rust file holds JSON as it is; a Blood string escapes it.
    const plain = file.endsWith(".blood") ? text.replaceAll("\\n", "\n").replaceAll('\\"', '"') : text
    for (const m of plain.matchAll(/\{\s*"name"\s*:\s*"(\w+)"\s*,\s*"description"/g)) {
      let definition
      for (let i = m.index, depth = 0; i < plain.length; i++) {
        if (plain[i] === '"') while (++i < plain.length && plain[i] !== '"') i += plain[i] === "\\"
        else if (plain[i] === "{") depth++
        else if (plain[i] === "}" && --depth === 0) {
          try { definition = JSON.stringify(JSON.parse(plain.slice(m.index, i + 1))) } catch {}
          break
        }
      }
      found.set(m[1], definition ?? found.get(m[1]))
    }
  }
  return found
}

const written = (type) => bloodText.includes(`"${type}"`) || new RegExp(`\\$\\{?\\w+\\}?\\.${type.split(".")[1]}"`).test(bloodText)
const all = process.argv.includes("--all")
const report = (title, rows) => console.log(`\n## ${title} (${rows.length})\n${rows.join("\n")}`)
// What is matched by hand under a prefix: Rust declares it for any method.
const prefixes = blood.map(([, text]) => text).join("\n")
for (const [key, f] of routes) {
  const [method, path] = key.split(" ")
  if (method !== "ANY" || f.blood) continue
  const declared = [...routes].some(([other, o]) => o.blood && other.split(" ")[1] === path)
  const prefix = /^\/(api\/backends|sidecars|previews|workspaces)\b/.exec(path)?.[0]
  if (declared) f.blood = "(by method)"
  else if (prefix && prefixes.includes(`"${prefix}/`)) f.blood = "(by prefix)"
}
// A Blood route that a Rust one takes with a name in the same place is not Blood's own.
for (const [key, f] of routes) {
  if (f.rust) continue
  const [method, path] = key.split(" ")
  if ([...routes].some(([other, o]) => {
    const [m, p] = other.split(" ")
    if (!o.rust || (m !== method && m !== "ANY")) return false
    return new RegExp(`^${p.replaceAll(":x", "[^/]+").replace("/*", "/.*")}$`).test(path)
  })) f.rust = "(by name)"
}
// A wildcard of Blood stands for the names Rust spells out after the same start.
for (const [key, f] of [...routes]) {
  if (f.rust || !key.endsWith("/*")) continue
  for (const [other, o] of routes) if (o !== f && o.rust && other.startsWith(key.slice(0, -1))) { o.blood ??= f.blood; f.rust = "(spelled out)" }
}
const sorted = [...routes].sort(([a], [b]) => a.split(" ")[1].localeCompare(b.split(" ")[1]) || a.localeCompare(b))
if (process.argv.includes("--json")) {
  console.log(JSON.stringify([...routes].filter(([, f]) => f.rust).map(([key]) => key)))
  process.exit(0)
}
if (all) report("Routes", sorted.map(([key, f]) => `${key}  rust=${f.rust ?? "-"} blood=${f.blood ?? "-"}`))
else {
  report("Rust routes Blood does not declare", sorted.filter(([, f]) => !f.blood).map(([key, f]) => `${key}  ${f.rust}`))
  report("Blood routes Rust does not declare", sorted.filter(([, f]) => !f.rust).map(([key, f]) => `${key}  ${f.blood}`))
}
report(all ? "Events" : "Rust events Blood does not write", [...events].filter(([type]) => all || !written(type)).map(([type, file]) => `${type}  ${file}${all ? `  blood=${written(type) ? "yes" : "-"}` : ""}`).sort())
const [mine, theirs] = [tools(blood), tools(rust)]
if (all) report("Agent tools", [...theirs.keys()].sort().map((t) => `${t}  blood=${mine.has(t) ? "yes" : "-"}`))
else {
  report("Rust agent tools Blood does not define", [...theirs.keys()].filter((t) => !mine.has(t)))
  report("Blood agent tools Rust does not define", [...mine.keys()].filter((t) => !theirs.has(t)))
  report("Agent tools defined differently", [...theirs].filter(([t, d]) => d && mine.get(t) && mine.get(t) !== d).map(([t]) => t))
}
console.log(`\nRust: ${[...routes.values()].filter((f) => f.rust).length} routes, ${events.size} events, ${theirs.size} tools`)
