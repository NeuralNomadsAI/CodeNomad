import assert from 'node:assert/strict'
import {createConnection} from 'node:net'

// Rune's mobile inspector replies with one line of JSON-RPC per command.
export async function request(port, method, params) {
  const socket = createConnection({host: '127.0.0.1', port, signal: AbortSignal.timeout(40_000)})
  const action = params.key ? `${method} ${params.key}` : method
  try {
    socket.setEncoding('utf8')
    socket.write(JSON.stringify({jsonrpc: '2.0', id: 1, method, params}) + '\n')
    let line = ''
    for await (const chunk of socket) {
      line += chunk
      if (!line.includes('\n')) continue
      const {result, error} = JSON.parse(line)
      assert(!error, `${action}: ${error?.message}`)
      return result
    }
    throw new Error(`Inspector disconnected during ${action}`)
  } finally {
    socket.destroy()
  }
}

function descendants(root) {
  const nodes = [root]
  for (const node of nodes) nodes.push(...(node.children ?? []))
  return nodes
}

export async function accessibility(port, within) {
  const tree = await request(port, 'tree', {})
  const nodes = descendants(tree.accessibility ?? tree.tree?.accessibility ?? tree)
  if (!within) return nodes
  const root = nodes.find(node => node.key === within)
  return root ? descendants(root) : []
}

export async function exerciseHtmlReader(port, capture) {
  const wait = async key => assert((await request(port, 'wait', {key, timeout: 35})).matched, key)
  const toggle = () => request(port, 'input', {type: 'tap', key: 'file-source-toggle', awaitFrame: true})
  await wait('file-html-preview-viewport')
  await toggle()
  await wait('file-editor')
  await capture('html-source')
  await toggle()
  await wait('file-html-preview-viewport')
  await capture('html-rendered')
  assert((await request(port, 'find', {key: 'file-html-preview-viewport'})).matched, 'Reader fell back to source')
}
