// Keyless Google Play Developer API v3 publisher for stable Android App Bundles.
import fs from "node:fs";
import { parseArgs } from "node:util";
import { pathToFileURL } from "node:url";

const DEFAULT_PACKAGE = "org.neuralnomadsai.codenomad";
const DEFAULT_TRACK = "production";
const MAX_NOTE_LENGTH = 500;
const API_TIMEOUT_MS = 30_000;
const UPLOAD_TIMEOUT_MS = 300_000;
const PROVIDER_RE =
  /^projects\/[0-9]+\/locations\/[^/]+\/workloadIdentityPools\/[^/]+\/providers\/[^/]+$/;

export function semverToPlayVersionCode(version) {
  const match = /^([0-9]+)\.([0-9]+)\.([0-9]+)$/.exec(String(version ?? "").trim());
  if (!match) {
    throw new Error(`Stable version must match major.minor.patch, got: ${version}`);
  }
  const major = Number(match[1]);
  const minor = Number(match[2]);
  const patch = Number(match[3]);
  if (minor > 99 || patch > 99) {
    throw new Error(`minor (${minor}) and patch (${patch}) must be in 0..99 for Play versionCode`);
  }
  const code = major * 1_000_000 + minor * 10_000 + patch * 100 + 1;
  if (!Number.isSafeInteger(code) || code < 1 || code > 2_100_000_000) {
    throw new Error(`Computed Play versionCode ${code} is out of bounds (1..2100000000)`);
  }
  return code;
}

