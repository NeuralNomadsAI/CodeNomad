// What every page of the site shares (header, footer, language menu), and the home page.
import { createHash } from "node:crypto"
import { readFile } from "node:fs/promises"
import { resolve } from "node:path"
import { fileURLToPath } from "node:url"

export const HELP_BASE_URL = "https://codenomad.neuralnomadsai.org/"
export const REPO = "https://github.com/NeuralNomadsAI/CodeNomad"
export const RTL_LOCALES = new Set(["he"])
const HOME = fileURLToPath(new URL("../docs/help/home/", import.meta.url))
// Copied unchanged to assets/home/.
export const HOME_ASSETS = [
  "manrope.woff2", "newsreader.woff2", "newsreader-italic.woff2", "manrope-license.txt", "newsreader-license.txt",
  "nn.svg", "mission-graph-final.png", "phone-approval.png", "phone-approved.png",
  "workspace.webp", "workspace-mobile.webp", "worktree-diff.webp", "mission-running.webp", "mission-review.webp", "direct-reply.webp",
  "direct-sketch-phone.png", "direct-result-page.png", "codenomad-evergreen.mp4", "video-poster.jpg",
]
// Strings the builder and the header use; every other key of home/i18n belongs to home.html.
const BUILDER_KEYS = [
  "meta.title", "meta.description", "nav.primary", "nav.byline", "nav.docs", "nav.download", "nav.blog", "nav.theme",
  "footer.copy", "b10.copy",
]

