import assert from "node:assert/strict"

export async function jsonResponse(response, status = 200) {
  const body = await response.text()
  assert.equal(response.status, status, `${response.url}: ${body}`)
  return body ? JSON.parse(body) : undefined
}

export const jsonRequest = (method, body) => ({
  method, headers: { "content-type": "application/json" }, body: JSON.stringify(body),
})

export function workspaceApi({ fetch }, workspace) {
  const base = `/api/workspaces/${workspace.id}`
  const location = { directory: workspace.location.directory }
  return {
    location,
    read: name => fetch(`${base}/${name}?${new URLSearchParams(location)}`).then(response => jsonResponse(response)),
    send: (name, method, body, status = 200) =>
      fetch(`${base}/${name}`, jsonRequest(method, { location, ...body })).then(response => jsonResponse(response, status)),
  }
}
