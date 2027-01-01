use super::device_picker::Error;
use rune::file_dialog::FileHandle;
use std::path::Path;
use std::sync::Arc;

pub async fn read(file: FileHandle, limit: usize, max_file: usize) -> Result<Arc<[u8]>, Error> {
    tokio::task::spawn_blocking(move || read_bounded(&file, limit, max_file))
        .await
        .map_err(|_| Error::Unreadable)?
}

fn read_bounded(handle: &FileHandle, limit: usize, max_file: usize) -> Result<Arc<[u8]>, Error> {
    use std::io::Read;
    let limit = limit.min(max_file);
    let over = if limit == max_file {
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
    let file_name = path.file_name().and_then(|name| name.to_str());
    let raw_ext = file_name
        .and_then(|name| name.rsplit_once('.').map(|(_, extension)| extension))
        .unwrap_or_default();
    if raw_ext.len() <= 9 {
        let mut buf = [0u8; 9];
        for (dst, src) in buf.iter_mut().zip(raw_ext.bytes()) {
            *dst = src.to_ascii_lowercase();
        }
        let known = match &buf[..raw_ext.len()] {
            b"apng" => Some("image/apng"),
            b"png" => Some("image/png"),
            b"jpg" | b"jpeg" => Some("image/jpeg"),
            b"webp" => Some("image/webp"),
            b"gif" => Some("image/gif"),
            b"avif" => Some("image/avif"),
            b"svg" => Some("image/svg+xml"),
            b"mp3" => Some("audio/mpeg"),
            b"wav" => Some("audio/wav"),
            b"ogg" | b"oga" | b"opus" => Some("audio/ogg"),
            b"flac" => Some("audio/flac"),
            b"m4a" => Some("audio/mp4"),
            b"aac" => Some("audio/aac"),
            b"aif" | b"aiff" => Some("audio/aiff"),
            b"weba" => Some("audio/webm"),
            b"pdf" => Some("application/pdf"),
            b"json" => Some("application/json"),
            b"csv" => Some("text/csv"),
            b"md" => Some("text/markdown"),
            b"txt" | b"bashrc" | b"config" | b"env" | b"gitignore" | b"log" => Some("text/plain"),
            b"c" | b"h" => Some("text/x-c"),
            b"cpp" => Some("text/x-c++src"),
            b"cs" => Some("text/x-csharp"),
            b"css" => Some("text/css"),
            b"go" => Some("text/x-go"),
            b"hpp" => Some("text/x-c++hdr"),
            b"html" => Some("text/html"),
            b"java" => Some("text/x-java-source"),
            b"js" | b"jsx" | b"mjs" => Some("text/javascript"),
            b"py" => Some("text/x-python"),
            b"rs" => Some("text/x-rust"),
            b"sh" => Some("text/x-shellscript"),
            b"toml" => Some("text/toml"),
            b"ts" | b"tsx" => Some("text/typescript"),
            b"xml" => Some("application/xml"),
            b"yaml" | b"yml" => Some("application/yaml"),
            _ => None,
        };
        if let Some(mime) = known {
            return mime;
        }
    }
    file_name
        .and_then(codenomad_client::files::video_mime)
        .unwrap_or("application/octet-stream")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_recognizes_audio_and_video_extensions() {
        for (name, expected) in [
            ("track.mp3", "audio/mpeg"),
            ("VOICE.MP3", "audio/mpeg"),
            ("sample.wav", "audio/wav"),
            ("note.ogg", "audio/ogg"),
            ("note.oga", "audio/ogg"),
            ("voice.opus", "audio/ogg"),
            ("lossless.flac", "audio/flac"),
            ("memo.m4a", "audio/mp4"),
            ("stream.aac", "audio/aac"),
            ("clip.aif", "audio/aiff"),
            ("clip.aiff", "audio/aiff"),
            ("clip.weba", "audio/webm"),
            ("demo.mp4", "video/mp4"),
            ("DEMO.MP4", "video/mp4"),
            ("demo.m4v", "video/mp4"),
            ("screen.webm", "video/webm"),
            ("capture.mov", "video/quicktime"),
            ("clip.mpg", "video/mpeg"),
            ("clip.mpeg", "video/mpeg"),
            ("clip.avi", "video/x-msvideo"),
            ("clip.flv", "video/x-flv"),
            ("clip.wmv", "video/x-ms-wmv"),
            ("clip.3gp", "video/3gpp"),
            ("clip.3gpp", "video/3gpp"),
            ("clip.ogv", "video/ogg"),
            ("clip.mkv", "video/x-matroska"),
            ("unknown.bin", "application/octet-stream"),
        ] {
            assert_eq!(mime(Path::new(name)), expected, "{name}");
        }
    }
}
