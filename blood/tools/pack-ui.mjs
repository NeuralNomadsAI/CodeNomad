// Appends the built web interface to a program, which serves it from there (server/web): the files, one
// `name<tab>length` line for each, the length of those lines in 16 hex digits, and a mark.
// Usage: node pack-ui.mjs <program> <public folder>
import fs from 'node:fs'
import path from 'node:path'

const [program, folder] = process.argv.slice(2)
for (const page of ['index.html', 'remote-pair.html']) if (!fs.existsSync(path.join(folder, page))) throw new Error(`${folder} is not the built interface: no ${page}`)
let lines = ''
for (const entry of fs.readdirSync(folder, { recursive: true, withFileTypes: true })) {
  if (!entry.isFile()) continue
  const file = path.join(entry.parentPath ?? entry.path, entry.name)
  const bytes = fs.readFileSync(file)
  fs.appendFileSync(program, bytes)
  lines += `${path.relative(folder, file).replaceAll('\\', '/')}\t${bytes.length}\n`
}
fs.appendFileSync(program, `${lines}${Buffer.byteLength(lines).toString(16).padStart(16, '0')}CNPUBLIC`)
