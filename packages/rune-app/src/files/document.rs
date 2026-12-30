#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Source,
    Markdown,
    Mermaid,
    Html,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content<'a> {
    Image(&'static str),
    Text { text: &'a str, format: Format },
    Binary,
}

fn extension(path: &str) -> &str {
    path.rsplit_once('.').map_or("", |(_, ext)| ext)
}

fn image_mime(ext: &str) -> Option<&'static str> {
    if ext.eq_ignore_ascii_case("png") {
        Some("image/png")
    } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
        Some("image/jpeg")
    } else if ext.eq_ignore_ascii_case("webp") {
        Some("image/webp")
    } else if ext.eq_ignore_ascii_case("gif") {
        Some("image/gif")
    } else if ext.eq_ignore_ascii_case("svg") {
        Some("image/svg+xml")
    } else if ext.eq_ignore_ascii_case("ico") {
        Some("image/x-icon")
    } else if ext.eq_ignore_ascii_case("bmp") {
        Some("image/bmp")
    } else if ext.eq_ignore_ascii_case("avif") {
        Some("image/avif")
    } else {
        None
    }
}

pub fn content<'a>(path: &str, bytes: &'a [u8]) -> Content<'a> {
    if let Some(mime) = image_mime(extension(path)) {
        return Content::Image(mime);
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Content::Binary;
    };
    if text.contains('\0') {
        return Content::Binary;
    }
    Content::Text {
        text: text.strip_prefix('\u{feff}').unwrap_or(text),
        format: text_format(path),
    }
}

pub fn text_format(path: &str) -> Format {
    let ext = extension(path);
    if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") {
        Format::Markdown
    } else if ext.eq_ignore_ascii_case("mmd") {
        Format::Mermaid
    } else if ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm") {
        Format::Html
    } else {
        Format::Source
    }
}

pub(crate) mod folding;
mod source_text;
#[cfg(test)]
pub(crate) fn is_unavailable_avif_codec(path: &str, err: Option<&impl std::fmt::Display>) -> bool {
    if !path.ends_with(".avif") {
        return false;
    }
    let Some(err) = err else {
        return false;
    };
    err.to_string().starts_with("AVIF codec unavailable:")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_text_decoding_matches_browser_bom_and_binary_boundaries() {
        for (bytes, text) in [
            (b"".as_slice(), ""),
            ("été 🦀\r\n日本語".as_bytes(), "été 🦀\r\n日本語"),
            ("\u{feff}text".as_bytes(), "text"),
            ("\u{feff}\u{feff}".as_bytes(), "\u{feff}"),
        ] {
            assert_eq!(
                content("source.rs", bytes),
                Content::Text {
                    text,
                    format: Format::Source
                }
            );
        }
        for bytes in [
            b"a\0b".as_slice(),
            b"\xff",
            b"\xc0\xaf",
            b"\xed\xa0\x80",
            b"\xf0\x9f\xa6",
        ] {
            assert_eq!(content("README.md", bytes), Content::Binary);
        }
    }

    #[test]
    fn source_extension_selects_images_and_rendered_text_without_sniffing() {
        for (extension, mime) in [
            ("PNG", "image/png"),
            ("jpg", "image/jpeg"),
            ("jpeg", "image/jpeg"),
            ("webp", "image/webp"),
            ("gif", "image/gif"),
            ("svg", "image/svg+xml"),
            ("ico", "image/x-icon"),
            ("bmp", "image/bmp"),
            ("avif", "image/avif"),
        ] {
            assert_eq!(
                content(&format!("nested/image.{extension}"), b"\xff\0"),
                Content::Image(mime)
            );
        }
        for (path, format) in [
            ("README.MD", Format::Markdown),
            ("readme.markdown", Format::Markdown),
            ("diagram.MMD", Format::Mermaid),
            ("page.html", Format::Html),
            ("PAGE.HTM", Format::Html),
            ("folder.html/file", Format::Source),
            ("folder.md/file", Format::Source),
            ("empty.", Format::Source),
            ("md", Format::Source),
            ("mmd", Format::Source),
            ("html", Format::Source),
        ] {
            assert_eq!(content(path, b""), Content::Text { text: "", format });
        }
        assert_eq!(content("corrupt.html", b"<h1>\0</h1>"), Content::Binary);
    }
}

pub mod editor;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod recovery;
pub mod store;
