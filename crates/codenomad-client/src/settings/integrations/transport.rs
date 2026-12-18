use super::{IntegrationError, IntegrationResult};
use crate::backend::{Backend, read_json};
use serde_json::Value;

pub(super) async fn send_get(
    backend: &Backend,
    url: &str,
    query: &[(&str, &str)],
) -> IntegrationResult<reqwest::Response> {
    get_request(backend, url, query)
        .send()
        .await
        .map_err(|_| IntegrationError::Failed)
}

pub(super) fn get_request(
    backend: &Backend,
    url: &str,
    query: &[(&str, &str)],
) -> crate::http::RequestBuilder {
    let request = backend
        .client
        .get(url)
        .query(query)
        .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    request
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) async fn send_post_json(
    backend: &Backend,
    url: &str,
    query: &[(&str, &str)],
    body: &Value,
) -> IntegrationResult<Value> {
    let request = backend
        .client
        .post(url)
        .query(query)
        .header(reqwest::header::CACHE_CONTROL, "no-store")
        .json(body);
    let response = request.send().await.map_err(|_| IntegrationError::Failed)?;
    parse_ok_json(response).await
}

#[cfg(target_arch = "wasm32")]
pub(super) async fn send_post_json(
    backend: &Backend,
    url: &str,
    query: &[(&str, &str)],
    body: &Value,
) -> IntegrationResult<Value> {
    let (status, parsed) = post_web_receipt(backend, url, query, body).await?;
    let status = reqwest::StatusCode::from_u16(status).map_err(|_| IntegrationError::Failed)?;
    classify_json_response(status, parsed)
}

