use crate::shared::read_capped;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::{process::Stdio, sync::LazyLock, time::Duration};

use super::super::repository_source::{Provider, Repository, tea_login};

const BODY_BYTES: usize = 4 * 1024 * 1024;
static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
        .expect("static forge HTTP client")
});

pub(in crate::git) struct Reply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    pub access: &'static str,
}

async fn cli(program: &str, args: &[&str]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut command = crate::bench::command(program);
    command
        .args(args)
        .envs([
            ("GH_PROMPT_DISABLED", "1"),
            ("GH_NO_UPDATE_NOTIFIER", "1"),
            ("GH_TELEMETRY", "0"),
            ("GH_PAGER", ""),
            ("GLAB_NO_PROMPT", "1"),
            ("GLAB_CHECK_UPDATE", "false"),
            ("GLAB_SEND_TELEMETRY", "0"),
            ("GLAB_NOTIFY_SKILL_UPDATES", "false"),
            ("GLAB_PAGER", ""),
            ("NO_COLOR", "1"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let mut child = crate::bench::spawn(&mut command).ok()?;
    let stdout = child.stdout.take()?;
    let stderr = child.stderr.take()?;
    let (_, out, err) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::try_join!(child.wait(), read_capped(stdout, BODY_BYTES), read_capped(stderr, 64 * 1024))
    })
    .await
    .ok()?
    .ok()?;
    Some((out, err))
}

fn included(output: &[u8]) -> Option<(u16, HeaderMap, &[u8])> {
    let mut lines = output.split_inclusive(|&byte| byte == b'\n');
    let status = std::str::from_utf8(lines.next()?).ok()?;
    let status = status.strip_prefix("HTTP/")?.split_ascii_whitespace().nth(1)?.parse().ok()?;
    let mut headers = HeaderMap::new();
    let mut offset = output.iter().position(|&b| b == b'\n').map_or(output.len(), |index| index + 1);
    for line in lines {
        offset += line.len();
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            break;
        }
        if let Some(at) = line.iter().position(|&b| b == b':')
            && let Ok(name) = HeaderName::from_bytes(&line[..at])
            && let Ok(value) = HeaderValue::from_bytes(line[at + 1..].trim_ascii())
        {
            headers.append(name, value);
        }
    }
    Some((status, headers, &output[offset..]))
}

async fn authenticated(repo: &Repository, route: &str) -> Option<Reply> {
    let (status, headers, body) = if repo.provider == Provider::Gitea {
        let login = match &repo.tea_login {
            Some(login) => login.clone(),
            None => tea_login(&repo.host).await?,
        };
        let (body, err) = cli("tea", &["api", &format!("--login={login}"), "-i", &format!("/{route}")]).await?;
        let (status, headers, _) = included(&err)?;
        (status, headers, body)
    } else {
        let program = if repo.provider == Provider::GitHub { "gh" } else { "glab" };
        let (out, _) = cli(program, &["api", "--hostname", &repo.host, "-i", route]).await?;
        let (status, headers, body) = included(&out)?;
        (status, headers, body.to_owned())
    };
    Some(Reply { status, headers, body, access: "cli" })
}

pub(in crate::git) async fn read(repo: &Repository, route: &str) -> Result<Reply, &'static str> {
    if let Some(reply) = authenticated(repo, route).await {
        if !repo.public()
            || !matches!(reply.status, 401 | 403)
            || reply.headers.get("x-ratelimit-remaining").is_some_and(|value| value == "0")
        {
            return Ok(reply);
        }
    }
    let base = match repo.host.as_str() {
        "github.com" => "https://api.github.com/",
        "gitlab.com" => "https://gitlab.com/api/v4/",
        "codeberg.org" => "https://codeberg.org/api/v1/",
        "gitea.com" => "https://gitea.com/api/v1/",
        _ => return Err("sign_in"),
    };
    let mut response = HTTP
        .get(format!("{base}{route}"))
        .header("accept", "application/json")
        .header("user-agent", "CodeNomad")
        .send()
        .await
        .map_err(|_| "unavailable")?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "unavailable")? {
        if body.len() + chunk.len() > BODY_BYTES {
            return Err("unavailable");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Reply { status, headers, body, access: "anonymous" })
}

#[test]
fn cli_headers_allow_pagination_on_both_stdout_and_stderr_formats() {
    let response = b"HTTP/2.0 200 OK\r\nX-Next-Page: 2\r\nX-Total: 41\r\n\r\n[{\"title\":\"line\\nnext\"}]";
    let (status, headers, body) = included(response).unwrap();
    assert_eq!(status, 200);
    assert_eq!(headers["x-next-page"], "2");
    assert_eq!(headers["x-total"], "41");
    assert_eq!(body, b"[{\"title\":\"line\\nnext\"}]");
    let (status, headers, _) = included(b"HTTP/1.1 404 Not Found\nX-Total-Count: 0\n").unwrap();
    assert_eq!(status, 404);
    assert_eq!(headers["x-total-count"], "0");
}
