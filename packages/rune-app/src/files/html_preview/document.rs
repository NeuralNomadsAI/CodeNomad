//! Sealed offline HTML document builder for workspace `.html`/`.htm` previews.
//! Mirrors `packages/ui/src/lib/offline-html-frame.ts` and
//! `packages/ui/src/lib/workspace-html-preview-document.ts` (`#1897`).

pub(crate) const OFFLINE_FRAME_SANDBOX: &str = "allow-scripts";

pub(crate) const OFFLINE_FRAME_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-src 'none'; object-src 'none'";

pub(crate) const OFFLINE_FRAME_PERMISSIONS: &str = "camera 'none'; microphone 'none'; geolocation 'none'; clipboard-read 'none'; clipboard-write 'none'";

pub(crate) const PREVIEW_HARNESS_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; frame-src 'none'; base-uri 'none'";

pub(crate) const LEAVING_MESSAGE_TYPE: &str = "codenomad-preview:leaving";

pub(crate) fn escape_attribute(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn json_string_for_script(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '<' => out.push_str("\\u003c"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn preview_lead(nonce: &str) -> String {
    let nonce_js = json_string_for_script(nonce);
    format!(
        "<script>(()=>{{const nonce={nonce_js};const follow=href=>{{if(!href.startsWith('#'))return;const raw=href.slice(1);if(!raw)return scrollTo(0,0);let id=raw;try{{id=decodeURIComponent(raw)}}catch{{}}const hit=document.getElementById(id)||document.getElementsByName(id)[0];if(hit)hit.scrollIntoView()}};addEventListener('pagehide',()=>top.postMessage({{type:'{LEAVING_MESSAGE_TYPE}',nonce}},'*'));document.addEventListener('click',e=>{{const a=e.target instanceof Element&&e.target.closest('a[href]');if(!a)return;e.preventDefault();follow(a.getAttribute('href')||'')}},true)}})();</script>"
    )
}

/// Wraps workspace HTML with the lead guard (running before CSP and author bytes),
/// strict offline CSP, and system `Canvas` background.
pub(crate) fn preview_document(html: &str, nonce: &str) -> String {
    let lead = preview_lead(nonce);
    let mut out = String::with_capacity(html.len() + lead.len() + OFFLINE_FRAME_CSP.len() + 140);
    out.push_str("<!doctype html><meta charset=\"utf-8\">");
    out.push_str(&lead);
    out.push_str("<meta http-equiv=\"Content-Security-Policy\" content=\"");
    out.push_str(OFFLINE_FRAME_CSP);
    out.push_str("\"><style>:root{background-color:Canvas}</style>");
    out.push_str(html);
    out
}

/// Outer `srcdoc` harness used inside a browser/WASM iframe: `frame-src 'none'`
/// prevents the inner sandboxed preview from navigating itself.
#[allow(dead_code)]
pub(crate) fn preview_harness(inner_document: &str) -> String {
    let escaped = escape_attribute(inner_document);
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{PREVIEW_HARNESS_CSP}\"><style>html,body,iframe{{margin:0;width:100%;height:100%;border:0;display:block;color-scheme:light dark;background:#fff;background:Canvas}}</style><iframe sandbox=\"{OFFLINE_FRAME_SANDBOX}\" referrerpolicy=\"no-referrer\" allow=\"{OFFLINE_FRAME_PERMISSIONS}\" srcdoc=\"{escaped}\"></iframe>"
    )
}

/// Outer harness loaded into a native desktop WebView (WebView2 / WKWebView / WebKitGTK).
/// Keeps the identical nested `sandbox="allow-scripts"` + `frame-src 'none'` isolation
/// and forwards verified `pagehide` leaving notices to the host WebView bridge.
#[allow(dead_code)]
pub(crate) fn desktop_preview_harness(inner_document: &str, nonce: &str) -> String {
    let escaped = escape_attribute(inner_document);
    let nonce_js = json_string_for_script(nonce);
    format!(
        "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{PREVIEW_HARNESS_CSP}\"><style>html,body,iframe{{margin:0;width:100%;height:100%;border:0;display:block;color-scheme:light dark;background:#fff;background:Canvas}}</style><script>(()=>{{const nonce={nonce_js};addEventListener('message',e=>{{if(e.source===window)return;const d=e.data;if(!d||d.type!=='{LEAVING_MESSAGE_TYPE}'||d.nonce!==nonce)return;window.chrome?.webview?.postMessage('{LEAVING_MESSAGE_TYPE}')}})}})();</script><iframe sandbox=\"{OFFLINE_FRAME_SANDBOX}\" referrerpolicy=\"no-referrer\" allow=\"{OFFLINE_FRAME_PERMISSIONS}\" srcdoc=\"{escaped}\"></iframe>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_attribute_metacharacters_in_order() {
        assert_eq!(
            escape_attribute(r#"<a href="x&y">&lt;</a>"#),
            "&lt;a href=&quot;x&amp;y&quot;>&amp;lt;&lt;/a>"
        );
    }

    #[test]
    fn preview_document_places_lead_before_csp_and_author_html() {
        let doc = preview_document("<h1>Hello</h1>", "nonce-<script>");
        let lead_idx = doc.find("<script>").expect("lead script");
        let csp_idx = doc
            .find("http-equiv=\"Content-Security-Policy\"")
            .expect("csp meta");
        let body_idx = doc.find("<h1>Hello</h1>").expect("author html");
        assert!(lead_idx < csp_idx && csp_idx < body_idx);
        assert!(doc.contains("\\u003cscript>"), "nonce must escape `<`");
        assert!(doc.contains(OFFLINE_FRAME_CSP));
        assert!(doc.contains(":root{background-color:Canvas}"));
    }

    #[test]
    fn harness_seals_inner_iframe_with_sandbox_csp_and_permissions() {
        let inner = preview_document("<p>Hi \"there\" &amp; <ok></p>", "abc-123");
        let wasm_harness = preview_harness(&inner);
        assert!(wasm_harness.contains(PREVIEW_HARNESS_CSP));
        assert!(wasm_harness.contains("sandbox=\"allow-scripts\""));
        assert!(wasm_harness.contains("referrerpolicy=\"no-referrer\""));
        assert!(wasm_harness.contains(OFFLINE_FRAME_PERMISSIONS));
        assert!(wasm_harness.contains("srcdoc=\"&lt;!doctype html>"));

        let desktop = desktop_preview_harness(&inner, "abc-123");
        assert!(desktop.contains(LEAVING_MESSAGE_TYPE));
        assert!(desktop.contains("sandbox=\"allow-scripts\""));
    }
}
