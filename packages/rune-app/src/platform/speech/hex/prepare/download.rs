use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use codenomad_client::{Receiver, Sender, Wake};

use super::super::manifest::ArtifactSpec;
use super::{
    HexPrepareError, HexPrepareEvent, HexPreparePhase, RunError, allowed_artifact_url, is_cancelled,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VerifyOutcome {
    Match,
    Mismatch,
    Cancelled,
}

/// Cooperatively hashes `path` on a blocking thread, polling `cancel` every chunk and awaiting
/// the blocking task to completion so the file handle is always closed before returning.
pub(super) async fn verify_file_cancellable(
    path: PathBuf,
    spec: ArtifactSpec,
    cancel: &Receiver<()>,
) -> VerifyOutcome {
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(
        move || match codenomad_client::speech::sha256_file_hex_cancellable(
            &path,
            spec.bytes,
            || is_cancelled(&cancel),
        ) {
            Ok(digest) if digest == spec.sha256 => VerifyOutcome::Match,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => VerifyOutcome::Cancelled,
            _ => VerifyOutcome::Mismatch,
        },
    )
    .await
    .unwrap_or(VerifyOutcome::Mismatch)
}

pub(super) async fn download_artifact(
    client: &reqwest::Client,
    spec: ArtifactSpec,
    partial: &Path,
    offset: u64,
    base_downloaded: u64,
    total_bytes: u64,
    cancel: &Receiver<()>,
    events: &Sender<HexPrepareEvent>,
    wake: &Wake,
) -> Result<(), RunError> {
    let initial = reqwest::Url::parse(spec.url).map_err(|_| HexPrepareError::Failed)?;
    let initial_host = initial
        .host_str()
        .ok_or(HexPrepareError::Failed)?
        .to_owned();
    let mut url = initial;
    let mut response = None;
    for _ in 0..=4 {
        if is_cancelled(cancel) {
            return Err(RunError::Cancelled);
        }
        if !allowed_artifact_url(&url, &initial_host) {
            return Err(RunError::Prepare(HexPrepareError::Failed));
        }
        let mut req = client
            .get(url.clone())
            .header(reqwest::header::ACCEPT_ENCODING, "identity");
        if offset > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={offset}-"));
        }
        let Some(res) = super::super::super::cancellable_or_shutdown(cancel, req.send()).await
        else {
            return Err(RunError::Cancelled);
        };
        let resp = res.map_err(|_| HexPrepareError::Failed)?;
        if matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                return Err(RunError::Prepare(HexPrepareError::Failed));
            };
            url = url.join(loc).map_err(|_| HexPrepareError::Failed)?;
            continue;
        }
        response = Some(resp);
        break;
    }
    let resp = response.ok_or(HexPrepareError::Failed)?;
    let expected = spec.bytes.saturating_sub(offset);
    if offset > 0 {
        let range_ok = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT
            && resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                == Some(format!("bytes {offset}-{}/{}", spec.bytes - 1, spec.bytes).as_str());
        if !range_ok {
            return Err(RunError::Prepare(HexPrepareError::PlanChanged));
        }
    } else if resp.status() != reqwest::StatusCode::OK {
        return Err(RunError::Prepare(HexPrepareError::Failed));
    }
    if let Some(len) = resp
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        && len != expected.to_string()
    {
        return Err(RunError::Prepare(HexPrepareError::Failed));
    }

    let mut file = {
        let mut opts = OpenOptions::new();
        opts.write(true);
        if offset > 0 {
            opts.append(true);
        } else {
            let _ = fs::remove_file(partial);
            opts.create_new(true);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(partial).map_err(|_| HexPrepareError::Failed)?
    };
    if file.metadata().map(|m| m.len()).unwrap_or(u64::MAX) != offset {
        return Err(RunError::Prepare(HexPrepareError::PlanChanged));
    }

    let mut resp = resp;
    let mut received = 0u64;
    let mut last_notified = 0u64;
    loop {
        let Some(next_chunk) =
            super::super::super::cancellable_or_shutdown(cancel, resp.chunk()).await
        else {
            return Err(RunError::Cancelled);
        };
        let Some(chunk) = next_chunk.map_err(|_| HexPrepareError::Failed)? else {
            break;
        };
        let chunk_len = chunk.len() as u64;
        if received.saturating_add(chunk_len) > expected {
            return Err(RunError::Prepare(HexPrepareError::Failed));
        }
        file.write_all(&chunk)
            .map_err(|_| HexPrepareError::Failed)?;
        received += chunk_len;
        if received.saturating_sub(last_notified) >= 256 * 1024 || received == expected {
            last_notified = received;
            let _ = events.try_send(HexPrepareEvent::Phase(HexPreparePhase::Downloading {
                downloaded_bytes: base_downloaded.saturating_add(received),
                total_bytes,
            }));
            wake();
        }
    }
    if is_cancelled(cancel) {
        return Err(RunError::Cancelled);
    }
    if received != expected {
        return Err(RunError::Prepare(HexPrepareError::Failed));
    }
    file.sync_all().map_err(|_| HexPrepareError::Failed)?;
    Ok(())
}
