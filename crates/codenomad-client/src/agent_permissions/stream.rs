use super::{
    PermissionList, STREAM_MAX_BYTES,
    envelope::{DetailEnvelope, PermissionsSeed},
    review_projection::REVIEW_V2_HEADER,
    row::RowOutcome,
};
use crate::{agent_api::Permission, history::Result};
use futures_lite::StreamExt;
use reqwest::Response;
use serde::de::DeserializeSeed;

fn has_review_v2_header(response: &Response) -> bool {
    let mut values = response
        .headers()
        .get_all("x-codenomad-permission-review")
        .into_iter();
    values.next().is_some_and(|value| value == REVIEW_V2_HEADER) && values.next().is_none()
}

#[cfg(not(target_arch = "wasm32"))]
const INLINE_BYTES: usize = 256 * 1024;
// Buffered wire ceiling on wasm32 where bytes_stream cannot drive synchronous from_reader.
#[cfg(target_arch = "wasm32")]
const WASM_MAX_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn parse_slice(bytes: &[u8], session: &str) -> Result<PermissionList> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let out = PermissionsSeed {
        session: Some(session),
    }
    .deserialize(&mut de)?;
    de.end()?;
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_reader<R: std::io::Read>(reader: R, session: &str) -> Result<PermissionList> {
    let mut de =
        serde_json::Deserializer::from_reader(std::io::BufReader::with_capacity(16 * 1024, reader));
    let out = PermissionsSeed {
        session: Some(session),
    }
    .deserialize(&mut de)?;
    de.end()?;
    Ok(out)
}

pub(crate) async fn read_permissions(response: Response, session: &str) -> Result<PermissionList> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        super::read_permissions_with_limits(response, session, INLINE_BYTES, STREAM_MAX_BYTES).await
    }
    #[cfg(target_arch = "wasm32")]
    {
        read_permissions_buffered(response, session, WASM_MAX_BYTES).await
    }
}

#[cfg(target_arch = "wasm32")]
async fn read_permissions_buffered(
    response: Response,
    session: &str,
    max_bytes: usize,
) -> Result<PermissionList> {
    let review_v2 = has_review_v2_header(&response);
    let mut list = parse_slice(&read_body(response, max_bytes).await?, session)?;
    for row in &mut list.rows {
        row.review_v2 = review_v2;
    }
    Ok(list)
}

async fn read_body(response: Response, max_bytes: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        if chunk.len() > max_bytes.saturating_sub(bytes.len()) {
            return Err("oversized response".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(crate) async fn read_detail(response: Response, session: &str, id: &str) -> Result<Permission> {
    let review_v2 = has_review_v2_header(&response);
    // A selected patch may exceed the legacy Web queue budget, but Web holds one source only.
    let limit = if cfg!(target_arch = "wasm32") {
        24 * 1024 * 1024
    } else {
        STREAM_MAX_BYTES
    };
    let bytes = read_body(response, limit).await?;
    let mut de = serde_json::Deserializer::from_slice(&bytes);
    let row = DetailEnvelope { session }.deserialize(&mut de)?;
    de.end()?;
    match row {
        RowOutcome::Entry(mut row) if row.id == id => {
            row.review_v2 = review_v2;
            Ok(*row)
        }
        _ => Err("unexpected permission detail".into()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn read_permissions_with_limits(
    response: Response,
    session: &str,
    inline_limit: usize,
    max_bytes: usize,
) -> Result<PermissionList> {
    let review_v2 = has_review_v2_header(&response);
    let mut buf = Vec::new();
    let mut chunks = response.bytes_stream();
    let overflow = loop {
        match chunks.next().await {
            None => {
                let mut list = parse_slice(&buf, session)?;
                for row in &mut list.rows {
                    row.review_v2 = review_v2;
                }
                return Ok(list);
            }
            Some(Err(error)) => return Err(error.into()),
            Some(Ok(chunk)) => {
                if chunk.len() > max_bytes.saturating_sub(buf.len()) {
                    return Err("oversized response".into());
                }
                if chunk.len() <= inline_limit.saturating_sub(buf.len()) {
                    buf.extend_from_slice(&chunk);
                } else {
                    break chunk;
                }
            }
        }
    };

    let mut total = buf.len() + overflow.len();
    let (tx, rx) = async_channel::bounded::<Vec<u8>>(4);
    let session_owned = session.to_owned();
    let reader = ChannelReader {
        head: buf,
        head_pos: 0,
        rx,
    };
    let parse_task = tokio::task::spawn_blocking(move || parse_reader(reader, &session_owned));

    let mut stream_err: Option<Box<dyn std::error::Error + Send + Sync>> = None;
    if tx.send(overflow.to_vec()).await.is_ok() {
        while let Some(next) = chunks.next().await {
            if tx.is_closed() {
                break;
            }
            match next {
                Err(error) => {
                    stream_err = Some(error.into());
                    break;
                }
                Ok(chunk) => {
                    if chunk.len() > max_bytes.saturating_sub(total) {
                        stream_err = Some("oversized response".into());
                        break;
                    }
                    total += chunk.len();
                    if tx.send(chunk.to_vec()).await.is_err() {
                        break;
                    }
                }
            }
        }
    }
    drop(tx);
    let parsed = parse_task.await;
    if let Some(error) = stream_err {
        return Err(error);
    }
    let mut list = parsed.map_err(|_| "permission parser cancelled")??;
    for row in &mut list.rows {
        row.review_v2 = review_v2;
    }
    Ok(list)
}

#[cfg(not(target_arch = "wasm32"))]
struct ChannelReader {
    head: Vec<u8>,
    head_pos: usize,
    rx: async_channel::Receiver<Vec<u8>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl std::io::Read for ChannelReader {
    fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
        if dst.is_empty() {
            return Ok(0);
        }
        while self.head_pos >= self.head.len() {
            match self.rx.recv_blocking() {
                Ok(chunk) => {
                    self.head = chunk;
                    self.head_pos = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let avail = &self.head[self.head_pos..];
        let n = avail.len().min(dst.len());
        dst[..n].copy_from_slice(&avail[..n]);
        self.head_pos += n;
        if self.head_pos >= self.head.len() {
            self.head = Vec::new();
            self.head_pos = 0;
        }
        Ok(n)
    }
}
