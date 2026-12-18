//! Accessibility outline rendering, ref assignment, and budget collapsing matching
//! `packages/server/src/automation/page/snapshot.ts`.
mod format;
mod render;
mod tree;
mod view;

pub(crate) use format::normalize;
pub(crate) use render::render_snapshot;

use std::collections::HashMap;

pub(crate) const DEFAULT_SNAPSHOT_BUDGET: usize = 32_000;

/// Metadata retained per issued ref inside the active document.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RefTarget {
    pub(crate) ref_id: String,
    pub(crate) identity: String,
    pub(crate) key: Option<String>,
    pub(crate) key_ambiguous: bool,
    pub(crate) role: String,
    pub(crate) name: String,
    pub(crate) value: String,
    pub(crate) focusable: bool,
    pub(crate) editable: bool,
    pub(crate) disabled: bool,
    pub(crate) read_only: bool,
    pub(crate) expanded: Option<bool>,
    pub(crate) multiselectable: bool,
    pub(crate) in_modal: bool,
    pub(crate) controls: Vec<String>,
    pub(crate) scroll: Option<[f32; 3]>,
    pub(crate) scroll_ancestor_key: Option<(String, [f32; 3], bool)>,
    pub(crate) bounds: Option<[f32; 4]>,
}

/// Stable per-document mapping between element identities and refs.
#[derive(Default)]
pub(crate) struct RefStore {
    namespace: String,
    next_id: u64,
    identity_to_ref: HashMap<String, String>,
    targets: HashMap<String, RefTarget>,
}

impl RefStore {
    pub(crate) fn reset(&mut self, document_id: &str) {
        self.clear();
        self.namespace = format!("-{document_id}");
        self.next_id = 0;
    }

    pub(crate) fn clear(&mut self) {
        self.identity_to_ref.clear();
        self.targets.clear();
    }

    pub(crate) fn get(&self, ref_id: &str) -> Option<&RefTarget> {
        self.targets.get(ref_id)
    }

    pub(crate) fn retain_live(&mut self, tree: &CapturedTree) {
        self.identity_to_ref
            .retain(|identity, _| tree.contains_identity(identity));
        self.targets
            .retain(|_, target| tree.contains_identity(&target.identity));
    }

    fn issue(&mut self, identity: &str, mut target: RefTarget) -> String {
        let ref_id = if let Some(existing) = self.identity_to_ref.get(identity) {
            existing.clone()
        } else {
            self.next_id += 1;
            let assigned = format!("e{}{}", self.next_id, self.namespace);
            self.identity_to_ref
                .insert(identity.to_owned(), assigned.clone());
            assigned
        };
        target.ref_id = ref_id.clone();
        self.targets.insert(ref_id.clone(), target);
        ref_id
    }
}

/// Parsed snapshot of one drawn Rune accessibility tree.
#[derive(Clone, Debug)]
pub(crate) struct CapturedTree {
    pub(crate) root: RawNode,
    pub(crate) normalized_text: String,
}

#[derive(Clone, Debug)]
pub(crate) struct RawNode {
    pub(crate) identity: String,
    pub(crate) role: String,
    pub(crate) key: Option<String>,
    pub(crate) key_ambiguous: bool,
    pub(crate) name: String,
    pub(crate) value: String,
    pub(crate) description: String,
    pub(crate) url: Option<String>,
    pub(crate) level: Option<u64>,
    pub(crate) states: Vec<String>,
    pub(crate) actions: Vec<String>,
    pub(crate) controls: Vec<String>,
    pub(crate) in_modal: bool,
    pub(crate) scroll: Option<[f32; 3]>,
    pub(crate) scroll_ancestor_key: Option<(String, [f32; 3], bool)>,
    pub(crate) bounds: Option<[f32; 4]>,
    pub(crate) children: Vec<RawNode>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SnapshotOptions<'a> {
    pub(crate) root_ref: Option<&'a str>,
    pub(crate) query: Option<&'a str>,
    pub(crate) budget: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RenderedSnapshot {
    pub(crate) text: String,
    pub(crate) collapsed: usize,
    pub(crate) total: usize,
    pub(crate) shown: usize,
}
