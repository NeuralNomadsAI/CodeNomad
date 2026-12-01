use crate::composer::device::Error;
use rune::file_dialog::FileHandle;
use std::path::Path;
use std::sync::Arc;

pub async fn read(file: FileHandle, limit: usize) -> Result<Arc<[u8]>, Error> {
    tokio::task::spawn_blocking(move || read_bounded(&file, limit))
        .await
        .map_err(|_| Error::Unreadable)?
}

fn read_bounded(handle: &FileHandle, limit: usize) -> Result<Arc<[u8]>, Error> {
    use std::io::Read;
    let limit = limit.min(crate::composer::draft::MAX_FILE);
    let over = if limit == crate::composer::draft::MAX_FILE {
        Error::TooLarge
    } else {
        Error::Limit
    };
    let mut file: Box<dyn Read + Send> = if let Some(path) = handle.path() {
        let check = |metadata: std::fs::Metadata| {
            if !metadata.is_file() {
                Err(Error::Unreadable)
            } else if metadata.len() > limit as u64 {
                Err(over)
            } else {
                Ok(())
            }
        };
        check(std::fs::metadata(path).map_err(|_| Error::Unreadable)?)?;
        let file = std::fs::File::open(path).map_err(|_| Error::Unreadable)?;
        check(file.metadata().map_err(|_| Error::Unreadable)?)?;
        Box::new(file)
    } else {
        handle.reader().map_err(|_| Error::Unreadable)?
    };
    let mut bytes = Vec::new();
    let mut block = [0u8; 16 * 1024];
    loop {
        let remaining = limit - bytes.len();
        let count = match file.read(&mut block[..(remaining + 1).min(16 * 1024)]) {
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Error::Unreadable),
        };
        if count > remaining {
            return Err(over);
        }
        if count == 0 {
            break;
        }
        let needed = bytes.len() + count;
        if needed > bytes.capacity() {
            bytes.reserve_exact(needed.max(bytes.capacity() * 2).min(limit) - bytes.len());
        }
        bytes.extend_from_slice(&block[..count]);
    }
    Ok(bytes.into())
}

pub fn mime(path: &Path) -> &'static str {
    let extension = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.rsplit_once('.').map(|(_, extension)| extension))
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "apng" => "image/apng",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "csv" => "text/csv",
        "md" => "text/markdown",
        "txt" | "bashrc" | "config" | "env" | "gitignore" | "log" => "text/plain",
        "c" | "h" => "text/x-c",
        "cpp" => "text/x-c++src",
        "cs" => "text/x-csharp",
        "css" => "text/css",
        "go" => "text/x-go",
        "hpp" => "text/x-c++hdr",
        "html" => "text/html",
        "java" => "text/x-java-source",
        "js" | "jsx" | "mjs" => "text/javascript",
        "py" => "text/x-python",
        "rs" => "text/x-rust",
        "sh" => "text/x-shellscript",
        "toml" => "text/toml",
        "ts" | "tsx" => "text/typescript",
        "xml" => "application/xml",
        "yaml" | "yml" => "application/yaml",
        _ => "application/octet-stream",
    }
}
