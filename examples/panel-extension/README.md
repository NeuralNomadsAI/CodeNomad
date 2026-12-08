# HTML panel package example

This MIT-licensed sample demonstrates the backend's HTML package endpoints.
Rune's **Customize right panel → Extensions** imports PsychoScript ZIPs with an
`init.js`, `init.ts`, `init.jsx` or `init.tsx` entrypoint. Use the HTTP API below
to install this `panel.html` ZIP.

## Build the ZIP

From this directory, package the two root files:

```sh
python -m zipfile -c example.session-1.0.0.zip manifest.json panel.html
python -c "import base64,pathlib; print(base64.b64encode(pathlib.Path('example.session-1.0.0.zip').read_bytes()).decode())"
```

## Inspect, install and retrieve

Send these requests to an authenticated CodeNomad backend. Use `Content-Type:
application/json` for requests with a body. Substitute the Base64 output above
for `ARCHIVE`, the digest returned by inspection for `DIGEST`, and an open
workspace ID for `WORKSPACE`.

| Action | Request | JSON body |
|---|---|---|
| Inspect | `POST /api/panel-extensions/inspect` | `{ "archiveBase64": "ARCHIVE" }` |
| Install a new ID after reviewing it | `POST /api/panel-extensions` | `{ "archiveBase64": "ARCHIVE", "digest": "DIGEST", "acknowledged": true }` |
| Enable | `PATCH /api/panel-extensions/example.session` | `{ "digest": "DIGEST", "enabled": true }` |
| Retrieve | `GET /api/panel-extensions/example.session/panel?instanceId=WORKSPACE&digest=DIGEST` | — |

To replace an installed ID, include its current `previousDigest` in the install
request. New or changed packages start disabled.

The sample uses `apiVersion: 1` with `session.context`. The HTML endpoints also
accept API 4 with exactly `session.context` and `opencode.designAgent`.
Retrieval returns `{ html }` as data. Running the sample's JavaScript requires a
renderer that supplies `codenomad.onContext`; Rune's panel-script bridge uses
`context()` and `contextChanged` instead.

See [Panel extensions](../../dev-docs/PANEL_EXTENSIONS.md) for Rune package
authoring and the separate HTML endpoint contract.
