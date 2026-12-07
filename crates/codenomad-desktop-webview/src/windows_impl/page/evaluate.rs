use crate::WebViewError;
use serde_json::{Value, json};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAX_RESULT_BYTES: usize = 100 * 1024;
// Includes CDP's wrapper and a second round of JSON string escaping.
pub(super) const MAX_CDP_BYTES: usize = 640 * 1024;
const MAX_EXCEPTION_CHARS: usize = 800;
const TOO_LARGE: &str = "Page JavaScript result exceeds 100 KiB. Return a smaller value.";
const NOT_JSON: &str =
    "Page JavaScript result is not JSON-serializable. Return a plain JSON value.";
const TIMED_OUT: &str = "Page JavaScript did not settle before the preview deadline.";

// Settle with a primitive: a page's Object.prototype.then cannot replace the envelope.
const RESULT: &str = r#"
    const remaining = Math.min({timeout}, {deadline} - Date.now());
    if (remaining <= 0) return "t";
    const stringify = JSON.stringify;
    const stopTimer = clearTimeout.bind(globalThis);
    return new Promise(resolve => {
        const timer = setTimeout(() => resolve("t"), remaining);
        const finish = envelope => {
            resolve(envelope);
            stopTimer(timer);
        };
        void (async () => {
            let value;
            try {
                value = await run();
            } catch (error) {
                finish("e" + String(error).slice(0, {exceptionLimit}).toWellFormed());
                return;
            }
            try {
                const encoded = stringify(value === undefined ? null : value);
                finish(typeof encoded !== "string" ? "i" : encoded.length > {limit} ? "b" : "v" + encoded);
            } catch {
                finish("i");
            }
        })();
    });
"#;

pub(super) fn call(
    script: &str,
    handle: Option<&str>,
    deadline: Instant,
) -> Result<(&'static str, Value), WebViewError> {
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .as_millis();
    if remaining == 0 {
        return Err(WebViewError::RuntimeInitFailed);
    }
    let mut params = json!({
        "awaitPromise": true,
        "returnByValue": true,
        "userGesture": false,
        "objectGroup": super::OBJECT_GROUP,
    });
    let deadline_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        + remaining;
    let result = RESULT
        .replace("{deadline}", &deadline_ms.to_string())
        .replace("{timeout}", &remaining.to_string())
        .replace("{limit}", &MAX_RESULT_BYTES.to_string())
        .replace("{exceptionLimit}", &MAX_EXCEPTION_CHARS.to_string());
    if let Some(handle) = handle {
        params["objectId"] = json!(handle);
        params["arguments"] = json!([{ "objectId": handle }, { "value": script }]);
        params["functionDeclaration"] = json!(format!(
            r#"async function(element, source) {{
                if (!element.isConnected) return "s";
                const run = () => {{
                    const fn = new Function("return (\n" + source + "\n);")();
                    if (typeof fn !== "function") throw new TypeError("Pass a function when using ref.");
                    return Reflect.apply(fn, element, [element]);
                }};
                {result}
            }}"#
        ));
        return Ok(("Runtime.callFunctionOn", params));
    }

    // Compile an expression first, then a statement body. Only invoke the one that compiled:
    // a runtime SyntaxError is an exception, never a reason to run the script a second time.
    let source = json!(script);
    params["expression"] = json!(format!(
        r#"(async () => {{
            const source = {source};
            const run = () => {{
                const AsyncFunction = (async () => {{}}).constructor;
                const expression = text => {{
                    try {{
                        return new AsyncFunction("return (\n" + text + "\n);");
                    }} catch (error) {{
                        if (!(error instanceof SyntaxError)) throw error;
                    }}
                }};
                let fn = expression(source);
                // A semicolon inside a literal can look like the start of trailing trivia.
                // Only use a cut the parser accepts, without running any of the candidates.
                const tail = /(?<!;);(?:[;\s]|\/\/[^\r\n\u2028\u2029]*|\/\*(?:[^*]|\*(?!\/))*\*\/)*$/gu;
                for (let match; !fn && (match = tail.exec(source)) && match.index; tail.lastIndex = match.index + 1) {{
                    fn = expression(source.slice(0, match.index));
                }}
                return (fn ?? new AsyncFunction(source))();
            }};
            {result}
        }})()"#
    ));
    params["timeout"] = json!(remaining.min(u128::from(u64::MAX)) as u64);
    Ok(("Runtime.evaluate", params))
}

pub(super) fn normalize(raw: &str) -> Value {
    if raw.len() > MAX_CDP_BYTES {
        return json!({ "error": TOO_LARGE });
    }
    let Ok(raw) = serde_json::from_str::<Value>(raw) else {
        return json!({ "error": NOT_JSON });
    };
    if let Some(error) = raw.get("exceptionDetails") {
        let detail = error["exception"]["description"]
            .as_str()
            .or_else(|| error["exception"]["value"].as_str())
            .or_else(|| error["text"].as_str())
            .unwrap_or("Unknown exception");
        return exception(detail);
    }
    let envelope = raw["result"]["value"].as_str().unwrap_or("");
    if let Some(detail) = envelope.strip_prefix('e') {
        return exception(detail);
    }
    match envelope {
        "s" => return json!({ "error": "Unknown or stale ref in this preview" }),
        "t" => return json!({ "error": TIMED_OUT }),
        "b" => return json!({ "error": TOO_LARGE }),
        _ => {}
    }
    let encoded = envelope.strip_prefix('v');
    if encoded.is_some_and(|text| text.len() > MAX_RESULT_BYTES) {
        return json!({ "error": TOO_LARGE });
    }
    match encoded.and_then(|text| serde_json::from_str::<Value>(text).ok()) {
        Some(value) => json!({ "value": value }),
        None => json!({ "error": NOT_JSON }),
    }
}

fn exception(detail: &str) -> Value {
    let detail: String = detail.chars().take(MAX_EXCEPTION_CHARS).collect();
    json!({ "error": format!("Page JavaScript threw an exception. Check the script before retrying. {detail}") })
}
