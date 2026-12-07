// node packages/rune-app/fixtures/markdown-image-tls.mjs
import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:https'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { spawnFixtureChild as spawn } from '../../../scripts/native-fixture-guards.mjs'
import forge from 'node-forge'

// A private CA and a 127.0.0.1 leaf it signs, so the client trusts only this fixture's certificate.
async function fixtureTls(dir) {
  const certificate = (subject, keys, issuer, extensions) => {
    const cert = forge.pki.createCertificate()
    cert.publicKey = keys.publicKey
    // A leading 01 keeps the DER INTEGER positive and minimal.
    cert.serialNumber = '01' + forge.util.bytesToHex(forge.random.getBytesSync(15))
    cert.validity.notBefore = new Date(Date.now() - 60_000)
    cert.validity.notAfter = new Date(Date.now() + 86_400_000)
    cert.setSubject([{ name: 'commonName', value: subject }])
    cert.setIssuer([{ name: 'commonName', value: issuer.subject }])
    cert.setExtensions(extensions)
    cert.sign(issuer.key, forge.md.sha256.create())
    return cert
  }
  const caKeys = forge.pki.rsa.generateKeyPair(2048)
  const ca = certificate('CodeNomad image TLS fixture CA', caKeys, { subject: 'CodeNomad image TLS fixture CA', key: caKeys.privateKey },
    [{ name: 'basicConstraints', cA: true, critical: true }, { name: 'keyUsage', keyCertSign: true, cRLSign: true, critical: true }])
  const keys = forge.pki.rsa.generateKeyPair(2048)
  const leaf = certificate('127.0.0.1', keys, { subject: 'CodeNomad image TLS fixture CA', key: caKeys.privateKey },
    [{ name: 'basicConstraints', cA: false }, { name: 'keyUsage', digitalSignature: true, keyEncipherment: true },
      { name: 'extKeyUsage', serverAuth: true }, { name: 'subjectAltName', altNames: [{ type: 7, ip: '127.0.0.1' }] }])
  const caCertPath = path.join(dir, 'ca-cert.pem')
  await writeFile(caCertPath, forge.pki.certificateToPem(ca))
  return { caCertPath, httpsOptions: { key: forge.pki.privateKeyToPem(keys.privateKey), cert: forge.pki.certificateToPem(leaf) } }
}

const target = process.env.CARGO_TARGET_DIR
assert(target && path.isAbsolute(target), 'Pass the owned Cargo target directory')
const configDir = await mkdtemp(path.join(tmpdir(), 'trial-markdown-image-tls-'))
let server
try {
  const tls = await fixtureTls(configDir)
  const cases = JSON.parse(await readFile(new URL('../tests/fixtures/reader-content.json', import.meta.url), 'utf8'))
  const bytes = Buffer.from(cases.images.find(image => image.name === 'small.png').base64, 'base64')
  const requests = []
  server = createServer(tls.httpsOptions, (request, response) => {
    requests.push({ path: request.url, headers: request.headers })
    if (request.url === '/compressed.png') {
      return response.writeHead(200, { 'Content-Type': 'image/png' }).end(Buffer.from([0x1f, 0x8b]))
    }
    if (request.url !== '/image.png') return response.writeHead(404).end()
    response.writeHead(200, { 'Content-Type': 'image/png', 'Content-Length': bytes.length }).end(bytes)
  })
  await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve) })
  const status = await new Promise((resolve, reject) => {
    const test = spawn('cargo', ['+1.99.1', 'test', '--locked', '--offline', '-p', 'codenomad-client', 'files::images::native_tls_reads_a_trusted_image_and_refuses_an_unknown_certificate', '--', '--ignored', '--exact'], {
      stdio: 'inherit', windowsHide: true,
      env: { ...process.env, RUNE_IMAGE_TLS_FIXTURE: `https://127.0.0.1:${server.address().port}/`, RUNE_IMAGE_TLS_CA: tls.caCertPath },
    })
    test.once('error', reject)
    test.once('close', resolve)
  })
  assert.equal(status, 0)
  assert.deepEqual(requests.map(request => request.path), ['/image.png', '/compressed.png'], 'The untrusted certificate never reaches HTTP')
  for (const request of requests) for (const name of ['cookie', 'authorization', 'referer']) assert.equal(request.headers[name], undefined)
} finally {
  if (server?.listening) await new Promise(resolve => server.close(resolve))
  await rm(configDir, { recursive: true, force: true })
}
