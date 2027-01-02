const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { pathToFileURL } = require("node:url");

const scriptUrl = pathToFileURL(path.join(__dirname, "publish-google-play.mjs")).href;

async function loadModule() {
  return import(scriptUrl);
}

function startServer(handler) {
  return new Promise((resolve, reject) => {
    const server = http.createServer(async (req, res) => {
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const rawBody = Buffer.concat(chunks);
      try {
        await handler(req, res, rawBody);
      } catch (err) {
        res.writeHead(500, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ error: String(err) }));
      }
    });
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolve({
        baseUrl: `http://127.0.0.1:${addr.port}`,
        close: () => new Promise((r) => server.close(r)),
      });
    });
  });
}

test("semverToPlayVersionCode matches Play progression and rejects invalid versions", async () => {
  const { semverToPlayVersionCode } = await loadModule();
  assert.equal(semverToPlayVersionCode("2.1.2"), 2010201);
  assert.equal(semverToPlayVersionCode("2.2.0"), 2020001);
  assert.equal(semverToPlayVersionCode("2.2.1"), 2020101);
  assert.throws(() => semverToPlayVersionCode("2.2.0-alpha.1"), /major\.minor\.patch/);
  assert.throws(() => semverToPlayVersionCode("2.100.0"), /0\.\.99/);
  assert.throws(() => semverToPlayVersionCode("2.0.100"), /0\.\.99/);
  assert.throws(() => semverToPlayVersionCode("2100.0.0"), /out of bounds/);
});

test("formatReleaseNotes cleans markdown, skips Before you update, supports FR marker, and caps at 500 chars", async () => {
  const { formatReleaseNotes } = await loadModule();
  const longLine = "Feature detail ".repeat(60);
  const body = `# CodeNomad 2.2.0

CodeNomad 2.2.0 adds **visual** Missions — see [docs](https://example.com).

## Before you update

- Update both sides together.

## Missions

- **Workflow canvas:** ${longLine}

<!-- play-notes-fr:
CodeNomad 2.2.0 : canevas visuel des Missions — voir la doc.
-->
<!-- ignored comment -->`;

  const notes = formatReleaseNotes("2.2.0", body);
  assert.equal(notes.length, 2);
  const en = notes.find((n) => n.language === "en-US").text;
  const fr = notes.find((n) => n.language === "fr-FR").text;
  assert.ok([...en].length > 0 && [...en].length <= 500, `en-US len=${[...en].length}`);
  assert.ok([...fr].length > 0 && [...fr].length <= 500, `fr-FR len=${[...fr].length}`);
  assert.ok(!en.includes("Before you update"));
  assert.ok(!en.includes("Update both sides"));
  assert.ok(!en.includes("**") && !en.includes("https://example.com") && !en.includes("\u2014"));
  assert.ok(en.includes("Workflow canvas:"));
  assert.ok(fr.includes("canevas visuel des Missions - voir la doc."));
  assert.ok(!fr.includes("ignored comment") && !fr.includes("\u2014"));

  const fallback = formatReleaseNotes("2.3.0", "");
  assert.equal(fallback[0].text, "CodeNomad 2.3.0 stable release.");
  assert.match(fallback[1].text, /^CodeNomad 2\.3\.0 :/);
});

