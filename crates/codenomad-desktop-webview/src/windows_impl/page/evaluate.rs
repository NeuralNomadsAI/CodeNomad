use crate::WebViewError;
use serde_json::{Value, json};
use std::time::Instant;

const MAX_RESULT_BYTES: usize = 100 * 1024;
const MAX_EXCEPTION_CHARS: usize = 800;
const TOO_LARGE: &str = "Page JavaScript result exceeds 100 KiB. Return a smaller value.";
const NOT_JSON: &str =
    "Page JavaScript result is not JSON-serializable. Return a plain JSON value.";

// Keep serialization in the renderer so large objects never cross CDP. Check UTF-8 bytes
// again on the host; page code controls the JavaScript realm and its built-ins.
const RESULT: &str = r#"
    const stringify = JSON.stringify;
    let value;
    try {
        value = await run();
    } catch (error) {
        return {exception: String(error).slice(0, {exceptionLimit}).toWellFormed()};
    }
    try {
        const encoded = stringify(value === undefined ? null : value);
        if (typeof encoded !== "string") return {invalid: true};
        if (encoded.length > {limit}) return {oversize: true};
        return {json: encoded};
    } catch {
        return {invalid: true};
    }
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
    let result = RESULT
        .replace("{limit}", &MAX_RESULT_BYTES.to_string())
        .replace("{exceptionLimit}", &MAX_EXCEPTION_CHARS.to_string());
    if let Some(handle) = handle {
        params["objectId"] = json!(handle);
        params["arguments"] = json!([{ "objectId": handle }]);
        params["functionDeclaration"] = json!(format!(
            r#"async function(element) {{
                if (!element.isConnected) return {{stale: true}};
                const run = () => {{
                    const fn = (
{script}
                    );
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
                let fn;
                try {{
                    fn = new AsyncFunction("return (\n" + source.trim().replace(/;$/, "") + "\n);");
                }} catch (error) {{
                    if (!(error instanceof SyntaxError)) throw error;
                    fn = new AsyncFunction(source);
                }}
                return fn();
            }};
            {result}
        }})()"#
    ));
    params["timeout"] = json!(remaining.min(u128::from(u64::MAX)) as u64);
    Ok(("Runtime.evaluate", params))
}

pub(super) fn normalize(raw: Value) -> Value {
    let result = &raw["result"]["value"];
    if let Some(error) = raw.get("exceptionDetails") {
        let detail = error["exception"]["description"]
            .as_str()
            .or_else(|| error["exception"]["value"].as_str())
            .or_else(|| error["text"].as_str())
            .unwrap_or("Unknown exception");
        return exception(detail);
    }
    if let Some(detail) = result["exception"].as_str() {
        return exception(detail);
    }
    if result["stale"] == true {
        return json!({ "error": "Unknown or stale ref in this preview" });
    }
    let encoded = result["json"].as_str();
    if result["oversize"] == true || encoded.is_some_and(|text| text.len() > MAX_RESULT_BYTES) {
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
