//! A media read stays on the same connection and file revision across seeks.
use super::{FileError, classify_http_error, host_path};
use crate::{
    backend::{Backend, read_bytes_limited},
    history::Result,
};
use reqwest::{StatusCode, Url, header};

pub fn video_mime(path: &str) -> Option<&'static str> {
    Some(
        match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "mp4" | "m4v" => "video/mp4",
            "webm" => "video/webm",
            "mov" => "video/quicktime",
            "mpg" | "mpeg" => "video/mpeg",
            "avi" => "video/x-msvideo",
            "flv" => "video/x-flv",
            "wmv" => "video/x-ms-wmv",
            "3gp" | "3gpp" => "video/3gpp",
            "ogv" => "video/ogg",
            "mkv" => "video/x-matroska",
            _ => return None,
        },
    )
}

pub struct MediaFile {
    pub version: String,
    url: Url,
    #[cfg(not(target_arch = "wasm32"))]
    backend: Backend,
    pub length: u64,
    pub first: Vec<u8>,
}

// The native decoder asks for many small adjacent reads. The browser does its own read-ahead.
const BLOCK: usize = if cfg!(target_arch = "wasm32") {
    1
} else {
    512 * 1024
};

impl Backend {
    pub async fn open_media(&self, directory: &str, path: &str) -> Result<MediaFile> {
        let route = if host_path(directory, path) {
            "api/filesystem/files/media".to_owned()
        } else {
            self.file_scope(directory, path, false)?;
            format!("api/workspaces/{}/files/media", self.workspace)
        };
        let mut url = Url::parse(&format!("{}{route}", self.base))?;
        url.query_pairs_mut()
            .append_pair("path", path)
            .append_pair("directory", directory);
        let (version, size, first) = block(self, &url, 0).await?;
        url.query_pairs_mut().append_pair("version", &version);
        #[cfg(target_arch = "wasm32")]
        self.client.event_authority(&mut url);
        Ok(MediaFile {
            url,
            version,
            length: size,
            first,
            #[cfg(not(target_arch = "wasm32"))]
            backend: self.clone(),
        })
    }
}

impl MediaFile {
    #[cfg(target_arch = "wasm32")]
    pub fn playback_url(self) -> String {
        self.url.into()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn block_at(&self, offset: u64) -> Result<Vec<u8>> {
        let (version, size, bytes) = block(&self.backend, &self.url, offset).await?;
        if size != self.length || version != self.version {
            return Err(FileError::Conflict.into());
        }
        Ok(bytes)
    }
}

async fn block(backend: &Backend, url: &Url, start: u64) -> Result<(String, u64, Vec<u8>)> {
    let end = start.saturating_add(BLOCK as u64 - 1);
    let request = backend
        .client
        .get(url.clone())
        .header(header::RANGE, format!("bytes={start}-{end}"));
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(std::time::Duration::from_secs(30));
    let response = request.send().await.map_err(|_| FileError::Transport)?;
    if !response.status().is_success() {
        return Err(classify_http_error(response, false).await);
    }
    let invalid = FileError::UnexpectedResponse;
    let field = |key| {
        response
            .headers()
            .get(key)
            .and_then(|v| v.to_str().ok())
            .ok_or(invalid)
    };
    let range = field(header::CONTENT_RANGE)?;
    let size = range
        .rsplit_once('/')
        .and_then(|(_, n)| n.parse::<u64>().ok())
        .ok_or(invalid)?;
    if response.status() != StatusCode::PARTIAL_CONTENT
        || start >= size
        || range != format!("bytes {start}-{}/{size}", end.min(size - 1))
    {
        return Err(invalid.into());
    }
    let version = field(header::ETAG)?.to_owned();
    let expected = (size - start).min(BLOCK as u64) as usize;
    let bytes = read_bytes_limited(response, expected).await?;
    if bytes.len() != expected {
        return Err(invalid.into());
    }
    Ok((version, size, bytes))
}