test("OIDC exchange and Play publish hit expected endpoints with idempotency and rollback", async () => {
  const { exchangeGitHubOidcForGoogleToken, publishBundleToGooglePlay } = await loadModule();
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "play-pub-test-"));
  const aabPath = path.join(tmp, "app.aab");
  const symbolsPath = path.join(tmp, "symbols.zip");
  fs.writeFileSync(aabPath, Buffer.from("fake-aab-bytes"));
  fs.writeFileSync(symbolsPath, Buffer.from("fake-symbols-zip"));

  const calls = [];
  let mode = "commit";
  const server = await startServer((req, res, rawBody) => {
    const url = new URL(req.url, "http://127.0.0.1");
    calls.push({
      method: req.method,
      path: `${url.pathname}${url.search}`,
      auth: req.headers.authorization || "",
      contentType: req.headers["content-type"] || "",
      bodyText: rawBody.toString("utf8"),
    });
    const send = (status, data) => {
      res.writeHead(status, { "Content-Type": "application/json" });
      res.end(JSON.stringify(data));
    };

    if (req.method === "GET" && url.pathname === "/oidc") {
      return send(200, { value: "gh-jwt-123" });
    }
    if (req.method === "POST" && url.pathname === "/sts") {
      return send(200, { access_token: "sts-token-456" });
    }
    if (req.method === "POST" && url.pathname.endsWith(":generateAccessToken")) {
      return send(200, { accessToken: "play-token-789" });
    }
    if (req.method === "POST" && url.pathname === "/androidpublisher/v3/applications/org.neuralnomadsai.codenomad/edits") {
      return send(200, { id: "edit-42" });
    }
    if (req.method === "GET" && url.pathname.endsWith("/edits/edit-42/tracks/production")) {
      if (mode === "already") {
        return send(200, {
          track: "production",
          releases: [{ status: "completed", versionCodes: ["2020001"] }],
        });
      }
      return send(404, {});
    }
    if (req.method === "POST" && url.pathname.startsWith("/upload/androidpublisher/v3/") && url.pathname.endsWith("/bundles")) {
      return send(200, { versionCode: 2020001 });
    }
    if (req.method === "POST" && url.pathname.endsWith("/deobfuscationFiles/nativeCode")) {
      return send(200, { deobfuscationFile: { symbolType: "nativeCode" } });
    }
    if (req.method === "PUT" && url.pathname.endsWith("/edits/edit-42/tracks/production")) {
      if (mode === "fail") {
        return send(400, { error: { message: "bad track" } });
      }
      return send(200, JSON.parse(rawBody.toString("utf8")));
    }
    if (req.method === "POST" && url.pathname.endsWith("/edits/edit-42:commit")) {
      return send(200, { id: "edit-42" });
    }
    if (req.method === "DELETE" && url.pathname.endsWith("/edits/edit-42")) {
      return send(200, {});
    }
    return send(404, { error: `Unhandled ${req.method} ${url.pathname}` });
  });

  try {
    const provider = "projects/471946483267/locations/global/workloadIdentityPools/github/providers/codenomad";
    const token = await exchangeGitHubOidcForGoogleToken({
      requestUrl: `${server.baseUrl}/oidc`,
      requestToken: "req-tok",
      provider: `//iam.googleapis.com/${provider}`,
      serviceAccount: "codenomad-play-release@codenomad-play.iam.gserviceaccount.com",
      stsUrl: `${server.baseUrl}/sts`,
      iamBaseUrl: `${server.baseUrl}/iam/v1`,
    });
    assert.equal(token, "play-token-789");
    assert.equal(calls[0].path, `/oidc?audience=${encodeURIComponent(`https://iam.googleapis.com/${provider}`)}`);
    assert.equal(calls[0].auth, "Bearer req-tok");
    assert.equal(JSON.parse(calls[1].bodyText).audience, `//iam.googleapis.com/${provider}`);
    assert.equal(JSON.parse(calls[1].bodyText).subjectToken, "gh-jwt-123");
    assert.equal(calls[2].auth, "Bearer sts-token-456");
    assert.deepEqual(JSON.parse(calls[2].bodyText).scope, ["https://www.googleapis.com/auth/androidpublisher"]);

    calls.length = 0;
    const committed = await publishBundleToGooglePlay({
      accessToken: token,
      aabPath,
      symbolsPath,
      versionName: "2.2.0",
      versionCode: 2020001,
      track: "production",
      changesNotSentForReview: true,
      apiBaseUrl: server.baseUrl,
    });
    assert.deepEqual(committed, {
      status: "committed",
      editId: "edit-42",
      versionCode: 2020001,
      track: "production",
    });
    assert.deepEqual(
      calls.map((c) => `${c.method} ${c.path}`),
      [
        "POST /androidpublisher/v3/applications/org.neuralnomadsai.codenomad/edits",
        "GET /androidpublisher/v3/applications/org.neuralnomadsai.codenomad/edits/edit-42/tracks/production",
        "POST /upload/androidpublisher/v3/applications/org.neuralnomadsai.codenomad/edits/edit-42/bundles?uploadType=media",
        "POST /upload/androidpublisher/v3/applications/org.neuralnomadsai.codenomad/edits/edit-42/apks/2020001/deobfuscationFiles/nativeCode?uploadType=media",
        "PUT /androidpublisher/v3/applications/org.neuralnomadsai.codenomad/edits/edit-42/tracks/production",
        "POST /androidpublisher/v3/applications/org.neuralnomadsai.codenomad/edits/edit-42:commit?changesNotSentForReview=true",
      ],
    );
    assert.equal(calls[2].bodyText, "fake-aab-bytes");
    assert.equal(calls[3].bodyText, "fake-symbols-zip");
    assert.deepEqual(JSON.parse(calls[4].bodyText).releases[0].versionCodes, ["2020001"]);

    // Idempotency: deletes unused edit and skips upload when versionCode already live.
    calls.length = 0;
    mode = "already";
    const skipped = await publishBundleToGooglePlay({
      accessToken: token,
      aabPath,
      symbolsPath,
      versionName: "2.2.0",
      versionCode: 2020001,
      track: "production",
      apiBaseUrl: server.baseUrl,
    });
    assert.deepEqual(skipped, { status: "already_published", versionCode: 2020001, track: "production" });
    assert.equal(calls.at(-1).method, "DELETE");

    // Rollback: deletes edit when track update fails.
    calls.length = 0;
    mode = "fail";
    await assert.rejects(
      publishBundleToGooglePlay({
        accessToken: token,
        aabPath,
        symbolsPath,
        versionName: "2.2.0",
        versionCode: 2020001,
        track: "production",
        apiBaseUrl: server.baseUrl,
      }),
      /bad track/,
    );
    assert.equal(calls.at(-1).method, "DELETE");
  } finally {
    await server.close();
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
