//! Bounded HTTP mutations for Git discard and commit amend on CodeNomad's owned worktrees.
use crate::http::RequestBuilder;
use crate::{
    backend::{Backend, OversizedResponse, read_json_limited},
    git::{GitError, Refusal, exact_path},
    history::{Result, valid_id},
};
use reqwest::Url;
use serde_json::{Value, json};

const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_COMMIT_MESSAGE_BYTES: usize = 16_384;
const MAX_PATHS: usize = 8192;

fn valid_slug(slug: &str) -> bool {
    !matches!(slug, "" | "." | "..") && slug.len() <= 200 && !slug.chars().any(char::is_control)
}

fn valid_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

async fn read_mutation(request: RequestBuilder) -> Result<Value> {
    let response = request.send().await?;
    if response.status().is_success() {
        return read_json_limited(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(|error| {
                if error.is::<OversizedResponse>() || error.is::<serde_json::Error>() {
                    GitError::UnconfirmedMutation.into()
                } else {
                    error
                }
            });
    }
    let status = response.status().as_u16();
    let data = read_json_limited(response, MAX_RESPONSE_BYTES)
        .await
        .unwrap_or(Value::Null);
    let message = data["error"]
        .as_str()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .or_else(|| {
            data["message"]
                .as_str()
                .map(str::trim)
                .filter(|m| !m.is_empty())
        })
        .map(str::to_owned);
    Err(Refusal::new(status, data["code"].as_str().map(str::to_owned), message).into())
}

impl Backend {
    fn git_ops_tree_route(&self, slug: &str, tail: &str) -> Result<Url> {
        if !valid_id(&self.workspace) || !valid_slug(slug) {
            return Err(GitError::InvalidRequest.into());
        }
        let mut url = Url::parse(&self.base).map_err(|_| GitError::InvalidRequest)?;
        url.path_segments_mut()
            .map_err(|_| GitError::InvalidRequest)?
            .pop_if_empty()
            .extend([
                "api",
                "workspaces",
                &self.workspace,
                "worktrees",
                slug,
                tail,
            ]);
        Ok(url)
    }

    /// Discards unstaged (and optionally staged) changes for `paths` in worktree `slug`.
    /// Sent as one request so the server validates all paths before mutating any file.
    pub async fn git_discard(
        &self,
        slug: &str,
        directory: &str,
        paths: &[String],
        include_staged: bool,
        also_unstaged: &[String],
    ) -> Result<()> {
        if paths.is_empty() || paths.len() > MAX_PATHS {
            return Err(GitError::InvalidRequest.into());
        }
        for path in paths {
            exact_path(path, directory)?;
        }
        let mut route = self.git_ops_tree_route(slug, "git-discard")?;
        route
            .path_segments_mut()
            .map_err(|_| GitError::InvalidRequest)?
            .push("confirmed");
        let value = read_mutation(self.client.post(route).json(
            &json!({"paths": paths, "staged": include_staged, "alsoUnstaged": also_unstaged}),
        ))
        .await?;
        if value["ok"] != true {
            return Err(GitError::UnconfirmedMutation.into());
        }
        Ok(())
    }

    /// Amends the displayed HEAD, using a distinct route that requires a supported precondition.
    pub async fn git_commit_amend(
        &self,
        slug: &str,
        head: &str,
        reference: &str,
        message: &str,
    ) -> Result<Option<String>> {
        let message = message.trim();
        if !valid_sha(head)
            || message.is_empty()
            || message.len() > MAX_COMMIT_MESSAGE_BYTES
            || message.contains('\0')
        {
            return Err(GitError::InvalidRequest.into());
        }
        let mut route = self.git_ops_tree_route(slug, "git-commit-amend")?;
        route
            .path_segments_mut()
            .map_err(|_| GitError::InvalidRequest)?
            .push(head);
        let value = read_mutation(
            self.client
                .post(route)
                .json(&json!({"message": message, "reference": reference})),
        )
        .await?;
        if value["ok"] != true {
            return Err(GitError::UnconfirmedMutation.into());
        }
        match &value["commitSha"] {
            Value::Null => Ok(None),
            Value::String(sha) if valid_sha(sha) => Ok(Some(sha.clone())),
            _ => Err(GitError::UnconfirmedMutation.into()),
        }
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
    fn discard_and_commit_amend_send_expected_payloads() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let seen_c = Arc::clone(&seen);
        let sha = "a".repeat(40);
        let replies = vec![
            ("200 OK", json!({"ok": true}).to_string()),
            ("200 OK", json!({"ok": true, "commitSha": sha}).to_string()),
        ];
        let handle = thread::spawn(move || {
            for (status, body) in replies {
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
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
                stream.flush().unwrap();
            }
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
        block_on(backend.git_discard(
            "root",
            "/repo",
            &["src/a.rs".into(), " file.txt".into()],
            true,
            &[],
        ))
        .unwrap();
        let expected = "b".repeat(40);
        let amended_sha =
            block_on(backend.git_commit_amend("root", &expected, "refs/heads/main", "amend msg"))
                .unwrap();
        handle.join().unwrap();

        assert_eq!(amended_sha.as_deref(), Some("a".repeat(40).as_str()));
        let reqs = seen.lock().unwrap();
        assert_eq!(
            reqs[0].0,
            "POST /api/workspaces/ws_1/worktrees/root/git-discard/confirmed HTTP/1.1"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&reqs[0].1).unwrap(),
            json!({"paths": ["src/a.rs", " file.txt"], "staged": true, "alsoUnstaged":[]})
        );
        assert_eq!(
            reqs[1].0,
            format!(
                "POST /api/workspaces/ws_1/worktrees/root/git-commit-amend/{expected} HTTP/1.1"
            )
        );
        assert_eq!(
            serde_json::from_str::<Value>(&reqs[1].1).unwrap(),
            json!({"message": "amend msg", "reference": "refs/heads/main"})
        );
        let too_many: Vec<String> = (0..=MAX_PATHS).map(|i| format!("f{i}.txt")).collect();
        assert!(block_on(backend.git_discard("root", "/repo", &too_many, false, &[])).is_err());
    }
}
