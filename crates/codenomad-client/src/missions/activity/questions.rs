use serde_json::Value;
use sha2::{Digest, Sha256};

/// An exact pending native request, independent of the Mission that displays it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RequestIdentity {
    pub session_id: String,
    pub id: String,
    pub form: bool,
}

#[derive(Clone, Debug)]
pub struct MissionQuestion {
    pub request: RequestIdentity,
    pub actor_session_id: String,
    /// Direct coordinator child on the verified path to this request.
    pub coordinator_child: Option<String>,
    pub decision_tasks: Vec<String>,
}

/// The native Wayfinder gate binds each Form field by its trailing tag. Options,
/// other fields and tags that refer to a different mission cannot bind it.
pub(super) fn decision_tasks(mission: &str, fields: &[Value]) -> Vec<String> {
    let tags = |text| tags_in(text).map(str::to_owned).collect::<Vec<_>>();
    fields
        .iter()
        .filter_map(|field| {
            let question = field["description"].as_str()?.trim_end();
            let question_tags = tags(question);
            let tag = question_tags.last()?;
            if !question.ends_with(tag)
                || question_tags
                    .iter()
                    .chain(&tags(field["title"].as_str().unwrap_or_default()))
                    .any(|other| other != tag)
            {
                return None;
            }
            let (key, code) = tag
                .strip_prefix("[decision ")?
                .strip_suffix(']')?
                .split_once(' ')?;
            let hash = format!(
                "{:x}",
                Sha256::digest(format!("decision-question\0{mission}\0{key}"))
            );
            (code == &hash[..8]).then(|| key.to_owned())
        })
        .collect()
}

fn tags_in(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices("[decision ")
        .filter_map(|(start, prefix)| {
            let tail = &text[start + prefix.len()..];
            let (inner, _) = tail.split_once(']')?;
            let (key, code) = inner.split_once(' ')?;
            let mut bytes = key.bytes();
            if !(2..=64).contains(&key.len())
                || !bytes
                    .next()
                    .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                || !bytes
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
                || code.len() != 8
                || !code
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return None;
            }
            Some(&text[start..start + prefix.len() + inner.len() + 1])
        })
}