export const escape = (value) => String(value).replace(/[&<>"']/g, (char) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[char])
export const siteCsp = (inlineScript) => {
  const hash = inlineScript ? ` 'sha256-${createHash("sha256").update(inlineScript).digest("base64")}'` : ""
  return `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src 'self'; media-src 'self'; font-src 'self'; style-src 'self'; script-src 'self'${hash}; connect-src 'self'; base-uri 'none'; form-action 'none'">`
}
/** The home page in a language, from the site root: English is the root itself. */
export const homePath = (locale) => locale === "en" ? "index.html" : `home/${locale}.html`
const homeUrl = (locale) => `${HELP_BASE_URL}${locale === "en" ? "" : homePath(locale)}`

/** The home page's template and strings. Missing translations fall back to English. */
export async function readHome(locales, directory = HOME) {
  const template = await readFile(resolve(directory, "home.html"), "utf8")
  const expected = [...new Set([...BUILDER_KEYS, ...[...template.matchAll(/\{\{([\w.]+)\}\}/g)].map((match) => match[1])])].sort().join()
  const strings = {}
  for (const locale of locales) {
    const text = await readFile(resolve(directory, `i18n/${locale}.json`), "utf8").catch((error) => {
      if (error.code !== "ENOENT" || locale === "en") throw error
    })
    if (text === undefined) continue
    strings[locale] = JSON.parse(text)
    if (Object.keys(strings[locale]).sort().join() !== expected) throw new Error(`docs/help/home/i18n/${locale}.json: keys differ from home.html`)
    if (Object.values(strings[locale]).some((value) => typeof value !== "string" || !value.trim())) throw new Error(`docs/help/home/i18n/${locale}.json: empty or non-string value`)
  }
  return { template, strings }
}

export function languageMenu(site, strings, locale, href) {
  const items = site.locales.map((other) => `<li><a href="${href(other)}" hreflang="${other}" lang="${other}"${RTL_LOCALES.has(other) ? ' dir="rtl"' : ""}${other === locale ? ' aria-current="true"' : ""}>${escape(strings[other].language)}</a></li>`).join("")
  return `<details class="language-menu"><summary><svg aria-hidden="true" viewBox="0 0 16 16" width="16" height="16"><path fill="none" stroke="currentColor" d="M8 .5a7.5 7.5 0 1 0 0 15 7.5 7.5 0 0 0 0-15ZM.5 8h15M8 .5c-2 2-3 4.5-3 7.5s1 5.5 3 7.5c2-2 3-4.5 3-7.5S10 2.5 8 .5Z"/></svg><span class="visually-hidden">${escape(strings[locale].languageLabel)}: </span>${escape(strings[locale].language)}</summary><ul>${items}</ul></details>`
}

// `root` leads to the site root, `docs` to the help pages of the language.
export function siteHeader({ t, locale, root, docs, current, languages }) {
  const link = (name, href) => `<a href="${href}"${current === name ? ' aria-current="true"' : ""}>${escape(t[`nav.${name}`])}</a>`
  return `<header class="site-header"><div class="wrap header-inner">
    <div class="brand-cluster"><a class="brand" href="${root}${homePath(locale)}"><img class="brand-mark" src="${root}assets/home/codenomad-icon.svg" alt="" width="26" height="26">CodeNomad</a><a class="brand-parent" href="https://neuralnomadsai.org/"><img class="parent-mark" src="${root}assets/home/nn.svg" alt="" width="15" height="15">${escape(t["nav.byline"])}</a></div>
    <nav class="site-nav" aria-label="${escape(t["nav.primary"])}">${link("docs", `${docs}index.html`)}${link("download", `${docs}download.html`)}${link("blog", "https://neuralnomadsai.org/blog/")}<a href="${REPO}">GitHub</a></nav>
    <div class="header-tools"><button type="button" class="theme-toggle" hidden aria-pressed="false" aria-label="${escape(t["nav.theme"])}" title="${escape(t["nav.theme"])}"><svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true"><path class="icon-moon" d="M12.9 10.6A5.6 5.6 0 0 1 5.4 3.1a5.7 5.7 0 1 0 7.5 7.5Z"/><path class="icon-sun" d="M8 5.4a2.6 2.6 0 1 0 0 5.2 2.6 2.6 0 0 0 0-5.2ZM8 1.5v1.6M8 12.9v1.6M1.5 8h1.6M12.9 8h1.6M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M12.6 3.4l-1.1 1.1M4.5 11.5l-1.1 1.1"/></svg></button>${languages}</div>
  </div></header>`
}

export function siteFooter({ t, docs, sponsor }) {
  return `<footer class="site-footer"><div class="wrap footer-inner"><p>${escape(t["footer.copy"])}</p><nav class="footer-links" aria-label="${escape(t["nav.primary"])}"><a href="${docs}index.html">${escape(t["nav.docs"])}</a><a href="${docs}download.html">${escape(t["nav.download"])}</a>${sponsor ? `<a href="${docs}sponsor.html">${escape(sponsor)}</a>` : ""}<a href="https://neuralnomadsai.org/blog/">${escape(t["nav.blog"])}</a><a href="${REPO}">GitHub</a></nav></div></footer>`
}

// Only the bare root auto-selects. An explicit link to index.html always reaches
// English, including in browsers that block localStorage.
export function languageRedirectScript(locales) {
  const known = Object.fromEntries(locales.map((locale) => [locale.toLowerCase(), locale]))
  return `(() => {
    if (location.pathname.endsWith("/index.html")) return
    const known = ${JSON.stringify(known)}
    let saved
    try { saved = localStorage.getItem("language") } catch {}
    const languages = navigator.languages?.length ? navigator.languages : [navigator.language]
    for (const tag of [saved, ...languages]) {
      if (typeof tag !== "string" || !/^[a-z]{2,3}(?:[-_][a-z0-9]{2,8})*$/i.test(tag)) continue
      const code = tag.toLowerCase().replaceAll("_", "-")
      const base = code.split("-")[0]
      const locale = known[code] || known[base === "zh" ? "zh-hans" : base === "iw" ? "he" : base]
      if (!locale) continue
      if (locale !== "en") location.replace("home/" + locale + ".html" + location.search + location.hash)
      return
    }
  })()`
}

/** One language of the home page. `release` gives Windows and Linux visitors the file itself. */
export function homeDocument({ site, strings, home, locale, release, sponsor }) {
  const t = home.strings[locale] ?? home.strings.en
  const language = home.strings[locale] ? locale : "en"
  const root = locale === "en" ? "" : "../"
  const docs = `${root}${locale}/`
  const script = locale === "en" ? languageRedirectScript(site.locales.filter((other) => home.strings[other])) : undefined
  const file = (platform, id) => release?.assets.get(id) ? ` data-${platform}-href="${escape(release.assets.get(id).url)}"` : ""
  const labels = strings[locale].download
  const download = `href="${docs}download.html" data-download data-windows="${escape(labels.windows)}" data-macos="${escape(labels.macos)}" data-linux="${escape(labels.linux)}"${file("windows", "rune-windows-x64")}${file("linux", "rune-linux-x64")}`
  const body = home.template
    .replaceAll("{base}", root).replaceAll("{docs}", `${docs}index.html`).replaceAll("{download}", download)
    .replace(/\{\{([\w.]+)\}\}/g, (_, key) => escape(t[key]))
  const alternates = [...site.locales.map((other) => [other, other]), ["x-default", "en"]]
    .map(([hreflang, other]) => `<link rel="alternate" hreflang="${hreflang}" href="${homeUrl(other)}">`).join("\n  ")
  return `<!doctype html>
<html lang="${language}" dir="${RTL_LOCALES.has(language) ? "rtl" : "ltr"}">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="color-scheme" content="light dark">
  ${siteCsp(script)}
  <title>${escape(t["meta.title"])}</title>
  <meta name="description" content="${escape(t["meta.description"])}">
  <meta property="og:title" content="${escape(t["meta.title"])}">
  <meta property="og:description" content="${escape(t["meta.description"])}">
  <meta property="og:image" content="${HELP_BASE_URL}assets/home/video-poster.jpg">
  <link rel="canonical" href="${homeUrl(locale)}">
  ${alternates}
  <link rel="icon" href="${root}assets/logo.png">
  <link rel="stylesheet" href="${root}assets/site.css">
  <link rel="stylesheet" href="${root}assets/home.css">
  ${script ? `<script>${script}</script>\n  ` : ""}<script src="${root}assets/site.js"></script>
  <script src="${root}assets/help-download.js" defer></script>
  <script src="${root}assets/home.js" defer></script>
</head>
<body data-copy="${escape(t["b10.copy"])}" data-copied="${escape(strings[locale].copyPage.copied)}" data-failure="${escape(strings[locale].copyPage.failure)}">
  <a class="skip-link" href="#content">${escape(strings[locale].skipToContent)}</a>
  ${siteHeader({ t, locale, root, docs, current: "home", languages: languageMenu(site, strings, locale, (other) => `${root}${homePath(other)}`) })}
${body}  ${siteFooter({ t, docs, sponsor: sponsor && strings[locale].funding.label })}
</body>
</html>
`
}
