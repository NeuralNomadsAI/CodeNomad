use crate::{
    backend::Backend,
    files::{MAX_FILE_BYTES, images},
    history::Result,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::sync::Arc;
mod deferred;
pub use deferred::DeferredPicture;
pub(super) const ROW_IMAGE_BYTES: usize = 256 * 1024;

pub(super) fn remaining_image_bytes(parts: &[super::Part], replacing: Option<&str>) -> usize {
    parts.iter().fold(ROW_IMAGE_BYTES, |left, part| match part {
        super::Part::Tool(tool) if Some(tool.id.as_str()) != replacing => tool
            .pictures
            .iter()
            .filter(|picture| picture.is_image())
            .fold(left, |left, picture| {
                left.saturating_sub(picture.source.retained_bytes())
            }),
        _ => left,
    })
}

pub(super) fn fit_images(tool: &mut Arc<super::Tool>, left: &mut usize) {
    for index in 0..tool.pictures.len() {
        let picture = &tool.pictures[index];
        if picture.is_image() {
            if let Some(remaining) = left.checked_sub(picture.source.retained_bytes()) {
                *left = remaining;
            } else {
                Arc::make_mut(tool).pictures[index].source = PictureSource::Unavailable;
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub name: Option<String>,
    pub mime: String,
    pub source: PictureSource,
}

impl Picture {
    pub fn is_image(&self) -> bool {
        is_image(&self.mime)
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum PictureSource {
    Inline(Arc<str>),
    Http(Arc<str>),
    Attachment(super::Reference),
    Deferred(DeferredPicture),
    Unavailable,
}

impl PictureSource {
    pub(super) fn inline(mime: &str, value: &str) -> Self {
        let prefix = value
            .get(..value.len().min(64))
            .and_then(|prefix| STANDARD.decode(prefix).ok());
        if inline_fits(value)
            && prefix
                .as_ref()
                .is_some_and(|bytes| raster_type(bytes, mime))
        {
            Self::Inline(value.into())
        } else {
            Self::Unavailable
        }
    }

    pub(super) fn uri(mime: &str, uri: &str) -> Self {
        if let Some((header, body)) = uri.split_once(',')
            && header
                .get(..5)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
        {
            let expected = format!("data:{mime};base64");
            if header.eq_ignore_ascii_case(&expected) {
                return if is_image(mime) {
                    Self::inline(mime, body)
                } else if inline_fits(body) {
                    Self::Inline(body.into())
                } else {
                    Self::Unavailable
                };
            }
            return Self::Unavailable;
        }
        if uri.len() > 8192 || uri.contains('\\') {
            return Self::Unavailable;
        }
        match crate::http::external_http_url(uri) {
            Some((url, _)) => Self::Http(url.into()),
            None => Self::Unavailable,
        }
    }

    pub(super) fn retained_bytes(&self) -> usize {
        match self {
            Self::Inline(value) | Self::Http(value) => value.len(),
            Self::Attachment(reference) => reference.message.len() + reference.sha256.len(),
            Self::Deferred(reference) => reference.path().len(),
            Self::Unavailable => 0,
        }
    }

    pub(super) fn fit(self, left: &mut usize) -> Self {
        if let Some(remaining) = left.checked_sub(self.retained_bytes()) {
            *left = remaining;
            self
        } else {
            Self::Unavailable
        }
    }

    pub async fn bytes(&self, backend: Option<&Backend>, mime: &str) -> Result<Arc<Vec<u8>>> {
        let bytes = match self {
            Self::Inline(encoded) => {
                if !inline_fits(encoded) {
                    return Err("oversized transcript image".into());
                }
                Arc::new(STANDARD.decode(encoded.as_bytes())?)
            }
            Self::Http(url) => {
                Arc::new(images::Images::new()?.read("", url, MAX_FILE_BYTES).await?)
            }
            Self::Attachment(reference) => {
                backend
                    .ok_or("attachment connection unavailable")?
                    .attachment_bytes(reference)
                    .await?
            }
            Self::Deferred(reference) => Arc::new(
                reference
                    .read(backend.ok_or("image connection unavailable")?, mime)
                    .await?,
            ),
            Self::Unavailable => return Err("transcript image source unavailable".into()),
        };
        if !passive_raster(&bytes, mime) {
            return Err("unsupported transcript image".into());
        }
        Ok(bytes)
    }

    pub async fn download(&self) -> Result<Arc<Vec<u8>>> {
        match self {
            Self::Inline(encoded) if inline_fits(encoded) => {
                Ok(Arc::new(STANDARD.decode(encoded.as_bytes())?))
            }
            Self::Http(url) => Ok(Arc::new(images::Images::new()?.download(url).await?)),
            _ => Err("tool file source unavailable".into()),
        }
    }
}

impl std::fmt::Debug for PictureSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Inline(_) => "InlineImage",
            Self::Http(_) => "HttpImage",
            Self::Attachment(_) => "AttachmentImage",
            Self::Deferred(_) => "DeferredImage",
            Self::Unavailable => "UnavailableImage",
        })
    }
}

fn inline_fits(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_FILE_BYTES.div_ceil(3) * 4
}

pub fn is_image(mime: &str) -> bool {
    mime.len() <= 128
        && mime
            .get(..6)
            .is_some_and(|value| value.eq_ignore_ascii_case("image/"))
}

fn passive_raster(bytes: &[u8], claimed: &str) -> bool {
    raster_type(bytes, claimed) && images::transcript_raster(bytes)
}

fn raster_type(bytes: &[u8], claimed: &str) -> bool {
    use imagesize::ImageType::*;
    let Ok(kind) = imagesize::image_type(bytes) else {
        return false;
    };
    let mime = match kind {
        Png => "image/png",
        Jpeg => "image/jpeg",
        Gif => "image/gif",
        Webp => "image/webp",
        Bmp => "image/bmp",
        Ico => "image/x-icon",
        Heif(imagesize::Compression::Av1) => "image/avif",
        _ => return false,
    };
    claimed.eq_ignore_ascii_case(mime)
        || (matches!(kind, Ico) && claimed.eq_ignore_ascii_case("image/vnd.microsoft.icon"))
}

const MAX_NON_IMAGE_TOOL_FILES: usize = 64;
const TOOL_FILE_SOURCE_BYTES: usize = 256 * 1024;

struct ToolFiles {
    count: usize,
    uri_bytes: usize,
}

impl Default for ToolFiles {
    fn default() -> Self {
        Self {
            count: 0,
            uri_bytes: TOOL_FILE_SOURCE_BYTES,
        }
    }
}

fn tool_file_item(
    item: &Value,
    message: &str,
    part: usize,
    index: usize,
    bytes: &mut usize,
    non_images: &mut ToolFiles,
    require_file_type: bool,
) -> Option<Picture> {
    if require_file_type && item["type"] != "file" {
        return None;
    }
    let uri = item["uri"].as_str().or_else(|| {
        if require_file_type {
            None
        } else {
            item["url"].as_str()
        }
    })?;
    let mime = item["mime"]
        .as_str()
        .map(str::trim)
        .filter(|mime| !mime.is_empty() && mime.len() <= 128)?;
    let source = if is_image(mime) {
        DeferredPicture::parse(uri, message, part, index)
            .map(PictureSource::Deferred)
            .unwrap_or_else(|| PictureSource::uri(mime, uri))
            .fit(bytes)
    } else {
        if non_images.count >= MAX_NON_IMAGE_TOOL_FILES {
            return None;
        }
        non_images.count += 1;
        if uri.len() <= non_images.uri_bytes {
            PictureSource::uri(mime, uri).fit(&mut non_images.uri_bytes)
        } else {
            PictureSource::Unavailable
        }
    };
    Some(Picture {
        name: item["name"]
            .as_str()
            .or_else(|| item["filename"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 512)
            .map(str::to_owned),
        mime: mime.into(),
        source,
    })
}

pub(super) fn tool_content_pictures(
    items: &[Value],
    message: &str,
    part: usize,
    bytes: &mut usize,
) -> Vec<Picture> {
    let mut non_images = ToolFiles::default();
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            tool_file_item(item, message, part, index, bytes, &mut non_images, true)
        })
        .collect()
}

pub(super) fn tool_pictures(
    state: &Value,
    message: &str,
    part: usize,
    bytes: &mut usize,
) -> Vec<Picture> {
    if state["status"] != "completed" {
        return Vec::new();
    }
    let mut pictures = state["content"]
        .as_array()
        .map(|items| tool_content_pictures(items, message, part, bytes))
        .unwrap_or_default();
    let has_images = pictures.iter().any(Picture::is_image);
    let has_files = pictures
        .iter()
        .any(|picture| !picture.is_image() && picture.source != PictureSource::Unavailable);
    if has_images && has_files {
        return pictures;
    }
    let mut non_images = ToolFiles::default();
    pictures.extend(
        state["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, item)| {
                let mime = item["mime"].as_str()?.trim();
                let image = is_image(mime);
                if (image && has_images) || (!image && has_files) {
                    return None;
                }
                tool_file_item(item, message, part, index, bytes, &mut non_images, false)
            }),
    );
    pictures
}

