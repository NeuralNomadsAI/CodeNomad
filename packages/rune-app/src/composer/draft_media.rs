use super::draft::{Attachment, Draft};
use rune::edit::TextEdit;
use std::{
    hash::{Hash, Hasher},
    ops::Range,
    sync::{Arc, Weak},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Audio,
    Video,
}

impl MediaKind {
    fn marker_labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Image => ("Image", "image"),
            Self::Audio => ("Audio", "audio"),
            Self::Video => ("Video", "video"),
        }
    }

    fn search_keyword(self) -> &'static str {
        self.marker_labels().1
    }
}

pub(in crate::composer) fn media_kind(mime: &str) -> Option<MediaKind> {
    let essence = mime.split(';').next().unwrap_or("").trim();
    let (kind, subtype) = essence.split_once('/')?;
    if subtype.trim().is_empty() {
        return None;
    }
    if kind.eq_ignore_ascii_case("image") {
        Some(MediaKind::Image)
    } else if kind.eq_ignore_ascii_case("audio") {
        Some(MediaKind::Audio)
    } else if kind.eq_ignore_ascii_case("video") {
        Some(MediaKind::Video)
    } else {
        None
    }
}

pub(in crate::composer) fn as_media(
    part: &Attachment,
) -> Option<(&str, &str, MediaKind, &Arc<[u8]>, Option<&str>)> {
    let Attachment::Device {
        name,
        mime,
        bytes,
        token,
    } = part
    else {
        return None;
    };
    if bytes.is_empty() {
        return None;
    }
    let kind = media_kind(mime)?;
    Some((name, mime, kind, bytes, token.as_deref()))
}

pub(in crate::composer) fn is_canonical_media_token(token: &str, kind: MediaKind) -> bool {
    let (display, _) = kind.marker_labels();
    let Some(number) = token
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .and_then(|rest| rest.strip_prefix(display))
        .and_then(|rest| rest.strip_prefix(" #"))
    else {
        return false;
    };
    !number.is_empty()
        && !number.starts_with('0')
        && number.bytes().all(|byte| byte.is_ascii_digit())
        && number.parse::<u64>().is_ok_and(|id| id > 0)
}

pub(in crate::composer) fn canonical_unique_token<'a>(
    attachments: &[Attachment],
    token: Option<&'a str>,
    kind: MediaKind,
) -> Option<&'a str> {
    let token = token.filter(|token| is_canonical_media_token(token, kind))?;
    let owners = attachments
        .iter()
        .filter(|part| {
            matches!(
                part,
                Attachment::Device { token: Some(other), .. } if other == token
            )
        })
        .count();
    (owners == 1).then_some(token)
}

pub(in crate::composer) fn media_marker(
    text: &str,
    attachments: &[Attachment],
    kind: MediaKind,
) -> String {
    let (display, scan) = kind.marker_labels();
    let tokens = attachments.iter().filter_map(|part| match part {
        Attachment::Device { token, .. } => token.as_deref(),
        _ => None,
    });
    let used = std::iter::once(text)
        .chain(tokens)
        .flat_map(|value| super::long_paste::numbered_tokens(value, scan))
        .map(|(_, id)| id);
    format!("[{display} #{}]", super::long_paste::next_id(used, 0))
}

#[derive(Clone, Debug)]
pub struct DraftMedia {
    pub(in crate::composer) name: String,
    pub(in crate::composer) mime: String,
    pub(in crate::composer) kind: MediaKind,
    pub(in crate::composer) token: Option<String>,
    pub(in crate::composer) ordinal: usize,
    bytes_len: usize,
    raw_token: Option<String>,
    bytes_weak: Weak<[u8]>,
    occurrence: usize,
    search_desc: String,
}

impl PartialEq for DraftMedia {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.bytes_weak, &other.bytes_weak)
            && self.occurrence == other.occurrence
            && self.name == other.name
            && self.mime == other.mime
            && self.kind == other.kind
            && self.bytes_len == other.bytes_len
            && self.token == other.token
            && self.raw_token == other.raw_token
            && self.ordinal == other.ordinal
    }
}

impl Eq for DraftMedia {}

