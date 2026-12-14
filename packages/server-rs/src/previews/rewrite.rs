//! Bounded preview document rewriting and the reference's runtime bridge.
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

const LIMIT: usize = 16 * 1024 * 1024;
#[derive(Clone, Copy)]
pub enum Kind {
    Html,
    Css,
    Js,
}
pub fn kind(value: &str) -> Option<Kind> {
    let mime = value.split(';').next()?.trim().to_ascii_lowercase();
    Some(match mime.as_str() {
        "text/html" | "application/xhtml+xml" => Kind::Html,
        "text/css" => Kind::Css,
        "application/ecmascript"
        | "application/javascript"
        | "application/x-ecmascript"
        | "application/x-javascript"
        | "text/ecmascript"
        | "text/javascript"
        | "text/javascript1.0"
        | "text/javascript1.1"
        | "text/javascript1.2"
        | "text/javascript1.3"
        | "text/javascript1.4"
        | "text/javascript1.5"
        | "text/jscript"
        | "text/livescript"
        | "text/x-ecmascript"
        | "text/x-javascript" => Kind::Js,
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Utf8,
    Le,
    Be,
    Latin1,
}
impl Encoding {
    fn select(bytes: &[u8], mime: &str) -> Option<Self> {
        static CHARSET: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"(?i);\s*charset\s*=\s*(?:"([^"]*)"|([^;\s]*))"#).unwrap());
        let charset =
            CHARSET.captures(mime).and_then(|c| c.get(1).or_else(|| c.get(2))).map(|m| m.as_str().to_ascii_lowercase());
        let named = match charset.as_deref() {
            Some("utf8" | "utf-8") => Some(Self::Utf8),
            Some("utf-16" | "utf-16le") => Some(Self::Le),
            Some("utf-16be") => Some(Self::Be),
            Some("windows-1252" | "iso-8859-1" | "latin1" | "us-ascii") => Some(Self::Latin1),
            None => None,
            _ => return None,
        };
        if bytes.starts_with(&[0, 0, 0xfe, 0xff]) || bytes.starts_with(&[0xff, 0xfe, 0, 0]) {
            return None;
        }
        if bytes.starts_with(&[0xfe, 0xff]) {
            Some(Self::Be)
        } else if bytes.starts_with(&[0xff, 0xfe]) {
            Some(Self::Le)
        } else if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
            Some(Self::Utf8)
        } else {
            Some(named.unwrap_or_else(|| if std::str::from_utf8(bytes).is_ok() { Self::Utf8 } else { Self::Latin1 }))
        }
    }
    fn decode(self, bytes: &[u8]) -> Option<String> {
        match self {
            Self::Utf8 => String::from_utf8(bytes.to_vec()).ok(),
            Self::Latin1 => Some(bytes.iter().map(|c| char::from(*c)).collect()),
            Self::Le | Self::Be => {
                if bytes.len() % 2 != 0 {
                    return None;
                }
                char::decode_utf16(bytes.chunks_exact(2).map(|b| {
                    if self == Self::Le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) }
                }))
                .collect::<Result<String, _>>()
                .ok()
            }
        }
    }
    fn encode(self, text: String) -> Option<Vec<u8>> {
        match self {
            Self::Utf8 => Some(text.into_bytes()),
            Self::Latin1 => text.chars().map(|c| u8::try_from(c as u32).ok()).collect(),
            Self::Le | Self::Be => Some(
                text.encode_utf16()
                    .flat_map(|c| if self == Self::Le { c.to_le_bytes() } else { c.to_be_bytes() })
                    .collect(),
            ),
        }
    }
}

#[derive(Clone)]
pub struct Budget {
    pub active: std::sync::Arc<tokio::sync::Semaphore>,
    pub total: std::sync::Arc<tokio::sync::Semaphore>,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            active: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
            total: std::sync::Arc::new(tokio::sync::Semaphore::new(36)),
        }
    }
}

pub const BYTES: usize = LIMIT;

