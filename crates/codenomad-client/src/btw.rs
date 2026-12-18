//! Bounded HTTP contract for ephemeral `/btw` side questions (`POST /api/session/:id/generate`),
//! mirroring `packages/ui/src/components/prompt-input/usePromptAside.ts`.
use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
};
use serde_json::{Value, json};

const GENERATE_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_PROMPT_BYTES: usize = 256 * 1024;

#[cfg(not(target_arch = "wasm32"))]
const GENERATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Matches OpenCode's native `/btw` instructions used by Solid `usePromptAside.ts`.
pub const BTW_INSTRUCTIONS: &str = "The user is asking a quick side question about the conversation so far. Answer directly and concisely in markdown from what you already know. Do not call any tools and do not take any actions.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsideAnswer {
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AsideRequestError {
    ServerMessage(String),
    HttpStatus(u16),
    InvalidRequest,
    UnexpectedResponse,
    Transport,
}

impl AsideRequestError {
    pub fn server_message(&self) -> Option<&str> {
        match self {
            Self::ServerMessage(message) => Some(message.as_str()),
            _ => None,
        }
    }
}

impl std::fmt::Display for AsideRequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ServerMessage(message) => f.write_str(message),
            Self::HttpStatus(code) => write!(f, "HTTP {code}"),
            Self::InvalidRequest => f.write_str("invalid session generate request"),
            Self::UnexpectedResponse => f.write_str("unexpected session generate response"),
            Self::Transport => f.write_str("session generate request failed"),
        }
    }
}

impl std::error::Error for AsideRequestError {}

/// Formats a user question with the native `/btw` system instructions.
pub fn format_btw_prompt(question: &str) -> String {
    format!("{BTW_INSTRUCTIONS}\n\n{}", question.trim())
}

fn with_timeout(request: crate::http::RequestBuilder) -> crate::http::RequestBuilder {
    #[cfg(not(target_arch = "wasm32"))]
    {
        request.timeout(GENERATE_TIMEOUT)
    }
    #[cfg(target_arch = "wasm32")]
    {
        request
    }
}

fn extract_text(body: &Value) -> Option<String> {
    body["text"]
        .as_str()
        .or_else(|| body["data"]["text"].as_str())
        .map(|s| s.trim().to_owned())
}

fn extract_error_message(body: &[u8]) -> Option<String> {
    if let Ok(value) = serde_json::from_slice::<Value>(body) {
        let candidate = value["error"]["message"]
            .as_str()
            .or_else(|| value["error"].as_str())
            .or_else(|| value["message"].as_str())
            .or_else(|| value["data"]["message"].as_str())
            .or_else(|| value["data"]["error"].as_str());
        if let Some(msg) = candidate.map(str::trim).filter(|s| !s.is_empty()) {
            return Some(msg.chars().take(512).collect());
        }
    }
    let plain = std::str::from_utf8(body).ok()?.trim();
    if plain.is_empty()
        || plain.starts_with('<')
        || plain.starts_with('{')
        || plain.starts_with('[')
    {
        return None;
    }
    Some(plain.chars().take(512).collect())
}

impl Backend {
    /// Performs a single session-scoped generation without mutating conversation history
    /// or session environment (`POST /workspaces/:id/instance/api/session/:session/generate`).
    pub async fn session_generate(
        &self,
        prompt: &str,
    ) -> std::result::Result<AsideAnswer, AsideRequestError> {
        let prompt = prompt.trim();
        if !valid_id(&self.workspace)
            || !valid_id(&self.session)
            || prompt.is_empty()
            || prompt.len() > MAX_PROMPT_BYTES
            || prompt.contains('\0')
        {
            return Err(AsideRequestError::InvalidRequest);
        }
        let url = format!(
            "{}workspaces/{}/instance/api/session/{}/generate",
            self.base, self.workspace, self.session
        );
        let response = with_timeout(self.client.post(url).json(&json!({"prompt": prompt})))
            .send()
            .await
            .map_err(|_| AsideRequestError::Transport)?;
        if !response.status().is_success() {
            let status = response.status();
            let bytes = crate::backend::read_bytes_limited(response, 16 * 1024)
                .await
                .unwrap_or_default();
            if let Some(detail) = extract_error_message(&bytes) {
                return Err(AsideRequestError::ServerMessage(detail));
            }
            return Err(AsideRequestError::HttpStatus(status.as_u16()));
        }
        let body = read_json_limited(response, GENERATE_RESPONSE_BYTES)
            .await
            .map_err(|_| AsideRequestError::UnexpectedResponse)?;
        let text = extract_text(&body).ok_or(AsideRequestError::UnexpectedResponse)?;
        Ok(AsideAnswer { text })
    }

