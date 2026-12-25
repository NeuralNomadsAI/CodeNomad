//! Form field draft state, custom-entry line parsing, and bounded provenance tracking.
use super::super::string_constraints;
use super::{FieldKind, NormalizedOption};
use crate::agent_api::FormOwner;
use rune::edit::TextEdit;
use serde_json::Value;
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum ValidationError {
    Unsupported,
    Required,
    SelectDeclaredOption,
    InvalidFormat,
    TooShort { min: u64 },
    TooLong { max: u64 },
    NotNumber,
    NotInteger,
    BelowMin { min: f64 },
    AboveMax { max: f64 },
    TooFewItems { min: u64 },
    TooManyItems { max: u64 },
}

pub(super) struct CustomEntry {
    start: usize,
    content_end: usize,
    full_end: usize,
    pub(super) value: String,
}

pub(super) fn exceeds_custom_input_budget(text: &str) -> bool {
    text.len() > 80_000 || text.encode_utf16().count() > 20_000
}

pub(super) fn parse_custom_entries(text: &str) -> Vec<CustomEntry> {
    if text.is_empty() || exceeds_custom_input_budget(text) {
        return Vec::new();
    }
    let bytes = text.as_bytes();
    let mut entries = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let start = pos;
        let mut i = pos;
        while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b',' {
            i += 1;
        }
        let content_end = if i > start && bytes[i - 1] == b'\r' {
            i - 1
        } else {
            i
        };
        let mut full_end = if i < bytes.len() && (bytes[i] == b'\n' || bytes[i] == b',') {
            i + 1
        } else {
            i
        };
        if i < bytes.len() && bytes[i] == b',' {
            while let Some(ch) = text[full_end..].chars().next() {
                if ch != '\n' && ch != '\r' && string_constraints::is_es_whitespace(ch) {
                    full_end += ch.len_utf8();
                } else {
                    break;
                }
            }
        }
        // Keep comma/newline-separated custom entries verbatim (preserving quotes and backslashes,
        // matching Solid's `split(",").map(trim)`).
        let value = string_constraints::trim_es(&text[start..content_end]).to_string();
        #[cfg(test)]
        crate::agent::form_work::add(&crate::agent::form_work::CUSTOM_ENTRIES, 1);
        entries.push(CustomEntry {
            start,
            content_end,
            full_end,
            value,
        });
        pos = full_end;
    }
    entries
}

pub(super) fn remove_promoted_lines(
    edit: &mut TextEdit,
    mut should_remove: impl FnMut(&str) -> bool,
) -> bool {
    let text = edit.text.as_str();
    let parsed = parse_custom_entries(text);
    let entries: Vec<(usize, usize, usize, bool)> = parsed
        .into_iter()
        .map(|entry| {
            let remove = !entry.value.is_empty() && should_remove(entry.value.as_str());
            (entry.start, entry.content_end, entry.full_end, remove)
        })
        .collect();
    if !entries.iter().any(|&(_, _, _, remove)| remove) {
        return false;
    }
    // Delete only the byte spans of promoted entries (preserving trailing newlines and
    // surrounding separators on kept entries), and merge adjacent deletions before remapping
    // selection offsets.
    let mut deletions: Vec<(usize, usize)> = Vec::new();
    for (idx, &(start, content_end, full_end, remove)) in entries.iter().enumerate() {
        if !remove {
            continue;
        }
        let del_start = if full_end > content_end {
            start
        } else if idx > 0 && !entries[idx - 1].3 {
            entries[idx - 1].1
        } else {
            start
        };
        let del_end = full_end;
        if let Some(last) = deletions.last_mut()
            && del_start <= last.1
        {
            last.1 = last.1.max(del_end);
        } else {
            deletions.push((del_start, del_end));
        }
    }
    let mut new_text = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for &(ds, de) in &deletions {
        new_text.push_str(&text[cursor..ds]);
        cursor = de;
    }
    new_text.push_str(&text[cursor..]);
    let map_pos = |old: usize| -> usize {
        let mut removed = 0usize;
        for &(ds, de) in &deletions {
            if old <= ds {
                break;
            }
            if old < de {
                return ds - removed;
            }
            removed += de - ds;
        }
        old - removed
    };
    let next_anchor = map_pos(edit.anchor).min(new_text.len());
    let next_focus = map_pos(edit.focus).min(new_text.len());
    edit.text = new_text;
    edit.anchor = next_anchor;
    edit.focus = next_focus;
    true
}

