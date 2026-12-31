// The trial's site: `node serve.mjs <port file>`. It takes a free port and ends with its parent's pipe.
import { createServer } from "node:http"
import { readFileSync, writeFileSync } from "node:fs"

const page = readFileSync(new URL("page.html", import.meta.url), "utf8")
const answers = {
    "/": page,
    "/second": "<title>Second</title><body style='background:#fff'>Second",
    "/data": "from the site",
    "/frame": "<script>console.warn('from the frame')</script>frame",
    "/popup": "<title>Popup</title><script>opener?.postMessage(`opened ${!!opener}`, '*')</script>popup",
}
const server = createServer((request, response) => {
    const path = new URL(request.url, "http://x").pathname
    response.setHeader("content-type", path === "/data" ? "text/plain" : path === "/file" ? "application/octet-stream" : "text/html")
    if (path === "/file") response.setHeader("content-disposition", "attachment; filename=\"report.bin\"")
    response.end(path.endsWith("/cookie") ? `<title>${request.headers.cookie ?? "none"}</title>` : answers[path] ?? "?")
})
server.listen(0, () => writeFileSync(process.argv[2], String(server.address().port)))