/// Keep the HTTP status and exact receipt for the catalog source tracker.
#[cfg(target_arch = "wasm32")]
pub async fn post_web_receipt(
    backend: &Backend,
    url: &str,
    query: &[(&str, &str)],
    body: &Value,
) -> IntegrationResult<(u16, Option<Value>)> {
    use js_sys::{Reflect, Uint8Array};
    use wasm_bindgen::{JsCast, JsValue, closure::Closure};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{
        AbortController, Headers, ReadableStreamDefaultReader, Request, RequestCredentials,
        RequestInit, Response,
    };

    const MAX_MUTATION_BODY: usize = 1_048_576;

    struct AbortGuard {
        controller: AbortController,
        window: web_sys::Window,
        timer: i32,
        _on_timeout: Closure<dyn FnMut()>,
    }
    impl Drop for AbortGuard {
        fn drop(&mut self) {
            self.window.clear_timeout_with_handle(self.timer);
            self.controller.abort();
        }
    }

    let mut full_url = reqwest::Url::parse(url).map_err(|_| IntegrationError::Failed)?;
    if !full_url.as_str().starts_with(&backend.base) {
        return Err(IntegrationError::Failed);
    }
    {
        let mut pairs = full_url.query_pairs_mut();
        for (key, value) in query {
            pairs.append_pair(key, value);
        }
    }
    let window = web_sys::window().ok_or(IntegrationError::Failed)?;
    let controller = AbortController::new().map_err(|_| IntegrationError::Failed)?;
    let deadline = controller.clone();
    let on_timeout = Closure::wrap(Box::new(move || deadline.abort()) as Box<dyn FnMut()>);
    let timer = window
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            on_timeout.as_ref().unchecked_ref(),
            crate::http::REQUEST_TIMEOUT.as_millis() as i32,
        )
        .map_err(|_| IntegrationError::Failed)?;
    let abort = AbortGuard {
        controller,
        window,
        timer,
        _on_timeout: on_timeout,
    };
    let headers = Headers::new().map_err(|_| IntegrationError::Failed)?;
    if backend.client.relayed() {
        let proof = backend
            .client
            .relay_authority(&full_url)
            .ok_or(IntegrationError::Failed)?;
        headers
            .set("x-codenomad-backend-authority", proof)
            .map_err(|_| IntegrationError::Failed)?;
    }
    headers
        .set("content-type", "application/json")
        .map_err(|_| IntegrationError::Failed)?;
    headers
        .set("cache-control", "no-store")
        .map_err(|_| IntegrationError::Failed)?;
    let payload = serde_json::to_string(body).map_err(|_| IntegrationError::Failed)?;
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_credentials(RequestCredentials::SameOrigin);
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(&payload));
    init.set_signal(Some(&abort.controller.signal()));
    // Reject HTTP redirects (including 307/308) so single-shot mutations are never replayed.
    Reflect::set(
        &init,
        &JsValue::from_str("redirect"),
        &JsValue::from_str("error"),
    )
    .map_err(|_| IntegrationError::Failed)?;
    Reflect::set(
        &init,
        &JsValue::from_str("cache"),
        &JsValue::from_str("no-store"),
    )
    .map_err(|_| IntegrationError::Failed)?;
    let request = Request::new_with_str_and_init(full_url.as_str(), &init)
        .map_err(|_| IntegrationError::Failed)?;
    let response: Response = JsFuture::from(abort.window.fetch_with_request(&request))
        .await
        .and_then(JsCast::dyn_into)
        .map_err(|_| IntegrationError::Failed)?;
    let parsed = if response
        .headers()
        .get("content-length")
        .ok()
        .flatten()
        .and_then(|len| len.parse::<usize>().ok())
        .is_some_and(|len| len > MAX_MUTATION_BODY)
    {
        None
    } else if let Some(reader) = response.body().and_then(|stream| {
        stream
            .get_reader()
            .dyn_into::<ReadableStreamDefaultReader>()
            .ok()
    }) {
        let mut bytes = Vec::new();
        let mut ok = true;
        loop {
            let Ok(chunk) = JsFuture::from(reader.read()).await else {
                ok = false;
                break;
            };
            if Reflect::get(&chunk, &JsValue::from_str("done"))
                .ok()
                .and_then(|v| v.as_bool())
                == Some(true)
            {
                break;
            }
            let Ok(chunk) = Reflect::get(&chunk, &JsValue::from_str("value"))
                .and_then(JsCast::dyn_into::<Uint8Array>)
            else {
                ok = false;
                break;
            };
            if chunk.length() as usize > MAX_MUTATION_BODY.saturating_sub(bytes.len()) {
                let _ = reader.cancel();
                ok = false;
                break;
            }
            bytes.extend_from_slice(&chunk.to_vec());
        }
        ok.then(|| serde_json::from_slice::<Value>(&bytes).ok())
            .flatten()
    } else {
        None
    };
    Ok((response.status(), parsed))
}

pub(super) async fn parse_ok_json(response: reqwest::Response) -> IntegrationResult<Value> {
    let status = response.status();
    let body = read_json(response).await.ok();
    classify_json_response(status, body)
}

fn classify_json_response(
    status: reqwest::StatusCode,
    body: Option<Value>,
) -> IntegrationResult<Value> {
    if status.is_success() {
        return body.ok_or(IntegrationError::Failed);
    }
    if status == reqwest::StatusCode::METHOD_NOT_ALLOWED
        || status == reqwest::StatusCode::NOT_IMPLEMENTED
    {
        return Err(IntegrationError::RouteUnsupported);
    }
    if let Some(code) = body
        .as_ref()
        .and_then(|v| v.get("code"))
        .and_then(Value::as_str)
        .filter(|code| !code.is_empty() && code.len() <= 32)
    {
        return Err(IntegrationError::Code(code.to_owned()));
    }
    if status == reqwest::StatusCode::NOT_FOUND && is_missing_route_body(body.as_ref()) {
        return Err(IntegrationError::RouteUnsupported);
    }
    Err(IntegrationError::Failed)
}

fn is_missing_route_body(body: Option<&Value>) -> bool {
    let Some(value) = body else {
        return true;
    };
    let Some(map) = value.as_object() else {
        return true;
    };
    match map.get("error").and_then(Value::as_str) {
        None => true,
        Some(message) => message.eq_ignore_ascii_case("not found") || message.starts_with("Route "),
    }
}