impl DraftMedia {
    pub(in crate::composer) fn bytes_ptr(&self) -> usize {
        self.bytes_weak.as_ptr() as *const u8 as usize
    }

    pub(in crate::composer) fn occurrence(&self) -> usize {
        self.occurrence
    }

    pub(in crate::composer) fn raw_token(&self) -> Option<&str> {
        self.raw_token.as_deref()
    }

    pub(in crate::composer) fn search_description(&self) -> &str {
        &self.search_desc
    }

    fn mime_essence(&self) -> &str {
        self.mime.split(';').next().unwrap_or(&self.mime).trim()
    }

    pub(in crate::composer) fn primary_label(&self) -> &str {
        if !self.name.trim().is_empty() {
            &self.name
        } else if let Some(token) = &self.token {
            token
        } else {
            self.mime_essence()
        }
    }

    pub(in crate::composer) fn accessible_label(&self) -> String {
        let primary = self.primary_label();
        let mime = self.mime_essence();
        if let Some(token) = &self.token {
            if token == primary {
                if mime.is_empty() || mime == primary {
                    primary.to_owned()
                } else {
                    format!("{primary} ({mime})")
                }
            } else {
                format!("{primary} ({token})")
            }
        } else if self.ordinal > 0 {
            format!("{primary} (#{})", self.ordinal)
        } else if !mime.is_empty() && mime != primary {
            format!("{primary} ({mime})")
        } else {
            primary.to_owned()
        }
    }

    pub(in crate::composer) fn display_row(&self) -> (String, Option<String>, String) {
        let primary = self.primary_label().to_owned();
        let mime = self.mime_essence();
        let detail = (!mime.is_empty() && mime != primary).then_some(mime);
        let secondary = match (&self.token, detail) {
            (Some(token), Some(detail)) if token != &primary => Some(format!("{token} · {detail}")),
            (Some(token), None) if token != &primary => Some(token.clone()),
            (None, Some(detail)) if self.ordinal > 0 => {
                Some(format!("#{} · {detail}", self.ordinal))
            }
            (None, None) if self.ordinal > 0 => Some(format!("#{}", self.ordinal)),
            (_, detail) => detail.map(str::to_owned),
        };
        let accessible = self.accessible_label();
        (primary, secondary, accessible)
    }

    pub(in crate::composer) fn find_in_draft(&self, attachments: &[Attachment]) -> Option<usize> {
        if self.bytes_weak.strong_count() == 0 {
            return None;
        }
        let target_ptr = self.bytes_ptr();
        let mut seen = 0usize;
        for (index, part) in attachments.iter().enumerate() {
            if let Some((name, mime, kind, bytes, token)) = as_media(part)
                && kind == self.kind
                && Arc::as_ptr(bytes) as *const u8 as usize == target_ptr
                && bytes.len() == self.bytes_len
                && name == self.name
                && mime == self.mime
                && token == self.raw_token.as_deref()
            {
                if seen == self.occurrence {
                    return Some(index);
                }
                seen += 1;
            }
        }
        None
    }

    pub(in crate::composer) fn select(
        &self,
        edit: &mut TextEdit,
        draft: &mut Draft,
        range: Range<usize>,
    ) -> bool {
        if edit.text.get(range.clone()).is_none() {
            return false;
        }
        let Some(index) = self.find_in_draft(&draft.attachments) else {
            return false;
        };
        let existing = as_media(&draft.attachments[index]).and_then(|(_, _, kind, _, token)| {
            canonical_unique_token(&draft.attachments, token, kind).map(str::to_owned)
        });
        let marker =
            existing.unwrap_or_else(|| media_marker(&edit.text, &draft.attachments, self.kind));
        if let Attachment::Device { token, .. } = &mut draft.attachments[index] {
            *token = Some(marker.clone());
        }
        edit.set_selection(range.start, range.end);
        super::long_paste::insert_marker(edit, &format!("{marker} "));
        true
    }
}