/// A remote source has already rewritten the document. Both UUID prefixes have equal width.
pub(super) fn replace_prefix(mut bytes: Vec<u8>, mime: &str, from: &str, to: &str) -> Option<Vec<u8>> {
    let charset = Encoding::select(&bytes, mime)?;
    let wide = matches!(charset, Encoding::Be | Encoding::Le);
    let from = charset.encode(from.into())?;
    let to = charset.encode(to.into())?;
    if from.is_empty() || from.len() != to.len() {
        return None;
    }
    let find = memchr::memmem::Finder::new(&from);
    let mut offset = 0;
    while let Some(at) = find.find(&bytes[offset..]) {
        let at = offset + at;
        if wide && at % 2 == 1 {
            offset = at + 1;
            continue;
        }
        bytes[at..at + to.len()].copy_from_slice(&to);
        offset = at + to.len();
    }
    Some(bytes)
}
#[derive(Clone, Copy, Debug)]
pub struct TooLarge;

struct Rewrite<'a> {
    base: &'a str,
    left: usize,
}
impl Rewrite<'_> {
    fn grow(&mut self, added: usize) -> Result<(), TooLarge> {
        self.left = self.left.checked_sub(added).ok_or(TooLarge)?;
        Ok(())
    }
    fn module(&mut self, source: &str) -> Result<String, TooLarge> {
        static IMPORT: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?:^|[^A-Za-z0-9_$.])(?:import\s*(?:\(\s*)?|from\s*)$").unwrap());
        let bytes = source.as_bytes();
        let mut parts = String::new();
        let mut copied = 0;
        let mut i = 0;
        while i < bytes.len() {
            if bytes.get(i..i + 2) == Some(b"//") {
                let Some(next) = source[i + 2..].find('\n') else { break };
                i += 2 + next;
                continue;
            }
            if bytes.get(i..i + 2) == Some(b"/*") {
                let Some(next) = source[i + 2..].find("*/") else { break };
                i += 4 + next;
                continue;
            }
            let quote = bytes[i];
            if !matches!(quote, b'"' | b'\'' | b'`') {
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => i += 2,
                    b if b == quote => break,
                    _ => i += 1,
                }
            }
            if quote != b'`'
                && bytes.get(start + 1) == Some(&b'/')
                && bytes.get(start + 2) != Some(&b'/')
                && IMPORT.is_match(&source[source.ceil_char_boundary(start.saturating_sub(640))..start])
            {
                self.grow(self.base.len())?;
                parts.push_str(&source[copied..start + 1]);
                parts.push_str(self.base);
                copied = start + 1;
            }
            i += 1;
        }
        parts.push_str(&source[copied..]);
        Ok(parts)
    }
    fn map(&mut self, text: &str) -> Result<String, TooLarge> {
        let Ok(value) = serde_json::from_str::<Value>(text) else { return Ok(text.to_owned()) };
        self.map_value(value).map(|value| value.to_string())
    }
    fn map_value(&mut self, v: Value) -> Result<Value, TooLarge> {
        Ok(match v {
            Value::String(s) if root(&s) => {
                self.grow(self.base.len())?;
                Value::String(format!("{}{}", self.base, s))
            }
            Value::Array(a) => Value::Array(a.into_iter().map(|v| self.map_value(v)).collect::<Result<_, _>>()?),
            Value::Object(o) => {
                Value::Object(o.into_iter().map(|(k, v)| self.map_value(v).map(|v| (k, v))).collect::<Result<_, _>>()?)
            }
            _ => v,
        })
    }
    fn css(&mut self, text: &str, attribute: bool) -> Result<String, TooLarge> {
        static QUOTE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"&(?:(quot|QUOT|#0*34|#[xX]0*22)|apos|#0*39|#[xX]0*27);").unwrap());
        static URL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r#"(?is)/\*.*?\*/|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|"#,
                r#"(?:\burl\(\s*|@import\s*)(?:"(/[^"]*)"|'(/[^']*)')|\burl\(\s*(/[^"')\s]*)"#,
            ))
            .unwrap()
        });
        // HTML decodes attribute quotes before CSS parsing. Insert into the original spelling.
        let css = if attribute && text.contains('&') {
            QUOTE.replace_all(text, |c: &regex::Captures<'_>| if c.get(1).is_some() { "\"" } else { "'" })
        } else {
            std::borrow::Cow::Borrowed(text)
        };
        let mut quotes = QUOTE.find_iter(text).peekable();
        let mut extra = 0;
        let mut out = String::with_capacity(text.len());
        let mut start = 0;
        for c in URL.captures_iter(&css) {
            let Some(url) = c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3)) else { continue };
            if !root(url.as_str()) {
                continue;
            }
            self.grow(self.base.len())?;
            if css.len() != text.len() {
                while let Some(entity) = quotes.next_if(|m| m.start() < url.start() + extra) {
                    extra += entity.len() - 1;
                }
            }
            let at = url.start() + extra;
            out.push_str(&text[start..at]);
            out.push_str(self.base);
            start = at;
        }
        out.push_str(&text[start..]);
        Ok(out)
    }
    fn attributes(&mut self, tag: &str, out: &mut String, svg: bool) -> Result<Option<String>, TooLarge> {
        static ATTR: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"\s+([^\s"'<>/=]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap());
        let mut start = 0;
        let mut kind = None;
        for c in ATTR.captures_iter(tag) {
            let value = c.get(2).or_else(|| c.get(3)).or_else(|| c.get(4)).unwrap();
            out.push_str(&tag[start..value.start()]);
            start = value.end();
            let value = value.as_str();
            match c[1].to_ascii_lowercase().as_str() {
                "type" if kind.is_none() => kind = Some(value.trim().to_ascii_lowercase()),
                attr if attr == "style" || svg && svg_url_attribute(attr) => {
                    out.push_str(&self.css(value, true)?);
                    continue;
                }
                "srcset" => {
                    for entry in value.split_inclusive(',') {
                        let trimmed = entry.trim_start_matches(crate::shared::js_space);
                        out.push_str(&entry[..entry.len() - trimmed.len()]);
                        if root(trimmed) {
                            self.grow(self.base.len())?;
                            out.push_str(self.base);
                        }
                        out.push_str(trimmed);
                    }
                    continue;
                }
                "xlink:href" if !svg => {}
                "src" | "href" | "xlink:href" | "action" | "poster" | "data" if root(value) => {
                    self.grow(self.base.len())?;
                    out.push_str(self.base);
                }
                _ => {}
            }
            out.push_str(value);
        }
        out.push_str(&tag[start..]);
        Ok(kind)
    }
    fn html(&mut self, mut text: &str, origin: &str) -> Result<String, TooLarge> {
        static TAG: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(concat!(
                r"(?is)<!--.*?-->|<!doctype\s[^>]*>|(?-i:<!\[CDATA\[)|",
                r#"<(/?[a-z][^\s/>]*)(?:[^>"']|"[^"]*"|'[^']*')*>"#,
            ))
            .unwrap()
        });
        static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)</script\s*>").unwrap());
        static STYLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)</style\s*>").unwrap());
        static TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)</title\s*>").unwrap());
        static TEXTAREA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)</textarea\s*>").unwrap());
        let mut out = String::with_capacity(text.len());
        let mut insert = if text.starts_with('\u{feff}') { 3 } else { 0 };
        let mut prolog = true;
        // Nested SVGs enter foreign content; foreignObject children return to HTML.
        let mut svg_context = Vec::new();
        while let Some(c) = TAG.captures(text) {
            let tag = c.get(0).unwrap();
            out.push_str(&text[..tag.start()]);
            text = &text[tag.end()..];
            let Some(name) = c.get(1) else {
                out.push_str(tag.as_str());
                if tag.as_str() == "<![CDATA[" {
                    let end = if svg_context.last() == Some(&true) { "]]>" } else { ">" };
                    let len = text.find(end).map_or(text.len(), |at| at + end.len());
                    out.push_str(&text[..len]);
                    text = &text[len..];
                } else if prolog && !tag.as_str().starts_with("<!--") {
                    insert = out.len();
                }
                continue;
            };
            let name = name.as_str().to_ascii_lowercase();
            if let Some(end) = name.strip_prefix('/') {
                if matches!((end, svg_context.last().copied()), ("svg", Some(true)) | ("foreignobject", Some(false))) {
                    svg_context.pop();
                }
                out.push_str(tag.as_str());
                continue;
            }
            let svg = name == "svg" || svg_context.last() == Some(&true);
            let kind = self.attributes(tag.as_str(), &mut out, svg)?;
            if prolog {
                if matches!(name.as_str(), "html" | "head") {
                    insert = out.len();
                }
                prolog = name == "html";
            }
            if svg {
                if tag.as_str().ends_with("/>") {
                    continue;
                }
                if matches!(name.as_str(), "svg" | "foreignobject") {
                    svg_context.push(name == "svg");
                }
            }
            // Raw text belongs to the embedded language, even when it resembles markup.
            let end = match name.as_str() {
                "script" => SCRIPT.find(text),
                "style" => STYLE.find(text),
                "title" => TITLE.find(text),
                "textarea" => TEXTAREA.find(text),
                _ => continue,
            };
            let body = &text[..end.map_or(text.len(), |m| m.start())];
            match (name.as_str(), kind.as_deref()) {
                ("style", _) => out.push_str(&self.css(body, false)?),
                ("script", Some("module")) => out.push_str(&self.module(body)?),
                ("script", Some("importmap")) => out.push_str(&self.map(body)?),
                _ => out.push_str(body),
            }
            text = &text[body.len()..];
        }
        out.push_str(text);
        let bridge = include_str!("runtime.html")
            .replace("__CN_PREVIEW_BASE__", self.base)
            .replace("__CN_PREVIEW_ORIGIN__", origin);
        self.grow(bridge.len())?;
        out.insert_str(insert, &bridge);
        Ok(out)
    }
}
fn root(url: &str) -> bool {
    url.starts_with('/') && !url.starts_with("//")
}

