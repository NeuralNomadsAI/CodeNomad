// Loopback fake npm registry for native fixtures (dev-docs/NATIVE_FIXTURES.md): serves the
// packuments and tarballs published to it and answers 404 for every other name. Pass `url` as the `registry`
// option of withProductRuntime so the daemon's package installs never reach the public registry.
import { createHash } from "node:crypto"
import { createServer } from "node:http"

export async function startFakeNpmRegistry() {
  const packages = new Map(), tarballs = new Map(), requested = []
  let url
  const server = createServer((req, res) => {
    let pathname
    try { pathname = decodeURIComponent(req.url.split("?")[0]) } catch { res.writeHead(400); res.end(); return }
    requested.push(pathname)
    const archive = tarballs.get(pathname)
    if (archive) { res.writeHead(200, { "Content-Type": "application/octet-stream" }); res.end(archive); return }
    const name = pathname.slice(1)
    const pkg = packages.get(name)
    if (!pkg) { res.writeHead(404, { "Content-Type": "application/json" }); res.end('{"error":"Not found"}'); return }
    res.setHeader("Content-Type", "application/json")
    res.end(JSON.stringify({ name, "dist-tags": { latest: pkg.latest }, versions: Object.fromEntries(pkg.versions) }))
  })
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve))
  url = `http://127.0.0.1:${server.address().port}`
  return {
    url, requested,
    /** Serves `tarball` as `name@version`; the last published version is `latest`. */
    publish(name, version, tarball, manifest = {}) {
      const file = `/${name}/-/${name.split("/").at(-1)}-${version}.tgz`
      tarballs.set(file, tarball)
      const versions = packages.get(name)?.versions ?? new Map()
      versions.set(version, { ...manifest, name, version, dist: { tarball: `${url}${file}`, shasum: createHash("sha1").update(tarball).digest("hex"),
        integrity: `sha512-${createHash("sha512").update(tarball).digest("base64")}` } })
      packages.set(name, { latest: version, versions })
    },
    async close() {
      server.closeAllConnections()
      await new Promise(resolve => server.close(resolve))
    },
  }
}
