use super::{
    PermissionList, STREAM_MAX_BYTES,
    row::{PermissionRowSeed, RowOutcome},
};
use crate::agent_api::{Permission, PermissionDiff};
use serde::de::{
    DeserializeSeed, Deserializer, Error as DeError, IgnoredAny, MapAccess, SeqAccess, Visitor,
};
use std::{collections::HashMap, fmt};

const MAX_PERMISSIONS: usize = 128;
const MAX_RETAINED_DIFF_BYTES: usize = 32 * 1024 * 1024;
// Keep at least one display page per pending request, even after the large-patch budget.
const SINGLE_PAGE_BYTES: usize = 3 * PermissionDiff::PAGE_UNITS;

pub(super) struct PermissionsSeed<'a> {
    pub(super) session: Option<&'a str>,
}

impl<'de, 'a> DeserializeSeed<'de> for PermissionsSeed<'a> {
    type Value = PermissionList;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        deserializer.deserialize_any(EnvelopeVisitor {
            session: self.session,
        })
    }
}

struct EnvelopeVisitor<'a> {
    session: Option<&'a str>,
}

impl<'de, 'a> Visitor<'de> for EnvelopeVisitor<'a> {
    type Value = PermissionList;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("pending permissions envelope")
    }

    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut data = None;
        while let Some(key) = map.next_key::<String>()? {
            if key == "data" {
                data = Some(map.next_value_seed(PermissionListSeed {
                    session: self.session,
                })?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        data.ok_or_else(|| DeError::custom("invalid pending permissions"))
    }
}

pub(super) struct PermissionListSeed<'a> {
    pub(super) session: Option<&'a str>,
}

impl<'de, 'a> DeserializeSeed<'de> for PermissionListSeed<'a> {
    type Value = PermissionList;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Self::Value, D::Error> {
        deserializer.deserialize_any(PermissionListVisitor {
            session: self.session,
        })
    }
}

struct PermissionListVisitor<'a> {
    session: Option<&'a str>,
}

impl<'de, 'a> Visitor<'de> for PermissionListVisitor<'a> {
    type Value = PermissionList;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("pending permissions array")
    }

    fn visit_seq<A: SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut out: Vec<Permission> = Vec::new();
        let mut truncated = false;
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut diff_budget = MAX_RETAINED_DIFF_BYTES;
        while let Some(outcome) = seq.next_element_seed(PermissionRowSeed {
            session: self.session,
            cap_reached: out.len() >= MAX_PERMISSIONS,
            diff_budget: diff_budget.max(SINGLE_PAGE_BYTES),
        })? {
            match outcome {
                RowOutcome::Skip => {}
                RowOutcome::IdOnly(id) => {
                    if let Some(&existing) = seen.get(&id) {
                        out[existing].supported = false;
                    } else {
                        truncated = true;
                    }
                }
                RowOutcome::Entry(permission) => {
                    if let Some(&existing) = seen.get(&permission.id) {
                        out[existing].supported = false;
                        continue;
                    }
                    if let Some(PermissionDiff::Source { text, .. }) = &permission.diff {
                        diff_budget = diff_budget.saturating_sub(text.len());
                    }
                    seen.insert(permission.id.clone(), out.len());
                    out.push(*permission);
                }
            }
        }
        Ok(PermissionList {
            rows: out,
            truncated,
        })
    }
}

pub(super) struct DetailEnvelope<'a> {
    pub(super) session: &'a str,
}

impl<'de> DeserializeSeed<'de> for DetailEnvelope<'_> {
    type Value = RowOutcome;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<RowOutcome, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for DetailEnvelope<'_> {
    type Value = RowOutcome;
    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("pending permission envelope")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<RowOutcome, A::Error> {
        let mut row = None;
        while let Some(key) = map.next_key::<String>()? {
            if key == "data" && row.is_none() {
                row = Some(map.next_value_seed(PermissionRowSeed {
                    session: Some(self.session),
                    cap_reached: false,
                    diff_budget: STREAM_MAX_BYTES,
                })?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        row.ok_or_else(|| DeError::custom("missing permission data"))
    }
}