#[cfg(test)]
#[test]
fn media_requires_a_passive_signature_and_matching_mime() {
    use serde_json::json;
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg'></svg>";
    let png = b"\x89PNG\r\n\x1a\n";
    assert!(!passive_raster(svg, "image/png"));
    assert!(!passive_raster(png, "image/jpeg"));
    assert!(!passive_raster(b"<!doctype html>", "image/png"));
    let response = json!({"status":"completed","content":[
        {"type":"file","uri":"file:///private.png","mime":"image/png"},
        {"type":"file","uri":"https://user:secret@example.com/image.png","mime":"image/png"},
        {"type":"file","uri":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAgAAAAECAYAAACzzX7wAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAEklEQVQImWNQSFjwHx9moL0CAFNzQ+EMxFw9AAAAAElFTkSuQmCC","mime":"image/png"},
        {"type":"text","text":"visible log"}
    ]});
    let mut bytes = ROW_IMAGE_BYTES;
    let pictures = tool_pictures(&response, "message", 0, &mut bytes);
    assert_eq!(pictures.len(), 3);
    assert!(
        pictures[..2]
            .iter()
            .all(|p| p.source == PictureSource::Unavailable)
    );
    assert!(matches!(pictures[2].source, PictureSource::Inline(_)));
}

#[cfg(test)]
#[test]
fn all_fitting_tool_images_are_retained() {
    use serde_json::json;
    let items = (0..16).map(|index| json!({
        "type":"file","uri":format!("https://example.invalid/{index}.png"),"mime":"image/png"
    })).collect::<Vec<_>>();
    let pictures = tool_pictures(
        &json!({"status":"completed","content":items}),
        "message",
        0,
        &mut { ROW_IMAGE_BYTES },
    );
    assert_eq!(pictures.len(), 16);
    assert!(
        pictures
            .iter()
            .all(|pic| matches!(pic.source, PictureSource::Http(_)))
    );
}

#[cfg(test)]
#[test]
fn tool_pictures_decodes_screenshot_deferred_and_read_png_and_attachments() {
    use serde_json::json;
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAECAYAAACzzX7wAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAEklEQVQImWNQSFjwHx9moL0CAFNzQ+EMxFw9AAAAAElFTkSuQmCC";
    let digest = "a".repeat(64);
    let deferred_uri = format!("/api/workspaces/ws_5/session-media/ses_1/msg_1/2/1/{digest}");
    let screenshot = json!({
        "status": "completed",
        "content": [
            {"type": "text", "text": "Captured the connected CodeNomad build."},
            {"type": "file", "name": "C:\\Users\\Admin\\shot.png", "mime": "image/png", "uri": deferred_uri}
        ]
    });
    let mut bytes = ROW_IMAGE_BYTES;
    let pics = tool_pictures(&screenshot, "msg_1", 2, &mut bytes);
    assert_eq!(pics.len(), 1);
    assert_eq!(pics[0].name.as_deref(), Some("C:\\Users\\Admin\\shot.png"));
    assert_eq!(pics[0].mime, "image/png");
    assert!(matches!(pics[0].source, PictureSource::Deferred(_)));

    let read_png = json!({
        "status": "completed",
        "attachments": [
            {"filename": "assets/preview.png", "mime": "image/png", "url": format!("data:image/png;base64,{png}")}
        ]
    });
    let mut bytes = ROW_IMAGE_BYTES;
    let attach_pics = tool_pictures(&read_png, "msg_1", 0, &mut bytes);
    assert_eq!(attach_pics.len(), 1);
    assert_eq!(attach_pics[0].name.as_deref(), Some("assets/preview.png"));
    assert_eq!(attach_pics[0].mime, "image/png");
    assert!(matches!(attach_pics[0].source, PictureSource::Inline(_)));
}

#[cfg(test)]
#[test]
fn tool_pictures_retains_non_image_files_from_content_and_attachments() {
    use serde_json::json;
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAECAYAAACzzX7wAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAEklEQVQImWNQSFjwHx9moL0CAFNzQ+EMxFw9AAAAAElFTkSuQmCC";
    let mixed = json!({
        "status": "completed",
        "content": [
            {"type": "text", "text": "Generated files."},
            {"type": "file", "name": "report.pdf", "mime": "application/pdf", "uri": "file:///tmp/report.pdf"},
            {"type": "file", "name": "notes.txt", "mime": "text/plain", "uri": "https://example.invalid/notes.txt"},
            {"type": "file", "name": "shot.png", "mime": "image/png", "uri": format!("data:image/png;base64,{png}")}
        ]
    });
    let mut bytes = ROW_IMAGE_BYTES;
    let items = tool_pictures(&mixed, "msg_1", 0, &mut bytes);
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].name.as_deref(), Some("report.pdf"));
    assert_eq!(items[0].mime, "application/pdf");
    assert!(!items[0].is_image());
    assert_eq!(items[0].source, PictureSource::Unavailable);

    let mut non_image_budget = ROW_IMAGE_BYTES;
    let non_image_only = json!({
        "status": "completed",
        "content": [
            {"type": "file", "name": "notes.txt", "mime": "text/plain", "uri": "data:text/plain;base64,bm90ZXM="}
        ]
    });
    let non_img_items = tool_pictures(&non_image_only, "msg_1", 0, &mut non_image_budget);
    assert_eq!(non_img_items.len(), 1);
    assert_eq!(
        non_img_items[0].source,
        PictureSource::Inline("bm90ZXM=".into())
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert_eq!(
        rt.block_on(non_img_items[0].source.download())
            .unwrap()
            .as_slice(),
        b"notes"
    );
    assert_eq!(
        non_image_budget, ROW_IMAGE_BYTES,
        "non-image files must not consume the shared image media byte budget"
    );
    let mut split = non_image_only;
    split["attachments"] =
        json!([{"mime":"image/png","url":format!("data:image/png;base64,{png}")}]);
    let split_items = tool_pictures(&split, "msg_1", 0, &mut bytes);
    assert_eq!(split_items.len(), 2);
    assert!(matches!(split_items[1].source, PictureSource::Inline(_)));

    assert_eq!(items[1].name.as_deref(), Some("notes.txt"));
    assert_eq!(items[1].mime, "text/plain");
    assert!(!items[1].is_image());
    assert!(matches!(items[1].source, PictureSource::Http(_)));

    assert_eq!(items[2].name.as_deref(), Some("shot.png"));
    assert!(items[2].is_image());
    assert!(matches!(items[2].source, PictureSource::Inline(_)));

    let attach_only = json!({
        "status": "completed",
        "attachments": [
            {"filename": "audio.mp3", "mime": "audio/mpeg", "url": "file:///tmp/audio.mp3"}
        ]
    });
    let mut bytes = ROW_IMAGE_BYTES;
    let attached = tool_pictures(&attach_only, "msg_1", 0, &mut bytes);
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0].name.as_deref(), Some("audio.mp3"));
    assert_eq!(attached[0].mime, "audio/mpeg");
    assert!(!attached[0].is_image());
}