const MAX_PROVENANCE_ENTRIES: usize = 256;
const MAX_PROVENANCE_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoundedProvenance {
    values: BTreeSet<String>,
    bytes: usize,
    exhausted: bool,
}

impl BoundedProvenance {
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && !self.exhausted
    }

    #[cfg(test)]
    pub fn is_exhausted(&self) -> bool {
        self.exhausted
    }

    pub fn contains(&self, value: &str) -> bool {
        self.exhausted || self.values.contains(value)
    }

    pub fn insert(&mut self, value: String) {
        if self.exhausted || self.values.contains(&value) {
            return;
        }
        let next_bytes = self.bytes.saturating_add(value.len());
        if self.values.len() >= MAX_PROVENANCE_ENTRIES || next_bytes > MAX_PROVENANCE_BYTES {
            self.exhausted = true;
            self.values.clear();
            self.bytes = 0;
            return;
        }
        self.bytes = next_bytes;
        self.values.insert(value);
    }

    pub fn extend_from_iter<I: IntoIterator<Item = String>>(&mut self, iter: I) {
        for value in iter {
            if self.exhausted {
                break;
            }
            self.insert(value);
        }
    }

    pub fn merge(&mut self, other: Self) {
        if other.exhausted {
            self.exhausted = true;
            self.values.clear();
            self.bytes = 0;
            return;
        }
        self.extend_from_iter(other.values);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    #[cfg(test)]
    pub fn total_bytes(&self) -> usize {
        self.bytes
    }
}

pub(super) fn strip_leaked_defaults(
    field: &Value,
    next: &mut Draft,
    choice_provenance: &BoundedProvenance,
    hidden_provenance: &BoundedProvenance,
) {
    if field["hidden"] == true || (choice_provenance.is_empty() && hidden_provenance.is_empty()) {
        return;
    }
    let blocked = |s: &str| choice_provenance.contains(s) || hidden_provenance.contains(s);
    let scalar_default: Option<String> =
        field["default"].as_str().map(str::to_string).or_else(|| {
            matches!(field["type"].as_str(), Some("number" | "integer"))
                .then(|| {
                    field["default"]
                        .as_f64()
                        .filter(|n| n.is_finite())
                        .map(|_| field["default"].to_string())
                })
                .flatten()
        });
    if let Some(raw) = scalar_default.as_deref()
        && blocked(raw)
    {
        if field["type"] != "boolean" && next.edit.text == raw {
            next.edit = TextEdit::new("");
            next.edit_baseline.clear();
            next.has_string_value = false;
        }
        if next.custom.text == raw {
            next.custom = TextEdit::new("");
            next.custom_baseline.clear();
        }
    }
    if field["type"] == "multiselect" {
        next.preserved_custom.retain(|item| !blocked(item));
        next.preserved_custom_selected.retain(|item| !blocked(item));
        if let Some(items) = &mut next.multiselect_order {
            items.retain(|entry| {
                entry.source == MultiselectOrderSource::Selected || !blocked(&entry.value)
            });
        }
        if !next.custom.text.is_empty()
            && remove_promoted_lines(&mut next.custom, |trimmed| blocked(trimmed))
        {
            next.custom_baseline = next.custom.text.clone();
        }
    }
}

pub(super) fn collect_choice_provenance(draft: &mut Draft) -> BoundedProvenance {
    let mut provenance = std::mem::take(&mut draft.prior_choice_values);
    if matches!(
        draft.kind,
        Some(FieldKind::StringOptions | FieldKind::Multiselect)
    ) {
        if let Some(prev_opts) = draft.declared_options.take() {
            provenance.extend_from_iter(prev_opts);
        }
        if let Some(prev_choice) = draft.choice.take() {
            provenance.insert(prev_choice);
        }
        provenance.extend_from_iter(draft.selected.iter().cloned());
    }
    provenance
}