function cleanMarkdown(text) {
  return String(text ?? "")
    .replace(/\r\n?/g, "\n")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/\*([^*]+)\*/g, "$1")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/[\u2013\u2014]/g, "-")
    .replace(/^#{1,6}\s*/gm, "")
    .replace(/[ \t]+$/gm, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

function truncateCodePoints(text, limit = MAX_NOTE_LENGTH) {
  const cps = [...String(text ?? "").trim()];
  if (cps.length <= limit) return cps.join("");
  const slice = cps.slice(0, limit - 3).join("");
  const newline = slice.lastIndexOf("\n");
  if (newline >= Math.floor(limit * 0.55)) {
    return slice.slice(0, newline).trimEnd();
  }
  const period = slice.lastIndexOf(". ");
  if (period >= Math.floor(limit * 0.55)) {
    return slice.slice(0, period + 1).trimEnd();
  }
  const space = slice.lastIndexOf(" ");
  if (space >= Math.floor(limit * 0.6)) {
    return `${slice.slice(0, space).trimEnd()}...`;
  }
  return `${slice.trimEnd()}...`;
}

function extractEnglishSummary(markdownBody) {
  const withoutComments = String(markdownBody ?? "").replace(/<!--[\s\S]*?-->/g, "");
  const lines = withoutComments.replace(/\r\n?/g, "\n").split("\n");
  const out = [];
  let skipSection = false;
  for (const raw of lines) {
    const line = raw.trim();
    if (!line) continue;
    if (/^#\s+/.test(line)) continue;
    if (/^##\s+/.test(line)) {
      const heading = line.replace(/^##\s+/, "").trim().toLowerCase();
      skipSection =
        heading === "before you update" ||
        heading === "downloads" ||
        heading === "checksums" ||
        heading === "full changelog";
      continue;
    }
    if (skipSection) continue;
    if (/^[-*]\s+/.test(line)) {
      out.push(`- ${cleanMarkdown(line.replace(/^[-*]\s+/, ""))}`);
    } else if (!/^###\s+/.test(line)) {
      out.push(cleanMarkdown(line));
    }
    if ([...out.join("\n")].length >= MAX_NOTE_LENGTH) break;
  }
  return out.filter(Boolean).join("\n");
}

export function formatReleaseNotes(version, markdownBody = "") {
  const raw = String(markdownBody ?? "");
  const frMatch = /<!--\s*play-notes-fr\b\s*:?([\s\S]*?)-->/i.exec(raw);
  const enCandidate = extractEnglishSummary(raw);
  const enText = truncateCodePoints(
    enCandidate || `CodeNomad ${version} stable release.`,
    MAX_NOTE_LENGTH,
  );
  const frCandidate = frMatch ? cleanMarkdown(frMatch[1]) : "";
  const frText = truncateCodePoints(
    frCandidate ||
      `CodeNomad ${version} : nouvelle version stable. Consultez les notes de version complètes sur GitHub.`,
    MAX_NOTE_LENGTH,
  );
  return [
    { language: "en-US", text: enText },
    { language: "fr-FR", text: frText },
  ];
}

function normalizeProvider(provider) {
  const cleaned = String(provider ?? "")
    .trim()
    .replace(/^https?:\/\/iam\.googleapis\.com\//, "")
    .replace(/^\/\/iam\.googleapis\.com\//, "")
    .replace(/^\/+/, "")
    .replace(/\/+$/, "");
  if (!PROVIDER_RE.test(cleaned)) {
    throw new Error(`Invalid Workload Identity provider resource name: ${provider}`);
  }
  return cleaned;
}

async function readJsonOrThrow(response, label) {
  const body = await response.text();
  if (!response.ok) {
    throw new Error(`${label} failed (HTTP ${response.status}): ${body.slice(0, 600)}`);
  }
  if (!body.trim()) return {};
  try {
    return JSON.parse(body);
  } catch {
    throw new Error(`${label} returned invalid JSON (HTTP ${response.status})`);
  }
}

export async function exchangeGitHubOidcForGoogleToken({
  requestUrl,
  requestToken,
  provider,
  serviceAccount,
  fetchImpl = fetch,
  stsUrl = "https://sts.googleapis.com/v1/token",
  iamBaseUrl = "https://iamcredentials.googleapis.com/v1",
}) {
  if (!requestUrl || !requestToken) {
    throw new Error("Missing ACTIONS_ID_TOKEN_REQUEST_URL or ACTIONS_ID_TOKEN_REQUEST_TOKEN");
  }
  const normalized = normalizeProvider(provider);
  const sa = String(serviceAccount ?? "").trim();
  if (!/^[^@\s]+@[^@\s]+\.iam\.gserviceaccount\.com$/.test(sa)) {
    throw new Error(`Invalid GCP service account email: ${serviceAccount}`);
  }

  const audienceUrl = `https://iam.googleapis.com/${normalized}`;
  const oidcEndpoint = `${requestUrl}${requestUrl.includes("?") ? "&" : "?"}audience=${encodeURIComponent(audienceUrl)}`;
  const oidcRes = await fetchImpl(oidcEndpoint, {
    headers: { Authorization: `Bearer ${requestToken}` },
    signal: AbortSignal.timeout(API_TIMEOUT_MS),
  });
  const oidcData = await readJsonOrThrow(oidcRes, "GitHub OIDC token request");
  if (!oidcData.value) {
    throw new Error("GitHub OIDC token response did not include a token value");
  }

  const stsRes = await fetchImpl(stsUrl, {
    method: "POST",
    headers: { "Content-Type": "application/json", Accept: "application/json" },
    body: JSON.stringify({
      audience: `//iam.googleapis.com/${normalized}`,
      grantType: "urn:ietf:params:oauth:grant-type:token-exchange",
      requestedTokenType: "urn:ietf:params:oauth:token-type:access_token",
      scope: "https://www.googleapis.com/auth/cloud-platform",
      subjectTokenType: "urn:ietf:params:oauth:token-type:jwt",
      subjectToken: oidcData.value,
    }),
    signal: AbortSignal.timeout(API_TIMEOUT_MS),
  });
  const stsData = await readJsonOrThrow(stsRes, "GCP STS token exchange");
  if (!stsData.access_token) {
    throw new Error("GCP STS response did not include access_token");
  }

  const iamUrl = `${iamBaseUrl}/projects/-/serviceAccounts/${encodeURIComponent(sa)}:generateAccessToken`;
  const iamRes = await fetchImpl(iamUrl, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${stsData.access_token}`,
      "Content-Type": "application/json",
      Accept: "application/json",
    },
    body: JSON.stringify({
      scope: ["https://www.googleapis.com/auth/androidpublisher"],
      lifetime: "900s",
    }),
    signal: AbortSignal.timeout(API_TIMEOUT_MS),
  });
  const iamData = await readJsonOrThrow(iamRes, "GCP IAM generateAccessToken");
  if (!iamData.accessToken) {
    throw new Error("GCP IAM response did not include accessToken");
  }
  return iamData.accessToken;
}

export async function publishBundleToGooglePlay({
  accessToken,
  packageName = DEFAULT_PACKAGE,
  aabPath,
  symbolsPath = "",
  versionName,
  versionCode,
  track = DEFAULT_TRACK,
  releaseNotes,
  changesNotSentForReview = false,
  apiBaseUrl = "https://androidpublisher.googleapis.com",
  fetchImpl = fetch,
}) {
  if (!accessToken) throw new Error("Missing Google Play access token");
  const expectedCode = Number(versionCode);
  if (!Number.isInteger(expectedCode) || expectedCode < 1 || expectedCode > 2_100_000_000) {
    throw new Error(`Invalid versionCode: ${versionCode}`);
  }
  const pkg = encodeURIComponent(packageName);
  const encodedTrack = encodeURIComponent(track);
  const auth = { Authorization: `Bearer ${accessToken}` };
  const base = apiBaseUrl.replace(/\/+$/, "");

  const editRes = await fetchImpl(`${base}/androidpublisher/v3/applications/${pkg}/edits`, {
    method: "POST",
    headers: { ...auth, "Content-Type": "application/json" },
    body: JSON.stringify({}),
    signal: AbortSignal.timeout(API_TIMEOUT_MS),
  });
  const edit = await readJsonOrThrow(editRes, "Play edits.insert");
  const editId = edit.id;
  if (!editId) throw new Error("Play edits.insert did not return an edit id");
  const encodedEdit = encodeURIComponent(editId);

  const deleteEditQuietly = async () => {
    try {
      await fetchImpl(
        `${base}/androidpublisher/v3/applications/${pkg}/edits/${encodedEdit}`,
        { method: "DELETE", headers: auth, signal: AbortSignal.timeout(API_TIMEOUT_MS) },
      );
    } catch {
      // Best-effort cleanup only.
    }
  };

  try {
    const trackRes = await fetchImpl(
      `${base}/androidpublisher/v3/applications/${pkg}/edits/${encodedEdit}/tracks/${encodedTrack}`,
      { headers: auth, signal: AbortSignal.timeout(API_TIMEOUT_MS) },
    );
    if (trackRes.ok) {
      const existing = await trackRes.json();
      const targetStr = String(expectedCode);
      const alreadyPresent = (existing.releases ?? []).some(
        (rel) =>
          (rel.status === "completed" || rel.status === "inProgress") &&
          Array.isArray(rel.versionCodes) &&
          rel.versionCodes.map(String).includes(targetStr),
      );
      if (alreadyPresent) {
        await deleteEditQuietly();
        return { status: "already_published", versionCode: expectedCode, track };
      }
    } else if (trackRes.status !== 404) {
      await readJsonOrThrow(trackRes, `Play edits.tracks.get (${track})`);
    }

    const aabBytes = fs.readFileSync(aabPath);
    const bundleRes = await fetchImpl(
      `${base}/upload/androidpublisher/v3/applications/${pkg}/edits/${encodedEdit}/bundles?uploadType=media`,
      {
        method: "POST",
        headers: {
          ...auth,
          "Content-Type": "application/octet-stream",
          "Content-Length": String(aabBytes.length),
        },
        body: aabBytes,
        signal: AbortSignal.timeout(UPLOAD_TIMEOUT_MS),
      },
    );
    const bundle = await readJsonOrThrow(bundleRes, "Play edits.bundles.upload");
    if (Number(bundle.versionCode) !== expectedCode) {
      throw new Error(
        `Uploaded bundle versionCode mismatch: expected ${expectedCode}, got ${bundle.versionCode}`,
      );
    }

    if (symbolsPath) {
      const symbolsBytes = fs.readFileSync(symbolsPath);
      const symRes = await fetchImpl(
        `${base}/upload/androidpublisher/v3/applications/${pkg}/edits/${encodedEdit}/apks/${expectedCode}/deobfuscationFiles/nativeCode?uploadType=media`,
        {
          method: "POST",
          headers: {
            ...auth,
            "Content-Type": "application/octet-stream",
            "Content-Length": String(symbolsBytes.length),
          },
          body: symbolsBytes,
          signal: AbortSignal.timeout(UPLOAD_TIMEOUT_MS),
        },
      );
      await readJsonOrThrow(symRes, "Play edits.deobfuscationfiles.upload (nativeCode)");
    }

    const updateRes = await fetchImpl(
      `${base}/androidpublisher/v3/applications/${pkg}/edits/${encodedEdit}/tracks/${encodedTrack}`,
      {
        method: "PUT",
        headers: { ...auth, "Content-Type": "application/json" },
        body: JSON.stringify({
          track,
          releases: [
            {
              name: versionName,
              versionCodes: [String(expectedCode)],
              status: "completed",
              releaseNotes: releaseNotes ?? formatReleaseNotes(versionName),
            },
          ],
        }),
        signal: AbortSignal.timeout(API_TIMEOUT_MS),
      },
    );
    await readJsonOrThrow(updateRes, `Play edits.tracks.update (${track})`);

    const commitQuery = changesNotSentForReview ? "?changesNotSentForReview=true" : "";
    const commitRes = await fetchImpl(
      `${base}/androidpublisher/v3/applications/${pkg}/edits/${encodedEdit}:commit${commitQuery}`,
      { method: "POST", headers: auth, signal: AbortSignal.timeout(API_TIMEOUT_MS) },
    );
    await readJsonOrThrow(commitRes, "Play edits.commit");
    return { status: "committed", editId, versionCode: expectedCode, track };
  } catch (err) {
    await deleteEditQuietly();
    throw err;
  }
}

async function main() {
  const { values } = parseArgs({
    options: {
      "print-version-code": { type: "string" },
      aab: { type: "string" },
      symbols: { type: "string", default: "" },
      package: { type: "string", default: DEFAULT_PACKAGE },
      version: { type: "string" },
      "version-code": { type: "string" },
      track: { type: "string", default: DEFAULT_TRACK },
      "release-notes-file": { type: "string", default: "" },
      provider: { type: "string" },
      "service-account": { type: "string" },
      "changes-not-sent-for-review": { type: "boolean", default: false },
    },
  });

  if (values["print-version-code"] !== undefined) {
    process.stdout.write(`${semverToPlayVersionCode(values["print-version-code"])}\n`);
    return;
  }

  for (const key of ["aab", "version", "version-code", "provider", "service-account"]) {
    if (!values[key]) {
      throw new Error(`Missing required argument --${key}`);
    }
  }
  const versionCode = Number(values["version-code"]);
  const markdown = values["release-notes-file"]
    ? fs.readFileSync(values["release-notes-file"], "utf8")
    : "";
  const releaseNotes = formatReleaseNotes(values.version, markdown);

  const accessToken = await exchangeGitHubOidcForGoogleToken({
    requestUrl: process.env.ACTIONS_ID_TOKEN_REQUEST_URL,
    requestToken: process.env.ACTIONS_ID_TOKEN_REQUEST_TOKEN,
    provider: values.provider,
    serviceAccount: values["service-account"],
  });
  const result = await publishBundleToGooglePlay({
    accessToken,
    packageName: values.package,
    aabPath: values.aab,
    symbolsPath: values.symbols,
    versionName: values.version,
    versionCode,
    track: values.track,
    releaseNotes,
    changesNotSentForReview: values["changes-not-sent-for-review"],
  });
  console.log(
    result.status === "already_published"
      ? `Google Play track '${result.track}' already contains versionCode ${result.versionCode}; skipped upload.`
      : `Submitted version ${values.version} (versionCode ${result.versionCode}) to Google Play track '${result.track}'.`,
  );
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((err) => {
    console.error(err instanceof Error ? err.message : String(err));
    process.exit(1);
  });
}