    /// Sends a `/btw` side question using the native `/btw` instructions prefix.
    pub async fn ask_btw(
        &self,
        question: &str,
    ) -> std::result::Result<AsideAnswer, AsideRequestError> {
        let trimmed = question.trim();
        if trimmed.is_empty() {
            return Err(AsideRequestError::InvalidRequest);
        }
        self.session_generate(&format_btw_prompt(trimmed)).await
    }

    /// Triggers native session compaction (`POST /workspaces/:id/instance/api/session/:session/compact`).
    pub async fn session_compact(&self) -> Result<()> {
        if !valid_id(&self.workspace) || !valid_id(&self.session) {
            return Err("invalid session compact request".into());
        }
        let url = format!(
            "{}workspaces/{}/instance/api/session/{}/compact",
            self.base, self.workspace, self.session
        );
        let response = with_timeout(self.client.post(url).json(&json!({})))
            .send()
            .await?;
        crate::agent_api::confirm_control(response)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::http::Http;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        thread,
    };

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn ask_btw_posts_prefixed_prompt_and_decodes_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let seen_c = Arc::clone(&seen);
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let head_end = loop {
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    break buf.len();
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break p + 4;
                }
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
            let len = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while buf.len() < head_end + len {
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            seen_c.lock().unwrap().push((
                head.lines().next().unwrap_or("").to_owned(),
                String::from_utf8_lossy(&buf[head_end..head_end + len]).into_owned(),
            ));
            let body = json!({"data": {"text": "  Short markdown answer.  "}}).to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let backend = Backend {
            client: Http::new().unwrap(),
            base: format!("http://{addr}/"),
            workspace: "ws_1".into(),
            session: "ses_1".into(),
            session_directory: None,
            client_id: "c1".into(),
            fresh_mode: false,
        };
        let answer = block_on(backend.ask_btw("Why did the test fail?")).unwrap();
        handle.join().unwrap();

        assert_eq!(answer.text, "Short markdown answer.");
        let reqs = seen.lock().unwrap();
        assert_eq!(
            reqs[0].0,
            "POST /workspaces/ws_1/instance/api/session/ses_1/generate HTTP/1.1"
        );
        let payload: Value = serde_json::from_str(&reqs[0].1).unwrap();
        assert_eq!(
            payload["prompt"],
            format!("{BTW_INSTRUCTIONS}\n\nWhy did the test fail?")
        );
    }

    #[test]
    fn ask_btw_rejects_empty_question() {
        let backend = Backend {
            client: Http::new().unwrap(),
            base: "http://127.0.0.1:9/".into(),
            workspace: "ws_1".into(),
            session: "ses_1".into(),
            session_directory: None,
            client_id: "c1".into(),
            fresh_mode: false,
        };
        assert_eq!(
            block_on(backend.ask_btw("   ")),
            Err(AsideRequestError::InvalidRequest)
        );
    }

    #[test]
    fn extract_error_message_accepts_json_and_plain_text_but_rejects_html_and_raw_json() {
        assert_eq!(
            extract_error_message(br#"{"error":{"message":"Rate limit exceeded"}}"#).as_deref(),
            Some("Rate limit exceeded")
        );
        assert_eq!(
            extract_error_message(b"HTTP upstream quota exhausted").as_deref(),
            Some("HTTP upstream quota exhausted")
        );
        assert_eq!(extract_error_message(b"<html>502 Bad Gateway</html>"), None);
        assert_eq!(extract_error_message(b"[\"raw\",\"array\"]"), None);
        assert_eq!(extract_error_message(b"{}"), None);
    }

    #[test]
    fn session_compact_posts_to_session_endpoint_and_rejects_invalid_ids() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let seen_c = Arc::clone(&seen);
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let head_end = loop {
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    break buf.len();
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break p + 4;
                }
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
            let len = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while buf.len() < head_end + len {
                let n = stream.read(&mut tmp).unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            seen_c.lock().unwrap().push((
                head.lines().next().unwrap_or("").to_owned(),
                String::from_utf8_lossy(&buf[head_end..head_end + len]).into_owned(),
            ));
            let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let backend = Backend {
            client: Http::new().unwrap(),
            base: format!("http://{addr}/"),
            workspace: "ws_1".into(),
            session: "ses_1".into(),
            session_directory: None,
            client_id: "c1".into(),
            fresh_mode: false,
        };
        block_on(backend.session_compact()).unwrap();
        handle.join().unwrap();

        let reqs = seen.lock().unwrap();
        assert_eq!(
            reqs[0].0,
            "POST /workspaces/ws_1/instance/api/session/ses_1/compact HTTP/1.1"
        );
        assert_eq!(reqs[0].1, "{}");

        let bad = Backend {
            workspace: String::new(),
            ..backend
        };
        assert!(block_on(bad.session_compact()).is_err());
    }
}
