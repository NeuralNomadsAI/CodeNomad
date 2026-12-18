use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

pub(super) const MAX_CACHED_IMAGES: usize = 128;

#[derive(Default)]
pub(super) struct ImageBytesCache {
    entries: HashMap<String, Option<Arc<[u8]>>>,
    /// LRU order of settled (`Some`) image byte entries; in-flight/failed `None` sentinels are
    /// never evicted while a conversation is active so deduplication cannot storm.
    settled_order: VecDeque<String>,
}

impl ImageBytesCache {
    pub(super) fn get_and_touch(&mut self, key: &str) -> Option<Option<Arc<[u8]>>> {
        let entry = self.entries.get(key)?.clone();
        if entry.is_some() && self.settled_order.back().map(String::as_str) != Some(key) {
            self.settled_order.retain(|existing| existing != key);
            self.settled_order.push_back(key.to_owned());
        }
        Some(entry)
    }

    pub(super) fn insert_pending(&mut self, key: String) {
        self.entries.entry(key).or_insert(None);
    }

    pub(super) fn insert_settled(&mut self, key: String, bytes: Arc<[u8]>) {
        self.settled_order.retain(|existing| existing != &key);
        while self.settled_order.len() >= MAX_CACHED_IMAGES {
            if let Some(oldest) = self.settled_order.pop_front()
                && matches!(self.entries.get(&oldest), Some(Some(_)))
            {
                self.entries.remove(&oldest);
            }
        }
        self.settled_order.push_back(key.clone());
        self.entries.insert(key, Some(bytes));
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.settled_order.clear();
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.settled_order.is_empty()
    }

    #[cfg(test)]
    pub(super) fn settled_len(&self) -> usize {
        self.settled_order.len()
    }

    #[cfg(test)]
    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }
}

#[derive(Default)]
pub(super) struct DecodedImageCache {
    entries: HashMap<String, rune::Image>,
    order: VecDeque<String>,
}

impl DecodedImageCache {
    pub(super) fn get(&mut self, key: &str) -> Option<rune::Image> {
        let image = self.entries.get(key)?.clone();
        if self.order.back().map(String::as_str) != Some(key) {
            self.order.retain(|existing| existing != key);
            self.order.push_back(key.to_owned());
        }
        Some(image)
    }

    pub(super) fn insert(&mut self, key: String, image: rune::Image) {
        self.order.retain(|existing| existing != &key);
        while self.order.len() >= MAX_CACHED_IMAGES {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, image);
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub(super) fn ready_count(&self) -> usize {
        self.entries
            .values()
            .filter(|image| image.is_ready())
            .count()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.order.is_empty()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }
}
