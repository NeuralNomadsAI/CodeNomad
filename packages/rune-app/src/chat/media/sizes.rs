//! The sizes of the pictures drawn: their place is reserved before they are decoded again, and
//! those of the message holding the reading position are saved with it for a restart.

use std::{
    cell::RefCell,
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

/// Pictures remembered, the oldest going first.
const MAX_KNOWN: usize = 256;
/// Sizes saved with a position.
pub(in crate::chat) const MAX_SAVED: usize = 8;

/// Which picture of which block: a hash, which says nothing of where it comes from. The hash of
/// the source which ends a storage key is left out: the URL of a deferred picture names the
/// workspace, which a restart may change.
pub(in crate::chat) fn slot(storage_key: &str) -> u64 {
    let place = storage_key
        .rsplit_once('-')
        .map_or(storage_key, |(place, _)| place);
    let mut stamp = DefaultHasher::new();
    place.hash(&mut stamp);
    stamp.finish()
}

#[derive(Default)]
pub(super) struct Sizes {
    known: RefCell<VecDeque<Known>>,
    /// The message row being built.
    row: RefCell<Option<Rc<str>>>,
}

struct Known {
    slot: u64,
    row: Option<Rc<str>>,
    pixels: Option<[u32; 2]>,
}

impl Sizes {
    pub(super) fn drawing(&self, row: Option<&str>) {
        *self.row.borrow_mut() = row.map(Into::into);
    }

    /// Notes the picture of `storage_key`, with its size when at hand, and returns the size kept.
    pub(super) fn note(&self, storage_key: &str, size: Option<[u32; 2]>) -> Option<[u32; 2]> {
        let slot = slot(storage_key);
        let row = self.row.borrow().clone();
        let mut known = self.known.borrow_mut();
        if let Some(known) = known.iter_mut().find(|known| known.slot == slot) {
            known.row = row.or_else(|| known.row.take());
            known.pixels = size.or(known.pixels);
            return known.pixels;
        }
        if known.len() == MAX_KNOWN {
            known.pop_front();
        }
        known.push_back(Known {
            slot,
            row,
            pixels: size,
        });
        size
    }

    /// Reserves nothing more for the picture of `storage_key`, and returns its slot.
    pub(super) fn forget(&self, storage_key: &str) -> u64 {
        let slot = slot(storage_key);
        let mut known = self.known.borrow_mut();
        if let Some(known) = known.iter_mut().find(|known| known.slot == slot) {
            known.pixels = None;
        }
        slot
    }

    /// The sizes of the pictures drawn in the message row `row`, by slot.
    pub(super) fn of(&self, row: &str) -> Vec<(u64, [u32; 2])> {
        self.known
            .borrow()
            .iter()
            .filter(|known| known.row.as_deref() == Some(row))
            .filter_map(|known| Some((known.slot, known.pixels?)))
            .take(MAX_SAVED)
            .collect()
    }
}
