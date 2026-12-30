//! Pure session snapshot, scope, and reading bookmark data shared across domains.
use codenomad_client::{backend::Backend, history::Row};
use rune::Tx;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Bookmark {
    Latest,
    Message { id: String, offset: f32 },
}

impl Bookmark {
    pub(crate) fn depth(&self) -> Option<(&str, f32)> {
        match self {
            Self::Message { id, offset } if *offset < 0.0 => Some((id, -offset)),
            _ => None,
        }
    }

    /// The same place on screen: a view within a pixel of it has not moved.
    pub(crate) fn near(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Message { id, offset }, Self::Message { id: to, offset: at }) => {
                id == to && (offset - at).abs() < 1.0
            }
            _ => self == other,
        }
    }

    pub(crate) fn restore(&self, tx: &mut Tx) {
        tx.instant();
        match self {
            Self::Latest => {
                tx.scroll_to_bottom_instant("history");
                // Also append to scroll_offsets so Latest beats an earlier same-frame scroll_key_to.
                tx.scroll_to_y("history", f32::MAX);
            }
            Self::Message { id, offset } => tx.scroll_key_to(id, *offset),
        }
    }
}

pub(crate) fn valid_row_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Scope {
    pub(crate) server: String,
    pub(crate) root: String,
    pub(crate) session: String,
    /// The identity of the history; empty for a position kept without any row.
    pub(crate) placement: String,
}

impl Scope {
    pub(crate) fn new(backend: &Backend, root: &str, placement: &str) -> Option<Self> {
        let scope = Self {
            server: backend.client.server_identity()?.into(),
            root: root.into(),
            session: backend.session.clone(),
            placement: placement.into(),
        };
        (scope.valid() && !scope.placement.is_empty()).then_some(scope)
    }

    pub(crate) fn valid(&self) -> bool {
        !self.server.is_empty()
            && self.server.len() <= 256
            && self.root.len() <= 16 * 1024
            && codenomad_client::absolute_server_path(&self.root)
            && valid_row_id(&self.session)
            && (self.placement.is_empty()
                || self.placement.len() == 64
                    && self.placement.bytes().all(|b| b.is_ascii_hexdigit()))
    }

    /// Whether what is kept under `kept` belongs to this history: a position alone fits any.
    pub(crate) fn finds(&self, kept: &Scope) -> bool {
        self.same_session(kept) && (kept.placement.is_empty() || kept.placement == self.placement)
    }

    pub(crate) fn same_session(&self, other: &Self) -> bool {
        self.server == other.server
            && self.session == other.session
            && codenomad_client::same_server_path(&self.root, &other.root)
    }
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub(crate) messages: Vec<Row>,
    pub(crate) can_older: bool,
    pub(crate) avail_tokens: Option<u64>,
    pub(crate) hydrated: bool,
    /// The rows stop before the latest message: an older page, or those around an older place.
    pub(crate) ends_early: bool,
    pub(crate) bookmark: Bookmark,
    pub(crate) filter_header: Option<String>,
    /// The undo these rows are proven to end before; `None` when unknown.
    pub(crate) cut_at: Option<String>,
}

impl Snapshot {
    /// Cuts the copy at a staged undo; `false` when nothing in it is proven to come before. A
    /// copy neither cut there nor holding the boundary proves nothing: prompt IDs can be random,
    /// so they order nothing.
    pub(crate) fn cut_at_undo(&mut self, boundary: &str) -> bool {
        if self.cut_at.as_deref() != Some(boundary) {
            let Some(keep) = self.messages.iter().position(|row| row.id == boundary) else {
                return false;
            };
            let undone = self.messages.split_off(keep);
            self.cut_at = Some(boundary.to_owned());
            self.ends_early = false;
            // A place older than the copy is not among the undone messages: it stays.
            if let Bookmark::Message { id, .. } = &self.bookmark
                && undone.iter().any(|row| row.id == *id)
            {
                self.bookmark = Bookmark::Latest;
            }
        }
        !self.messages.is_empty()
    }

    /// `false` when the reader was on a message this copy cannot open at, painting it would show
    /// other messages, then jump. A copy read from disk holds prose only, so no exact place.
    pub(crate) fn holds_place(&self) -> bool {
        match &self.bookmark {
            Bookmark::Latest => !self.ends_early,
            Bookmark::Message { id, .. } => {
                self.hydrated && self.messages.iter().any(|row| row.id == *id)
            }
        }
    }
}