pub(super) fn collect_hidden_provenance(draft: &mut Draft) -> BoundedProvenance {
    let mut provenance = std::mem::take(&mut draft.prior_hidden_values);
    if draft.hidden_only {
        if let Some(items) = &draft.hidden_multiselect {
            provenance.extend_from_iter(items.iter().cloned());
        }
        if let Some(val) = draft.hidden_value.as_ref() {
            provenance.insert(val.clone());
        }
        if let Some(choice) = draft.choice.as_ref() {
            provenance.insert(choice.clone());
        }
    }
    provenance
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MultiselectOrderSource {
    Selected,
    PreservedCustom,
    CustomText,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultiselectOrderEntry {
    pub value: String,
    pub source: MultiselectOrderSource,
    pub count: usize,
}

#[derive(Clone)]
pub struct Draft {
    pub owner: Arc<FormOwner>,
    pub edit: TextEdit,
    pub custom: TextEdit,
    pub edit_baseline: String,
    pub custom_baseline: String,
    pub choice: Option<String>,
    pub selected: BTreeSet<String>,
    pub preserved_custom: Vec<String>,
    pub preserved_custom_selected: BTreeSet<String>,
    pub multiselect_order: Option<Vec<MultiselectOrderEntry>>,
    pub oversized_multiselect_default: bool,
    pub has_string_value: bool,
    pub explicitly_cleared_empty: bool,
    pub hidden_multiselect: Option<Vec<String>>,
    pub hidden_multiselect_invalid: bool,
    pub declared_options: Option<BTreeSet<String>>,
    pub prior_choice_values: BoundedProvenance,
    pub prior_hidden_values: BoundedProvenance,
    pub hidden_value: Option<String>,
    pub hidden_only: bool,
    pub kind: Option<FieldKind>,
    pub dirty: bool,
    pub text_dirty: Cell<bool>,
    pub custom_dirty: Cell<bool>,
    pub custom_was_focused: bool,
    pub option_desc_reveals: HashMap<String, usize>,
    pub external_url: Option<String>,
    pub external_acknowledged: bool,
    pub external_link_failed: bool,
    pub external_link_seq: u64,
    pub server_rejected_value: Option<Value>,
    pub server_rejected_schema: Option<Value>,
}
impl Draft {
    pub fn toggle_external_acknowledged(&mut self) {
        self.external_acknowledged = !self.external_acknowledged;
        self.dirty = true;
    }
    pub fn set_server_rejected(&mut self, field: Value, value: Value) {
        self.server_rejected_schema = Some(field);
        self.server_rejected_value = Some(value);
    }
    pub fn clear_server_rejected(&mut self) {
        self.server_rejected_schema = None;
        self.server_rejected_value = None;
    }
    pub fn is_server_rejected(&self, field: &Value, candidate: &str) -> bool {
        self.server_rejected_schema.as_ref() == Some(field)
            && self.server_rejected_value.as_ref().and_then(Value::as_str) == Some(candidate)
    }
    pub fn choose(&mut self, value: &str) {
        self.edit = TextEdit::new(value);
        if !value.is_empty() {
            self.explicitly_cleared_empty = false;
        }
        self.dirty = true;
    }
    pub fn clear_free_string(&mut self) {
        self.edit = TextEdit::new("");
        self.edit_baseline.clear();
        self.has_string_value = false;
        self.explicitly_cleared_empty = true;
        self.clear_server_rejected();
        self.dirty = true;
        self.text_dirty.set(true);
    }
    pub fn choose_option(&mut self, value: &str) {
        self.choice = Some(value.into());
        self.has_string_value = false;
        if !self.custom.text.is_empty() {
            self.custom = TextEdit::new("");
            self.custom_baseline.clear();
        }
        self.dirty = true;
    }
    pub fn clear_choice(&mut self) {
        let cleared_choice = self.choice.take().is_some();
        let cleared_empty = std::mem::take(&mut self.has_string_value);
        let cleared_custom = if !self.custom.text.is_empty() {
            self.custom = TextEdit::new("");
            self.custom_baseline.clear();
            true
        } else {
            false
        };
        if cleared_choice || cleared_empty || cleared_custom {
            self.dirty = true;
        }
    }
    /// Parse non-empty custom multiselect entries once (bailing out in O(1) when the draft
    /// exceeds the 20,000 UTF-16 code-unit limit) so rendering can test all checkboxes in O(1).
    pub fn custom_multiselect_values(&self) -> HashSet<String> {
        if self.custom.text.is_empty() || exceeds_custom_input_budget(&self.custom.text) {
            return HashSet::new();
        }
        parse_custom_entries(&self.custom.text)
            .into_iter()
            .filter(|entry| !entry.value.is_empty())
            .map(|entry| entry.value)
            .collect()
    }
    pub fn clear_multiselect(&mut self) {
        self.oversized_multiselect_default = false;
        self.selected.clear();
        self.preserved_custom_selected.clear();
        self.multiselect_order = None;
        if !self.custom.text.is_empty() {
            self.custom = TextEdit::new("");
            self.custom_baseline.clear();
        }
        self.custom_dirty.set(false);
        self.dirty = true;
        self.text_dirty.set(true);
    }
    pub fn toggle(&mut self, value: &str) {
        if self.oversized_multiselect_default {
            return;
        }
        let in_selected = self.selected.contains(value);
        let in_custom = !value.is_empty()
            && !self.custom.text.is_empty()
            && !exceeds_custom_input_budget(&self.custom.text)
            && parse_custom_entries(&self.custom.text)
                .iter()
                .any(|entry| !entry.value.is_empty() && entry.value == value);
        if in_selected || in_custom {
            self.selected.remove(value);
            if in_custom {
                let was_custom_edited = self.is_custom_edited();
                if remove_promoted_lines(&mut self.custom, |decoded| {
                    !decoded.is_empty() && decoded == value
                }) {
                    self.custom_baseline = self.custom.text.clone();
                    if was_custom_edited {
                        self.custom_dirty.set(true);
                    }
                    self.text_dirty.set(true);
                }
            }
            if let Some(order) = &mut self.multiselect_order {
                order.retain(|entry| entry.value != value);
            }
        } else {
            self.selected.insert(value.into());
            self.multiselect_order
                .get_or_insert_with(Vec::new)
                .push(MultiselectOrderEntry {
                    value: value.into(),
                    source: MultiselectOrderSource::Selected,
                    count: 1,
                });
        }
        self.dirty = true;
    }
    pub fn toggle_preserved_custom(&mut self, value: &str) {
        if self.oversized_multiselect_default {
            return;
        }
        if self.preserved_custom_selected.remove(value) {
            if let Some(order) = &mut self.multiselect_order {
                order.retain(|entry| entry.value != value);
            }
        } else {
            self.preserved_custom_selected.insert(value.into());
            self.multiselect_order
                .get_or_insert_with(Vec::new)
                .push(MultiselectOrderEntry {
                    value: value.into(),
                    source: MultiselectOrderSource::PreservedCustom,
                    count: 1,
                });
        }
        self.dirty = true;
    }
    pub fn editor(&mut self) -> &mut TextEdit {
        if self.edit.text != self.edit_baseline {
            self.text_dirty.set(true);
        }
        if !self.edit.text.is_empty() {
            self.explicitly_cleared_empty = false;
        }
        &mut self.edit
    }
    pub fn custom_editor(&mut self) -> &mut TextEdit {
        if self.custom.text != self.custom_baseline {
            self.text_dirty.set(true);
            self.custom_dirty.set(true);
        }
        if !self.custom.text.is_empty() {
            self.choice = None;
        }
        &mut self.custom
    }
    /// Commit custom multiselect entries into `multiselect_order` on blur (promoting newly entered
    /// declared options into `selected` when present), preserving exact typed wire order (matching
    /// Solid) so subsequent checkbox toggles append after committed custom answers while later text
    /// edits replace only `CustomText` occurrences.
    pub fn reconcile_committed_multiselect_custom(
        &mut self,
        options: &[NormalizedOption<'_>],
    ) -> bool {
        self.custom_was_focused = self.custom.focused;
        if self.kind != Some(FieldKind::Multiselect)
            || self.oversized_multiselect_default
            || exceeds_custom_input_budget(&self.custom.text)
        {
            return false;
        }
        let was_edited = self.is_custom_edited();
        if self.custom.text.is_empty() && !was_edited {
            return false;
        }
        let parsed: Vec<String> = parse_custom_entries(&self.custom.text)
            .into_iter()
            .filter(|entry| !entry.value.is_empty())
            .map(|entry| entry.value)
            .collect();
        let mut to_promote = Vec::new();
        let mut seen_promote = HashSet::new();
        for value in &parsed {
            if options.iter().any(|o| o.value == value.as_str())
                && !self.selected.contains(value.as_str())
                && seen_promote.insert(value.as_str())
            {
                to_promote.push(value.clone());
            }
        }
        if to_promote.is_empty() && !was_edited {
            return false;
        }
        // Snapshot the exact pre-blur wire sequence (`selected` / `preserved_custom_selected` in
        // their existing order, followed by the user-typed custom entries in exact typed order)
        // while tagging each occurrence's source so later text edits only replace `CustomText`
        // occurrences and never leave ghost duplicates from promoted checkboxes.
        let mut exact_order = Vec::new();
        let mut emitted_selected = HashSet::new();
        let mut emitted_preserved = HashSet::new();
        if let Some(prev_order) = &self.multiselect_order {
            for entry in prev_order {
                match entry.source {
                    MultiselectOrderSource::Selected => {
                        if self.selected.contains(&entry.value) {
                            emitted_selected.insert(entry.value.clone());
                            exact_order.push(entry.clone());
                        }
                    }
                    MultiselectOrderSource::PreservedCustom => {
                        if self.preserved_custom_selected.contains(&entry.value)
                            && !options.iter().any(|o| o.value == entry.value.as_str())
                        {
                            emitted_preserved.insert(entry.value.clone());
                            exact_order.push(entry.clone());
                        }
                    }
                    MultiselectOrderSource::CustomText => {}
                }
            }
        }
        for item in &self.selected {
            if !emitted_selected.contains(item) {
                exact_order.push(MultiselectOrderEntry {
                    value: item.clone(),
                    source: MultiselectOrderSource::Selected,
                    count: 1,
                });
            }
        }
        for item in &self.preserved_custom {
            if self.preserved_custom_selected.contains(item)
                && !options.iter().any(|o| o.value == item.as_str())
                && !emitted_preserved.contains(item)
            {
                exact_order.push(MultiselectOrderEntry {
                    value: item.clone(),
                    source: MultiselectOrderSource::PreservedCustom,
                    count: 1,
                });
            }
        }
        let mut promote_once: HashSet<String> = to_promote.iter().cloned().collect();
        for value in parsed {
            let source = if promote_once.remove(&value) {
                MultiselectOrderSource::Selected
            } else {
                MultiselectOrderSource::CustomText
            };
            exact_order.push(MultiselectOrderEntry {
                value,
                source,
                count: 1,
            });
        }

        if !to_promote.is_empty() {
            let mut remaining_removals: HashSet<String> = to_promote.iter().cloned().collect();
            remove_promoted_lines(&mut self.custom, |decoded| {
                remaining_removals.remove(decoded)
            });
            for value in to_promote {
                self.selected.insert(value);
            }
        }
        self.multiselect_order = Some(exact_order);
        self.custom_baseline = self.custom.text.clone();
        self.dirty = true;
        self.text_dirty.set(true);
        self.custom_dirty.set(false);
        true
    }
    pub fn is_dirty(&self) -> bool {
        if self.edit.text != self.edit_baseline || self.custom.text != self.custom_baseline {
            self.text_dirty.set(true);
        }
        if self.custom.text != self.custom_baseline {
            self.custom_dirty.set(true);
        }
        self.dirty || self.text_dirty.get()
    }
    pub fn reveal_option_description(&mut self, value: &str) {
        let entry = self.option_desc_reveals.entry(value.into()).or_insert(0);
        *entry = entry.saturating_add(1);
    }
    pub fn option_description_reveals(&self, value: &str) -> usize {
        self.option_desc_reveals.get(value).copied().unwrap_or(0)
    }
    pub fn is_custom_edited(&self) -> bool {
        if self.custom.text != self.custom_baseline {
            self.custom_dirty.set(true);
            self.text_dirty.set(true);
        }
        self.custom_dirty.get()
    }
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            owner: Default::default(),
            edit: TextEdit::new(""),
            custom: TextEdit::new(""),
            edit_baseline: String::new(),
            custom_baseline: String::new(),
            choice: None,
            selected: BTreeSet::new(),
            preserved_custom: Vec::new(),
            preserved_custom_selected: BTreeSet::new(),
            multiselect_order: None,
            oversized_multiselect_default: false,
            has_string_value: false,
            explicitly_cleared_empty: false,
            hidden_multiselect: None,
            hidden_multiselect_invalid: false,
            declared_options: None,
            prior_choice_values: BoundedProvenance::default(),
            prior_hidden_values: BoundedProvenance::default(),
            hidden_value: None,
            hidden_only: false,
            kind: None,
            dirty: false,
            text_dirty: Cell::new(false),
            custom_dirty: Cell::new(false),
            custom_was_focused: false,
            option_desc_reveals: HashMap::new(),
            external_url: None,
            external_acknowledged: false,
            external_link_failed: false,
            external_link_seq: 0,
            server_rejected_value: None,
            server_rejected_schema: None,
        }
    }
}
pub type Drafts = HashMap<(String, String), Draft>;
