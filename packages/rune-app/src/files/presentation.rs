use super::{
    document::{Content, Format, content},
    reader::Reader,
};
use rune_theme_codenomad::primitives::ScrollBookmark;
use std::collections::BTreeSet;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TransferSelection {
    EditorFocus,
    Source {
        fold_generation: u64,
        anchor: usize,
        focus: usize,
    },
    /// Each end: a text's path below the viewport, and a byte in it.
    Rendered {
        anchor: (String, usize),
        focus: (String, usize),
    },
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WindowTransfer {
    pub(super) scope: u64,
    pub(super) revision: u64,
    pub(super) source: bool,
    pub(super) selection: TransferSelection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Binary,
    Image,
    Video,
    Text(Format),
}

pub struct Presentation {
    pub source: bool,
    pub rendered_scroll: ScrollBookmark,
    pub unwrapped_blocks: BTreeSet<(usize, usize)>,
    pub details: rune_theme_codenomad::document_reader::DetailsState,
    code_revision: u64,
    pub image: Option<rune::Image>,
    pub image_zoom: Box<rune_theme_codenomad::attachment::StageZoom>,
    pub kind: Option<Kind>,
    pub search: super::search::FileSearch,
    pub copied_until: Option<f64>,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(super) transfer: Option<WindowTransfer>,
    cache: rune::ImageCache,
    receipt: u64,
    pub(crate) ready: bool,
}
impl Presentation {
    pub fn new(wake: rune::Waker) -> Self {
        Self {
            source: false,
            rendered_scroll: ScrollBookmark::default(),
            unwrapped_blocks: BTreeSet::new(),
            details: Default::default(),
            code_revision: 0,
            image: None,
            image_zoom: Box::default(),
            kind: None,
            search: Default::default(),
            copied_until: None,
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            transfer: None,
            cache: rune::ImageCache::new(wake),
            receipt: 0,
            ready: false,
        }
    }
    pub fn reset(&mut self) {
        self.source = false;
        self.rendered_scroll = ScrollBookmark::default();
        self.rendered_scroll.retain_for_remount();
        self.unwrapped_blocks.clear();
        self.details = Default::default();
        self.code_revision = 0;
        if self.image.take().is_some() {
            *self.image_zoom = Default::default();
        }
        self.kind = None;
        self.search.reset();
        self.copied_until = None;
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        {
            self.transfer = None;
        }
        self.receipt = 0;
        self.ready = false;
    }
    pub fn is_copied(&self, now: f64) -> bool {
        self.copied_until.is_some_and(|until| now < until)
    }
    pub(crate) fn retained_bytes(&self) -> usize {
        self.image
            .as_ref()
            .and_then(rune_theme_codenomad::attachment::decoded_size)
            .map_or(0, |[w, h]| {
                (w as usize).saturating_mul(h as usize).saturating_mul(4)
            })
    }
    pub(crate) fn evict_image(&mut self, wake: rune::Waker) -> usize {
        let before = self.retained_bytes();
        if before == 0 && self.image.is_none() {
            return 0;
        }
        self.image = None;
        *self.image_zoom = Default::default();
        self.receipt = 0;
        self.ready = false;
        self.cache = rune::ImageCache::new(wake);
        before
    }
    pub fn sync(&mut self, reader: &Reader, revision: u64) -> bool {
        if reader.target().is_none() {
            let changed = self.kind.is_some();
            self.reset();
            return changed;
        }
        if self.code_revision != revision {
            self.code_revision = revision;
            self.unwrapped_blocks.clear();
            self.details = Default::default();
        }
        let (receipt, success) = reader.receipt();
        let ready = self.image.as_ref().is_some_and(rune::Image::is_ready);
        let changed = std::mem::replace(&mut self.ready, ready) != ready;
        if receipt == self.receipt || !success {
            return changed;
        }
        self.receipt = receipt;
        self.kind = reader
            .target()
            .zip(reader.preview())
            .map(
                |(target, preview)| match content(&target.path, &preview.bytes) {
                    Content::Image(_)
                        if codenomad_client::files::images::can_decode(&preview.bytes) =>
                    {
                        Kind::Image
                    }
                    Content::Image(_) => Kind::Binary,
                    Content::Text { format, .. } => Kind::Text(format),
                    Content::Binary => Kind::Binary,
                },
            );
        let image = reader
            .preview()
            .filter(|_| self.kind == Some(Kind::Image))
            .map(|preview| self.cache.load(preview.bytes.clone()));
        if image.as_ref().map(rune::Image::id) != self.image.as_ref().map(rune::Image::id) {
            *self.image_zoom = Default::default();
        }
        self.image = image;
        self.ready = self.image.as_ref().is_some_and(rune::Image::is_ready);
        true
    }
}