fn svg_url_attribute(name: &str) -> bool {
    matches!(name, "fill" | "stroke" | "filter" | "mask" | "clip-path" | "cursor" | "color-profile")
        || matches!(name, "marker" | "marker-start" | "marker-mid" | "marker-end")
}

pub fn body(kind: Kind, mime: &str, bytes: &[u8], base: &str, origin: &str) -> Option<Vec<u8>> {
    let encoding = Encoding::select(bytes, mime)?;
    let text = encoding.decode(bytes)?;
    let limit = if matches!(encoding, Encoding::Be | Encoding::Le) { LIMIT / 2 } else { LIMIT };
    let mut loader = Rewrite { base, left: limit.checked_sub(text.encode_utf16().count())? };
    let next = match kind {
        Kind::Html => loader.html(&text, origin),
        Kind::Css => loader.css(&text, false),
        Kind::Js => loader.module(&text),
    }
    .ok()?;
    let bytes = encoding.encode(next)?;
    (bytes.len() <= LIMIT).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview_html(input: &str) -> String {
        String::from_utf8(
            body(Kind::Html, "text/html", input.as_bytes(), "/previews/token", "http://site.test").unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn implicit_head_preserves_standards_mode() {
        let output = preview_html("<!doctype html><title>Page</title><p>Preview</p>");
        assert!(output.starts_with("<!doctype html>"), "first bytes: {:?}", &output[..15]);
    }

    #[test]
    fn script_values_named_like_attributes_remain_application_data() {
        let script = r#"<script>const data="/literal"; const html=`<img src="/literal">url(/icon)`;</script>"#;
        let output = preview_html(&format!("<head></head>{script}"));
        assert_eq!(output.rsplit_once("</head>").unwrap().1, script);
    }

    #[test]
    fn whitespace_around_attribute_equals_keeps_an_asset_in_the_preview() {
        let output = preview_html(r#"<head></head><img src = "/image.png">"#);
        assert!(output.contains("/previews/token/image.png"), "{}", output.rsplit_once("</head>").unwrap().1);
    }

    #[test]
    fn inline_svg_prefixes_xlink_resources_but_preserves_data_attributes() {
        let output = preview_html(concat!(
            r#"<head></head><svg><use xlink:href="/icons.svg#star" data-href="/literal"/>"#,
            r#"<image xlink:href='/photo.png'/></svg>"#,
        ));
        assert_eq!(
            output.rsplit_once("</head>").unwrap().1,
            concat!(
                r#"<svg><use xlink:href="/previews/token/icons.svg#star" data-href="/literal"/>"#,
                r#"<image xlink:href='/previews/token/photo.png'/></svg>"#,
            )
        );
    }

    #[test]
    fn inline_svg_presentation_urls_stay_in_the_preview() {
        let output = preview_html(concat!(
            r#"<head></head><svg filter="url(/filters.svg#shadow)"><path fill="url('/paint.svg#ink') red" "#,
            r#"stroke="url(/paint.svg#line)" mask='url("/mask.svg#m")' clip-path="url(/clip.svg#c)" "#,
            r#"marker-end="url(/markers.svg#arrow)"/></svg>"#,
        ));
        assert_eq!(
            output.rsplit_once("</head>").unwrap().1,
            concat!(
                r#"<svg filter="url(/previews/token/filters.svg#shadow)"><path fill="url('/previews/token/paint.svg#ink') red" "#,
                r#"stroke="url(/previews/token/paint.svg#line)" mask='url("/previews/token/mask.svg#m")' "#,
                r#"clip-path="url(/previews/token/clip.svg#c)" marker-end="url(/previews/token/markers.svg#arrow)"/></svg>"#,
            )
        );
    }

    #[test]
    fn inline_svg_presentation_preserves_literals_and_non_root_urls() {
        let page = concat!(
            r#"<svg data-filter="url(/literal)" aria-label="url(/text)"><path fill="url(#ink)" "#,
            r#"mask="url(//cdn.test/mask.svg#m)" stroke="url(paint.svg#line)"/>"#,
            r#"<foreignObject><div fill="url(/literal)"></div></foreignObject></svg>"#,
            r#"<div filter="url(/literal)"></div><script>const sample = `<svg fill="url(/literal)"/>`;</script>"#,
        );
        assert!(preview_html(page).ends_with(page));
    }

    #[test]
    fn inline_svg_cdata_keeps_literal_markup_and_the_following_paint_context() {
        let text = r#"<svg><text><![CDATA[<image href="/literal.png"/></svg>]]></text>"#;
        let output = preview_html(&format!(r#"<head></head>{text}<path fill="url(/paint.svg#ink)"/></svg>"#));
        assert_eq!(
            output.rsplit_once("</head>").unwrap().1,
            format!(r#"{text}<path fill="url(/previews/token/paint.svg#ink)"/></svg>"#)
        );
    }

    #[test]
    fn inline_svg_entity_quotes_delimit_paint_urls_without_changing_their_spelling() {
        for quote in ["&quot;", "&apos;", "&#34;", "&#x27;"] {
            let page = format!(r#"<svg><path fill="url({quote}/paint.svg#ink{quote}) red"/></svg>"#);
            assert!(preview_html(&page).ends_with(&page.replace("/paint.svg", "/previews/token/paint.svg")), "{quote}");
        }
        let filters = r#"<svg filter="url(&quot;/été.svg#a&quot;) url(&#39;/été.svg#b&#39;)"/>"#;
        assert!(preview_html(filters).ends_with(&filters.replace("/été.svg", "/previews/token/été.svg")));
    }

    #[test]
    fn inline_svg_entity_quotes_preserve_literals_and_external_references() {
        let page = concat!(
            r#"<svg data-fill="url(&quot;/literal&quot;)"><path fill="url(&quot;#ink&quot;)" "#,
            r#"stroke="url(&apos;//cdn.test/paint.svg#line&apos;)"/></svg>"#,
            r#"<div style="--label:&apos;url(&quot;/literal&quot;)&apos;"></div>"#,
            r#"<style>p{background:url(&quot;/literal&quot;)}</style>"#,
            r#"<script>const text = 'url(&quot;/literal&quot;)';</script>"#,
        );
        assert!(preview_html(page).ends_with(page));
    }

    #[test]
    fn inline_svg_self_closing_elements_keep_following_html_images_in_the_preview() {
        let missed: Vec<_> = ["<title/>", "<style />", "<script/>"]
            .into_iter()
            .filter(|element| {
                let output = preview_html(&format!(r#"<svg>{element}</svg><img src="/after.png">"#));
                !output.ends_with(r#"<img src="/previews/token/after.png">"#)
            })
            .collect();
        assert!(missed.is_empty(), "image left outside preview after {missed:?}");
    }

    #[test]
    fn inline_svg_keeps_html_scripts_as_raw_text_inside_foreign_objects_and_after_svg() {
        let script = r#"<script/>const html = '<img src="/literal">';</script>"#;
        let page = format!("<svg><foreignObject><svg><title/></svg>{script}</foreignObject></svg>{script}");
        assert!(preview_html(&page).ends_with(&page));
    }

    #[test]
    fn quoted_css_import_keeps_the_stylesheet_in_the_preview() {
        let input = br#"@import "/theme.css";"#;
        let output = body(Kind::Css, "text/css", input, "/previews/token", "http://site.test").unwrap();
        assert_eq!(String::from_utf8(output).unwrap(), r#"@import "/previews/token/theme.css";"#);
    }

    #[test]
    fn inline_css_and_script_sources_keep_their_own_url_context() {
        let output = preview_html(concat!(
            r#"<head></head><style>@import '/theme.css' screen; p{content:"url(/literal)"}</style>"#,
            r#"<script title="a > b" src = '/app.js'></script><p style="background:url(/bg)">"#,
        ));
        assert!(output.ends_with(concat!(
            r#"<style>@import '/previews/token/theme.css' screen; p{content:"url(/literal)"}</style>"#,
            r#"<script title="a > b" src = '/previews/token/app.js'></script><p style="background:url(/previews/token/bg)">"#,
        )));
    }

    #[test]
    fn only_root_relative_assets_are_rewritten() {
        let input = br#"<head><script type="module">import x from "/app.js"; const a="/as-is";</script></head>
            <img src="/img.jpg" srcset="/a.png 1x, //elsewhere/b.png 2x"><link href='/sheet.css'>"#;
        let rewritten =
            String::from_utf8(body(Kind::Html, "text/html", input, "/previews/token", "http://127.0.0.1:1").unwrap())
                .unwrap();
        for s in [
            r#"from "/previews/token/app.js""#,
            r#"const a="/as-is""#,
            r#"src="/previews/token/img.jpg""#,
            r#"srcset="/previews/token/a.png 1x, //elsewhere/b.png 2x""#,
            "href='/previews/token/sheet.css'",
            "codenomad-preview-location",
        ] {
            assert!(rewritten.contains(s), "{s}");
        }
    }
    #[test]
    fn charset_is_preserved_or_refused() {
        let input = b"p{background:url('/\xe9.png')}";
        let output = body(Kind::Css, "text/css", input, "/public", "").unwrap();
        assert_eq!(output, b"p{background:url('/public/\xe9.png')}");
        assert!(body(Kind::Css, "text/css; charset=utf-8", input, "/public", "").is_none());
        assert!(body(Kind::Css, "text/css; charset=utf-32", input, "/public", "").is_none());
    }
}
