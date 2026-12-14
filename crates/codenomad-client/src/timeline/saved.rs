//! Optional structural cache only; its identity is re-attested before use.
use super::{Backend, CACHE_ENTRIES, Checkpoint, Entry, MAX_SEQ, Outline, valid_id};
use crate::server_path;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::{Read, Write},
    sync::Arc,
};

#[cfg(target_arch = "wasm32")]
pub const SAVED_BYTES: usize = 4 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
pub const SAVED_BYTES: usize = 8 * 1024 * 1024;
pub const SAVED_MEMORY_BYTES: usize = 16 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 24 * 1024 * 1024;
const SAVED_OUTLINES: usize = 16;
const FORMAT: u8 = 1;
const COMPRESSED: &str = "zlib:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Identity {
    server: String,
    project: String,
    root: String,
    directory: String,
    session: String,
    undo: Option<String>,
}

impl Identity {
    pub(super) fn from_session(backend: &Backend, root: &str, row: &Value) -> Option<Self> {
        let identity = Self {
            server: backend.client.server_identity()?.into(),
            project: row["projectID"].as_str()?.into(),
            root: root.into(),
            directory: row["location"]["directory"].as_str()?.into(),
            session: backend.session.clone(),
            undo: match &row["revert"] {
                Value::Null => None,
                undo => Some(undo["messageID"].as_str()?.into()),
            },
        };
        (identity.valid() && identity.matches(backend, root)).then_some(identity)
    }

    fn valid(&self) -> bool {
        let path = |p: &str| p.len() <= 16 * 1024 && server_path::absolute(p);
        valid_id(&self.server)
            && valid_id(&self.project)
            && valid_id(&self.session)
            && self.undo.as_deref().is_none_or(valid_id)
            && path(&self.root)
            && path(&self.directory)
    }

    fn matches(&self, backend: &Backend, root: &str) -> bool {
        backend.client.server_identity() == Some(self.server.as_str())
            && backend.session == self.session
            && server_path::same(root, &self.root)
            && backend
                .session_directory
                .as_deref()
                .is_some_and(|d| server_path::same(d, &self.directory))
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub(super) identity: Identity,
    pub(super) checkpoints: Vec<Checkpoint>,
}

impl Outline {
    pub fn belongs_to_session(&self, server: &str, session: &str) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|m| m.identity.server == server && m.identity.session == session)
    }

    pub(super) fn has_complete_metadata(&self) -> bool {
        self.entries.iter().all(|entry| {
            (entry.tools == 0 || entry.tool_name.is_some())
                && (entry.tools <= 1 || entry.tool_names.is_some())
                && (entry.kind != super::Kind::Assistant
                    || (entry.text.is_some() && entry.layout.is_some()))
        })
    }

    pub fn saved_weight(&self) -> Option<usize> {
        self.saved.as_ref().map(|_| self.weight())
    }

    pub fn weight(&self) -> usize {
        self.entries.iter().map(Entry::weight).sum::<usize>()
            + self
                .saved
                .as_ref()
                .map_or(0, |meta| meta.checkpoints.len() * 112)
    }

    pub fn saved_for(&self, backend: &Backend, project: &str) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|m| m.identity.matches(backend, project))
    }

    pub fn same_saved_slot(&self, other: &Self) -> bool {
        self.saved
            .as_ref()
            .zip(other.saved.as_ref())
            .is_some_and(|(a, b)| {
                let (a, b) = (&a.identity, &b.identity);
                a.server == b.server
                    && a.project == b.project
                    && a.root == b.root
                    && a.directory == b.directory
                    && a.session == b.session
            })
    }

    pub fn same_saved_outline(&self, other: &Self) -> bool {
        self.saved
            .as_ref()
            .zip(other.saved.as_ref())
            .is_some_and(|(a, b)| {
                a.identity == b.identity
                    && a.checkpoints == b.checkpoints
                    && self.entries == other.entries
            })
    }
}

pub(super) fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || b"abcdef".contains(&b))
}

#[derive(Serialize)]
struct Record<'a> {
    format: u8,
    metadata: &'a Metadata,
    total: u64,
    entries: &'a [Entry],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decoded {
    format: u8,
    metadata: Metadata,
    total: u64,
    entries: Vec<Entry>,
}