fn same_name(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

pub(in crate::composer) fn fingerprint(attachments: &[Attachment]) -> (usize, u64) {
    let mut count = 0usize;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for part in attachments {
        if let Some((name, mime, kind, bytes, token)) = as_media(part) {
            count += 1;
            (Arc::as_ptr(bytes) as *const u8 as usize).hash(&mut hasher);
            bytes.len().hash(&mut hasher);
            name.hash(&mut hasher);
            mime.hash(&mut hasher);
            token.hash(&mut hasher);
            canonical_unique_token(attachments, token, kind)
                .is_some()
                .hash(&mut hasher);
        }
    }
    if count == 0 {
        (0, 0)
    } else {
        (count, hasher.finish())
    }
}

pub(in crate::composer) fn collect(attachments: &[Attachment]) -> Vec<DraftMedia> {
    let mut out: Vec<DraftMedia> = Vec::new();
    for part in attachments {
        let Some((name, mime, kind, bytes, raw_token)) = as_media(part) else {
            continue;
        };
        let has_duplicate_name = attachments
            .iter()
            .filter_map(as_media)
            .filter(|(other, ..)| same_name(other, name))
            .count()
            > 1;
        let ordinal = if has_duplicate_name {
            out.iter()
                .filter(|prev| same_name(&prev.name, name))
                .count()
                + 1
        } else {
            0
        };
        let ptr = Arc::as_ptr(bytes) as *const u8 as usize;
        let occurrence = out
            .iter()
            .filter(|prev| {
                prev.bytes_ptr() == ptr
                    && prev.name == name
                    && prev.mime == mime
                    && prev.raw_token.as_deref() == raw_token
            })
            .count();
        let token = canonical_unique_token(attachments, raw_token, kind).map(str::to_owned);
        let search_desc = match token.as_deref() {
            Some(tok) => format!("{tok} {} {mime}", kind.search_keyword()),
            None if ordinal > 0 => format!("#{ordinal} {} {mime}", kind.search_keyword()),
            None => format!("{} {mime}", kind.search_keyword()),
        };
        out.push(DraftMedia {
            name: name.to_owned(),
            mime: mime.to_owned(),
            kind,
            bytes_len: bytes.len(),
            token,
            ordinal,
            raw_token: raw_token.map(str::to_owned),
            bytes_weak: Arc::downgrade(bytes),
            occurrence,
            search_desc,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_only_image_audio_video_mimes() {
        assert_eq!(media_kind("image/png"), Some(MediaKind::Image));
        assert_eq!(
            media_kind("IMAGE/WEBP; charset=binary"),
            Some(MediaKind::Image)
        );
        assert_eq!(media_kind("audio/mpeg"), Some(MediaKind::Audio));
        assert_eq!(media_kind("video/mp4"), Some(MediaKind::Video));
        for excluded in [
            "text/plain",
            "text/plain; charset=utf-8",
            "application/pdf",
            "application/octet-stream",
            "image/",
            "audio/",
            "video/",
            "",
        ] {
            assert_eq!(media_kind(excluded), None, "{excluded}");
        }
    }

    #[test]
    fn validates_canonical_media_tokens_strictly() {
        assert!(is_canonical_media_token("[Image #1]", MediaKind::Image));
        assert!(is_canonical_media_token("[Audio #12]", MediaKind::Audio));
        assert!(is_canonical_media_token("[Video #3]", MediaKind::Video));
        for rejected in [
            "[Image #0]",
            "[Image #01]",
            "[Image #]",
            "[image #1]",
            "[Audio #1]",
            "hello",
            "@file.png",
            "[Image #1] extra",
        ] {
            assert!(
                !is_canonical_media_token(rejected, MediaKind::Image),
                "{rejected}"
            );
        }
    }

    #[test]
    fn allocates_non_colliding_markers_for_image_audio_and_video() {
        let existing = vec![Attachment::Device {
            name: "a.png".into(),
            mime: "image/png".into(),
            bytes: Arc::from(&b"png"[..]),
            token: Some("[Image #1]".into()),
        }];
        assert_eq!(
            media_marker("See [Image #2] here", &existing, MediaKind::Image),
            "[Image #3]"
        );
        assert_eq!(
            media_marker("See [Audio #1]", &existing, MediaKind::Audio),
            "[Audio #2]"
        );
        assert_eq!(media_marker("", &existing, MediaKind::Video), "[Video #1]");
    }
}
