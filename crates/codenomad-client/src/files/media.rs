//! A media read stays on the same connection and file revision across seeks.
use super::{FileError, classify_http_error, host_path};
use crate::{
    backend::{Backend, read_bytes_limited},
    history::Result,
};
use reqwest::{StatusCode, Url, header};

pub fn video_mime(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1.as_bytes();
    if !(3..=4).contains(&ext.len()) {
        return None;
    }
    let mut lower = [0u8; 4];
    for (dst, &src) in lower.iter_mut().zip(ext) {
        *dst = src.to_ascii_lowercase();
    }
    Some(match &lower[..ext.len()] {
        b"mp4" | b"m4v" => "video/mp4",
        b"webm" => "video/webm",
        b"mov" => "video/quicktime",
        b"mpg" | b"mpeg" => "video/mpeg",
        b"avi" => "video/x-msvideo",
        b"flv" => "video/x-flv",
        b"wmv" => "video/x-ms-wmv",
        b"3gp" | b"3gpp" => "video/3gpp",
        b"ogv" => "video/ogg",
        b"mkv" => "video/x-matroska",
        _ => return None,
    })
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
    fn file_stream_url(&self, directory: &str, path: &str) -> Result<Url> {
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
        Ok(url)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn file_download_url(&self, directory: &str, path: &str) -> Result<Url> {
        let mut url = self.file_stream_url(directory, path)?;
        self.client.event_authority(&mut url);
        Ok(url)
    }

    /// `None` keeps the player and its position after an unrelated filesystem change.
    pub async fn open_media(
        &self,
        directory: &str,
        path: &str,
        current: Option<&str>,
    ) -> Result<Option<MediaFile>> {
        let mut url = self.file_stream_url(directory, path)?;
        let Some((version, size, first)) = block(self, &url, 0, current).await? else {
            return Ok(None);
        };
        url.query_pairs_mut().append_pair("version", &version);
        #[cfg(target_arch = "wasm32")]
        self.client.event_authority(&mut url);
        Ok(Some(MediaFile {
            url,
            version,
            length: size,
            first,
            #[cfg(not(target_arch = "wasm32"))]
            backend: self.clone(),
        }))
    }
}

impl MediaFile {
    #[cfg(target_arch = "wasm32")]
    pub fn playback_url(self) -> String {
        self.url.into()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub async fn block_at(&self, offset: u64) -> Result<Vec<u8>> {
        let (version, size, bytes) = block(&self.backend, &self.url, offset, None)
            .await?
            .ok_or(FileError::UnexpectedResponse)?;
        if size != self.length || version != self.version {
            return Err(FileError::Conflict.into());
        }
        Ok(bytes)
    }
}

async fn block(
    backend: &Backend,
    url: &Url,
    start: u64,
    current: Option<&str>,
) -> Result<Option<(String, u64, Vec<u8>)>> {
    let end = start.saturating_add(BLOCK as u64 - 1);
    let mut request = backend
        .client
        .get(url.clone())
        .header(header::RANGE, format!("bytes={start}-{end}"));
    if let Some(tag) = current {
        request = request.header(header::IF_NONE_MATCH, tag);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(std::time::Duration::from_secs(30));
    let response = request.send().await.map_err(|_| FileError::Transport)?;
    if current.is_some() && response.status() == StatusCode::NOT_MODIFIED {
        return Ok(None);
    }
    // CodeNomad answers 501 when this server has no media route.
    if response.status() == StatusCode::NOT_IMPLEMENTED {
        return Err(FileError::Unavailable.into());
    }
    // Native file copies also use this reader. The empty range has no first
    // byte and no ETag; a browser player still requires a versioned URL.
    #[cfg(not(target_arch = "wasm32"))]
    if start == 0
        && response.status() == StatusCode::RANGE_NOT_SATISFIABLE
        && response
            .headers()
            .get(header::CONTENT_RANGE)
            .is_some_and(|v| v == "bytes */0")
    {
        return Ok(Some((String::new(), 0, Vec::new())));
    }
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
    Ok(Some((version, size, bytes)))
}

#[cfg(test)]
mod tests {
    use super::video_mime;

    #[test]
    fn video_mime_matches_known_extensions_without_allocating() {
        for (path, mime) in [
            ("clip.MP4", "video/mp4"),
            ("clip.m4V", "video/mp4"),
            ("clip.WeBm", "video/webm"),
            ("clip.MOV", "video/quicktime"),
            ("clip.Mpg", "video/mpeg"),
            ("clip.MPEG", "video/mpeg"),
            ("clip.aVi", "video/x-msvideo"),
            ("clip.FlV", "video/x-flv"),
            ("clip.WMV", "video/x-ms-wmv"),
            ("clip.3GP", "video/3gpp"),
            ("clip.3gPP", "video/3gpp"),
            ("clip.oGv", "video/ogg"),
            ("clip.mKv", "video/x-matroska"),
        ] {
            assert_eq!(video_mime(path), Some(mime), "{path}");
        }
        for unknown in ["noext", "a.mp", "a.mp44", "a.png", "a.ééé", "a."] {
            assert_eq!(video_mime(unknown), None, "{unknown}");
        }
    }
}