impl Decoded {
    fn verify(self) -> Option<Outline> {
        let m = &self.metadata;
        if self.format != FORMAT
            || !m.identity.valid()
            || self.total != self.entries.len() as u64
            || self.entries.len() > CACHE_ENTRIES
            || m.checkpoints.is_empty()
            || m.checkpoints.len() > 512
        {
            return None;
        }
        let mut after = -1;
        for c in &m.checkpoints {
            if c.after != after
                || c.through > MAX_SEQ
                || c.through as i64 <= after
                || !valid_digest(&c.digest)
            {
                return None;
            }
            after = c.through as i64;
        }
        let mut ids = HashSet::new();
        let mut seq = None;
        for entry in &self.entries {
            if entry.seq > after as u64
                || seq.is_some_and(|last| entry.seq <= last)
                || !entry.valid()
                || !ids.insert(&entry.id)
            {
                return None;
            }
            seq = Some(entry.seq);
        }
        Some(Outline {
            entries: self.entries,
            total: self.total,
            cacheable: true,
            saved: Some(self.metadata),
        })
    }
}

pub fn encode_saved_outlines(outlines: &[Arc<Outline>]) -> Vec<u8> {
    let mut out = vec![b'['];
    let mut rows = 0;
    let mut entries = 0;
    let mut weight = 0;
    for outline in outlines {
        if rows == SAVED_OUTLINES {
            break;
        }
        let Some((metadata, extra_weight)) = outline.saved.as_ref().zip(outline.saved_weight())
        else {
            continue;
        };
        if entries + outline.entries.len() > CACHE_ENTRIES
            || weight + extra_weight > SAVED_MEMORY_BYTES
        {
            continue;
        }
        let record = Record {
            format: FORMAT,
            metadata,
            total: outline.total,
            entries: &outline.entries,
        };
        let Ok(raw) = serde_json::to_vec(&record) else {
            continue;
        };
        if raw.len() > MAX_RECORD_BYTES {
            continue;
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        if encoder.write_all(&raw).is_err() {
            continue;
        }
        let Ok(compressed) = encoder.finish() else {
            continue;
        };
        let digest = format!("{:x}", Sha256::digest(&raw));
        // Each record is independently compressed and checked; the envelope also fits Web Storage.
        let payload = format!("{COMPRESSED}{}", STANDARD.encode(compressed));
        let row = serde_json::to_vec(&(digest, payload)).expect("strings serialize");
        if out.len() + row.len() + 2 > SAVED_BYTES {
            continue;
        }
        if rows != 0 {
            out.push(b',');
        }
        out.extend(row);
        rows += 1;
        entries += outline.entries.len();
        weight += extra_weight;
    }
    out.push(b']');
    out
}

pub fn decode_saved_outlines(bytes: &[u8]) -> Vec<Arc<Outline>> {
    if bytes.len() > SAVED_BYTES {
        return Vec::new();
    }
    let Ok(items) = serde_json::from_slice::<Vec<Value>>(bytes) else {
        return Vec::new();
    };
    let mut entries = 0;
    let mut weight = 0;
    items
        .into_iter()
        .take(SAVED_OUTLINES)
        .filter_map(|row| {
            let [digest, payload] = row.as_array()?.as_slice() else {
                return None;
            };
            let digest = digest.as_str()?;
            let payload = payload.as_str()?;
            if !valid_digest(digest) {
                return None;
            }
            let raw = if let Some(encoded) = payload.strip_prefix(COMPRESSED) {
                let compressed = STANDARD.decode(encoded).ok()?;
                let mut raw = Vec::new();
                ZlibDecoder::new(compressed.as_slice())
                    .take(MAX_RECORD_BYTES as u64 + 1)
                    .read_to_end(&mut raw)
                    .ok()?;
                std::borrow::Cow::Owned(raw)
            } else {
                std::borrow::Cow::Borrowed(payload.as_bytes())
            };
            if raw.len() > MAX_RECORD_BYTES || format!("{:x}", Sha256::digest(&raw)) != digest {
                return None;
            }
            let item = serde_json::from_slice::<Decoded>(&raw).ok()?.verify()?;
            let extra_weight = item.saved_weight()?;
            if entries + item.entries.len() > CACHE_ENTRIES
                || weight + extra_weight > SAVED_MEMORY_BYTES
            {
                return None;
            }
            entries += item.entries.len();
            weight += extra_weight;
            Some(Arc::new(item))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timeline::Kind;

    fn outline(count: usize) -> Arc<Outline> {
        Arc::new(Outline {
            entries: (1..=count)
                .map(|seq| {
                    let hash = format!("{:x}", Sha256::digest(seq.to_le_bytes()));
                    let layout: String = hash
                        .bytes()
                        .map(|b| char::from(b"RTX"[b as usize % 3]))
                        .collect();
                    Entry {
                        id: format!("msg_{}", &hash[..26]),
                        seq: seq as u64,
                        kind: if seq % 17 == 0 {
                            Kind::Compaction
                        } else {
                            Kind::Assistant
                        },
                        text: Some(1),
                        tools: 1,
                        reasoning: 1,
                        tool_name: Some("read".into()),
                        tool_names: None,
                        layout: Some(layout),
                        omitted: None,
                    }
                })
                .collect(),
            total: count as u64,
            cacheable: true,
            saved: Some(Metadata {
                identity: Identity {
                    server: "server".into(),
                    project: "project".into(),
                    root: "/project".into(),
                    directory: "/project".into(),
                    session: "session".into(),
                    undo: None,
                },
                checkpoints: (0..count.div_ceil(512))
                    .map(|n| Checkpoint {
                        after: if n == 0 { -1 } else { (n * 512) as i64 },
                        through: ((n + 1) * 512).min(count) as u64,
                        digest: "a".repeat(64),
                    })
                    .collect(),
            }),
        })
    }

    #[test]
    fn audit_chat_a_single_name_for_two_tools_requires_fresh_projection() {
        let mut saved = outline(1);
        let entry = &mut Arc::get_mut(&mut saved).unwrap().entries[0];
        entry.tools = 2;
        entry.text = Some(0);
        entry.layout = Some("XXR".into());
        let bytes = encode_saved_outlines(&[saved]);
        let mut restored = decode_saved_outlines(&bytes).pop().unwrap();
        assert!(!restored.has_complete_metadata());
        let before = restored.saved_weight().unwrap();
        Arc::get_mut(&mut restored).unwrap().entries[0].tool_names =
            Some(Box::new(["read".into(), "custom.🧪".into()]));
        let bytes = encode_saved_outlines(&[restored.clone()]);
        let named = decode_saved_outlines(&bytes).pop().unwrap();
        assert!(named.has_complete_metadata());
        assert!(named.same_saved_outline(&restored));
        assert_eq!(
            named.saved_weight().unwrap() - before,
            2 * size_of::<Box<str>>() + "readcustom.🧪".len()
        );
    }

    #[test]
    fn a_fifty_thousand_row_outline_with_varied_layouts_fits_web_storage() {
        let outline = outline(50_000);
        let bytes = encode_saved_outlines(&[outline.clone()]);
        assert!(bytes.len() < 4 * 1024 * 1024, "{} bytes", bytes.len());
        let restored = decode_saved_outlines(&bytes);
        assert_eq!(restored.len(), 1);
        assert!(restored[0].same_saved_outline(&outline));
    }

    #[test]
    fn a_corrupt_compressed_record_does_not_hide_a_legacy_record() {
        let outline = outline(4);
        let bytes = encode_saved_outlines(&[outline.clone()]);
        let mut rows: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
        rows[0][1] = "zlib:???".into();
        let raw = serde_json::to_string(&Record {
            format: FORMAT,
            metadata: outline.saved.as_ref().unwrap(),
            total: outline.total,
            entries: &outline.entries,
        })
        .unwrap();
        let digest = format!("{:x}", Sha256::digest(raw.as_bytes()));
        rows.push(serde_json::json!([digest, raw]));
        let restored = decode_saved_outlines(&serde_json::to_vec(&rows).unwrap());
        assert_eq!(restored.len(), 1);
        assert!(restored[0].same_saved_outline(&outline));
    }
}
