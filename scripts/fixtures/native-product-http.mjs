import assert from "node:assert/strict"

export async function jsonResponse(response, status = 200) {
  const body = await response.text()
  assert.equal(response.status, status, `${response.url}: ${body}`)
  return body ? JSON.parse(body) : undefined
}

export const jsonRequest = (method, body) => ({
  method, headers: { "content-type": "application/json" }, body: JSON.stringify(body),
})

// Catalog install can spend 15 s acquiring the daemon and 12 s reading inventory
// before the 20 s source-add deadline and its 5 s abort grace.
export const pluginSourcePost = body => ({
  ...jsonRequest("POST", body), signal: AbortSignal.timeout(60_000),
})

export function workspaceApi({ fetch }, workspace) {
  const base = `/api/workspaces/${workspace.id}`
  const location = { directory: workspace.location.directory }
  return {
    location,
    read: name => fetch(`${base}/${name}?${new URLSearchParams(location)}`).then(response => jsonResponse(response)),
    send: (name, method, body, status = 200) => {
      const payload = { location, ...body }
      const request = name === "plugin-sources" && method === "POST"
        ? pluginSourcePost(payload)
        : jsonRequest(method, payload)
      return fetch(`${base}/${name}`, request).then(response => jsonResponse(response, status))
    },
  }
}
