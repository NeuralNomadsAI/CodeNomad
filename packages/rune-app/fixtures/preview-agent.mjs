// The OpenCode end of the preview channel for one synthetic conversation.
// Only the app can answer commands; the fixture supplies no page state.
import assert from 'node:assert/strict'
import {randomUUID} from 'node:crypto'

export function previewAgent(sessionID, emit) {
  let connection, pending
  const control = (type, requestID) => emit(sessionID, 'rpc.experimental.browser.control', {
    connectionID: connection.id, type, requestID,
  })
  function close() {
    pending?.reject(Error(`Preview disconnected during ${pending.action.type}`))
    connection?.end()
    connection = undefined
  }
  function rpc(method, input, res, json) {
    if (!input?.connectionID) return json({}, 400)
    if (input.sessionID !== sessionID) return json({type: 'rpc.unavailable'}, 404)
    if (method === 'attach') {
      close()
      const peer = {id: input.connectionID, end: () => json({output: 'replaced'})}
      connection = peer
      res.once('close', () => {
        if (connection !== peer) return
        connection = undefined
        close()
      })
      control('attached')
      return
    }
    if (!connection || input.connectionID !== connection.id) return json({}, 409)
    if (method === 'state') {
      connection.ready = true
      return json({})
    }
    if (!pending || input.requestID !== pending.id) return json({}, 404)
    if (method === 'command') return json({output: {action: pending.action}})
    if (method === 'result') {
      json({})
      pending.resolve(input.outcome)
      return
    }
    return json({}, 404)
  }
  async function send(action) {
    assert(connection?.ready && !pending, 'Expected one command on the attached preview')
    const id = randomUUID()
    let timer
    try {
      const outcome = await new Promise((resolve, reject) => {
        pending = {id, action, resolve, reject}
        timer = setTimeout(() => reject(Error(`No preview reply to ${action.type}`)), 60_000)
        control('command', id)
      })
      assert.equal(outcome?.type, 'success', `${action.type}: ${outcome?.message ?? 'missing outcome'}`)
      return outcome.result
    } finally {
      clearTimeout(timer)
      pending = undefined
    }
  }
  return {rpc, send, ready: () => connection?.ready, close}
}
