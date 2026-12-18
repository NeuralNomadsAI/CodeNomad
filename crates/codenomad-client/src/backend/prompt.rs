use super::Backend;
#[cfg(not(target_arch = "wasm32"))]
use super::percent_encode_header;
use crate::history::{self, Result};
use serde_json::Value;

#[cfg(not(target_arch = "wasm32"))]
const PROMPT_UPLOAD_CHUNK: usize = 64 * 1024;

#[cfg(not(target_arch = "wasm32"))]
struct UploadChunks {
    body: Vec<u8>,
    offset: usize,
    progress: std::sync::Arc<tokio::sync::Notify>,
}

#[cfg(not(target_arch = "wasm32"))]
impl futures_lite::Stream for UploadChunks {
    type Item = std::result::Result<Vec<u8>, std::io::Error>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        if self.offset >= self.body.len() {
            return std::task::Poll::Ready(None);
        }
        self.progress.notify_one();
        if self.offset == 0 && self.body.len() <= PROMPT_UPLOAD_CHUNK {
            let chunk = std::mem::take(&mut self.body);
            return std::task::Poll::Ready(Some(Ok(chunk)));
        }
        let start = self.offset;
        let end = (start + PROMPT_UPLOAD_CHUNK).min(self.body.len());
        self.offset = end;
        std::task::Poll::Ready(Some(Ok(self.body[start..end].to_vec())))
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn send_prompt_with_idle_timeout(
    request: crate::http::RequestBuilder,
    idle_timeout: std::time::Duration,
    progress: std::sync::Arc<tokio::sync::Notify>,
) -> std::result::Result<reqwest::Response, crate::prompt::PromptError> {
    enum Step {
        Done(std::result::Result<reqwest::Response, reqwest::Error>),
        Progress,
        Idle,
    }
    let mut send = Box::pin(request.send());
    let mut sleep = Box::pin(tokio::time::sleep(idle_timeout));
    loop {
        match futures_lite::future::or(
            async { Step::Done(send.as_mut().await) },
            futures_lite::future::or(
                async {
                    progress.notified().await;
                    Step::Progress
                },
                async {
                    sleep.as_mut().await;
                    Step::Idle
                },
            ),
        )
        .await
        {
            Step::Done(result) => {
                return result.map_err(|error| {
                    // The dedicated prompt client has no proxy, redirects or retry policy,
                    // and this streamed body cannot be replayed. A refused dial has no HTTP peer.
                    use std::error::Error;
                    let mut cause = error.source();
                    while let Some(source) = cause {
                        if error.is_connect()
                            && source.downcast_ref::<std::io::Error>().is_some_and(|io| {
                                io.kind() == std::io::ErrorKind::ConnectionRefused
                            })
                        {
                            eprintln!(
                                "Session input POST refused before dispatch: connection refused"
                            );
                            return crate::prompt::PromptError::Rejected;
                        }
                        cause = source.source();
                    }
                    send_transport_error(&error)
                });
            }
            Step::Progress => {
                sleep
                    .as_mut()
                    .reset(tokio::time::Instant::now() + idle_timeout);
            }
            Step::Idle => {
                eprintln!("Session input POST acknowledgement stalled for {idle_timeout:?}");
                return Err(crate::prompt::PromptError::Unconfirmed);
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn send_transport_error(error: &reqwest::Error) -> crate::prompt::PromptError {
    // A connection error describes the failed connection, not the dispatch history of the POST.
    if error.is_builder() {
        return crate::prompt::PromptError::Rejected;
    }
    crate::prompt::PromptError::Unconfirmed
}

pub(crate) const PRE_DISPATCH_HEADER: &str = "x-codenomad-before-dispatch";

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn before_dispatch(response: &reqwest::Response) -> bool {
    let mut values = response.headers().get_all(PRE_DISPATCH_HEADER).iter();
    values.next().is_some_and(|value| value == "1") && values.next().is_none()
}

pub(crate) fn classify_http_error(
    status: u16,
    before_dispatch: bool,
) -> crate::prompt::PromptError {
    if status == 401 {
        return crate::prompt::PromptError::AuthenticationRequired { before_dispatch };
    }
    if before_dispatch && (400..600).contains(&status) {
        return crate::prompt::PromptError::Rejected;
    }
    crate::prompt::PromptError::Unconfirmed
}

fn prompt_http_error(status: u16, before_dispatch: bool) -> crate::prompt::PromptError {
    eprintln!("Prompt POST failed: HTTP {status} (before_dispatch={before_dispatch})");
    classify_http_error(status, before_dispatch)
}

impl Backend {
    fn current_unix_ms() -> Option<u64> {
        web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .ok()
            .and_then(|d| u64::try_from(d.as_millis()).ok())
            .filter(|ms| *ms > 0)
    }

    pub async fn prompt(
        &self,
        input: &crate::prompt::Prompt,
    ) -> Result<crate::prompt::Acknowledgement> {
        let body = crate::prompt::encode(input)?;
        self.send_encoded_prompt(input.id.as_deref(), body).await
    }

    pub(crate) async fn send_encoded_prompt(
        &self,
        attempted_id: Option<&str>,
        body: Vec<u8>,
    ) -> Result<crate::prompt::Acknowledgement> {
        if self.client.server_identity_mismatch() {
            return Err(crate::prompt::PromptError::Rejected.into());
        }
        if let (Some(id), Some(now)) = (
            attempted_id.filter(|id| history::valid_id(id)),
            Self::current_unix_ms(),
        ) {
            self.record_message_created_if_absent(id, now);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let response = {
            let url = format!(
                "{}workspaces/{}/instance/api/session/{}/prompt",
                self.base, self.workspace, self.session
            );
            let idle_timeout = self.client.prompt_idle_timeout();
            let progress = std::sync::Arc::new(tokio::sync::Notify::new());
            let length = body.len();
            let mut request = self
                .client
                .post_prompt(url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(reqwest::header::CONTENT_LENGTH, length)
                .body(reqwest::Body::wrap_stream(UploadChunks {
                    body,
                    offset: 0,
                    progress: progress.clone(),
                }));
            if let Some(directory) = &self.session_directory {
                request = request.query(&[("directory", directory.as_str())]).header(
                    "x-codenomad-session-directory",
                    percent_encode_header(directory),
                );
            }
            let response = send_prompt_with_idle_timeout(request, idle_timeout, progress).await?;
            if !response.status().is_success() {
                return Err(prompt_http_error(
                    response.status().as_u16(),
                    before_dispatch(&response),
                )
                .into());
            }
            crate::prompt_receipt::read_with_idle_timeout(response, idle_timeout).await
        };
        #[cfg(target_arch = "wasm32")]
        let response = {
            let idle_timeout = crate::http::PROMPT_IDLE_TIMEOUT;
            // Fetch exposes no upload progress for a byte-array request. Bound the
            // response body by idle time without imposing a wall clock on the upload.
            let receipt = crate::prompt_browser::post(self, "prompt", &body, None).await?;
            if !receipt.response.ok() {
                return Err(prompt_http_error(
                    receipt.response.status(),
                    receipt.before_dispatch(),
                )
                .into());
            }
            crate::prompt_receipt::read_browser(&receipt.response, idle_timeout).await
        };
        let response = response.map_err(|_| crate::prompt::PromptError::Unconfirmed)?;
        let native = response.get("data").unwrap_or(&response);
        if !native.is_object() {
            return Err("invalid prompt acknowledgement".into());
        }
        if native
            .get("sessionID")
            .is_some_and(|session| session != &self.session)
        {
            return Err("prompt acknowledgement belongs to another session".into());
        }
        let id = match native.get("id") {
            Some(Value::String(id)) if !id.is_empty() => Some(id.as_str()),
            None | Some(Value::Null) | Some(Value::String(_))
                if native["sessionID"] == self.session =>
            {
                attempted_id
            }
            _ => None,
        }
        .filter(|id| history::valid_id(id))
        .ok_or("prompt acknowledgement has no valid identity")?;
        if let Some(created) = native["time"]["created"]
            .as_u64()
            .or_else(|| native["created"].as_u64())
            .filter(|ms| *ms > 0)
        {
            self.record_message_created(id, created);
        } else if let Some(now) = Self::current_unix_ms() {
            self.record_message_created_if_absent(id, now);
        }
        Ok(crate::prompt::Acknowledgement { id: id.into() })
    }
}
