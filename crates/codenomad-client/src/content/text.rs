use super::Part;
use crate::history::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextProvenance {
    Live,
    Partial,
    Closed,
}

pub(crate) const LIVE_TEXT_BUDGET: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub part_index: Option<usize>,
    pub text_run_ordinal: Option<usize>,
    pub text: String,
    pub provenance: TextProvenance,
    pub(crate) bounded: bool,
    /// An unnumbered delta or end now belongs to a later, missing fragment.
    pub(crate) missing_next: bool,
    /// Only the empty fragment following a truncated user body carries its original digest.
    pub(crate) user_digest: Option<[u8; 32]>,
}

impl Text {
    pub fn new(part_index: Option<usize>, text: String, provenance: TextProvenance) -> Self {
        Self {
            part_index,
            text_run_ordinal: None,
            text,
            provenance,
            bounded: false,
            missing_next: false,
            user_digest: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextEvent {
    Start {
        ordinal: Option<usize>,
    },
    Delta {
        ordinal: Option<usize>,
        text: String,
    },
    End {
        ordinal: Option<usize>,
        text: String,
    },
}

impl TextEvent {
    pub fn ordinal(&self) -> Option<usize> {
        match self {
            Self::Start { ordinal } | Self::Delta { ordinal, .. } | Self::End { ordinal, .. } => {
                *ordinal
            }
        }
    }

    pub fn is_end(&self) -> bool {
        matches!(self, Self::End { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFit {
    Applied,
    Drop,
    Repair,
    Settlement,
}

pub fn text_body(parts: &[Part]) -> String {
    let (mut len, mut count) = (0usize, 0usize);
    for part in parts {
        if let Part::Text(t) = part {
            len = len.saturating_add(t.text.len());
            count += 1;
        }
    }
    if count == 0 {
        return String::new();
    }
    let mut out = String::with_capacity(len.saturating_add(count - 1));
    let mut first = true;
    for part in parts {
        if let Part::Text(t) = part {
            if !first {
                out.push('\n');
            }
            out.push_str(&t.text);
            first = false;
        }
    }
    out
}

pub(super) fn mark_missing_start(parts: &mut [Part]) {
    if let Some(Part::Text(previous)) = parts.iter_mut().rfind(|p| matches!(p, Part::Text(_))) {
        previous.missing_next = true;
    }
}

/// Apply the native fragment identity, then derive the display body from those same parts.
pub fn apply_text(row: &mut crate::Message, event: &TextEvent) -> Result<TextFit> {
    if row.role != "assistant" {
        return Ok(TextFit::Repair);
    }
    if row.completed && (!event.is_end() || event.ordinal().is_none()) {
        return Ok(TextFit::Drop);
    }
    let started = matches!(event, TextEvent::Start { .. });
    let ordinal = event.ordinal();
    if ordinal.is_some_and(|o| o >= 1000) {
        return Err("text ordinal bound reached".into());
    }
    let mut count = 0usize;
    let mut total_text_bytes = 0usize;
    let mut target_index = None;
    let mut last_text_index = None;
    for (i, part) in row.parts.iter().enumerate() {
        if let Part::Text(t) = part {
            if ordinal == Some(count) {
                target_index = Some(i);
            }
            last_text_index = Some(i);
            total_text_bytes = total_text_bytes.saturating_add(t.text.len());
            count += 1;
        }
    }
    if let Some(o) = ordinal {
        let expected = if started { o } else { o + 1 };
        if count > expected {
            return Ok(TextFit::Drop);
        }
        if count < expected {
            return Ok(TextFit::Repair);
        }
    }
    let expected_body_len = total_text_bytes.saturating_add(count.saturating_sub(1));
    if started {
        if row.display_parts().len() >= 1000 {
            mark_missing_start(&mut row.parts);
            return Ok(TextFit::Repair);
        }
        let exhausted = row.body.len().saturating_add(usize::from(count > 0)) > LIVE_TEXT_BUDGET;
        row.append_fragment(Part::Text(Text::new(
            None,
            String::new(),
            if exhausted {
                TextProvenance::Partial
            } else {
                TextProvenance::Live
            },
        )));
        if count == 0 && row.body.is_empty() {
            // Empty first part leaves empty body unchanged.
        } else if count > 0 && row.body.len() == expected_body_len {
            row.body.push('\n');
        } else {
            row.body = text_body(&row.parts);
        }
        return Ok(if exhausted {
            TextFit::Settlement
        } else {
            TextFit::Applied
        });
    }
    let Some(index) = (if ordinal.is_some() {
        target_index
    } else {
        last_text_index
    }) else {
        return Ok(TextFit::Repair);
    };
    let is_last_text = last_text_index == Some(index);
    let old_part_len = match &row.parts[index] {
        Part::Text(t) if ordinal.is_none() && t.missing_next => {
            return Ok(if event.is_end() {
                TextFit::Repair
            } else {
                TextFit::Drop
            });
        }
        Part::Text(t) => t.text.len(),
        _ => unreachable!(),
    };
    let other_bytes = total_text_bytes.saturating_sub(old_part_len);
    let fragment_budget =
        LIVE_TEXT_BUDGET.saturating_sub(other_bytes.saturating_add(count.saturating_sub(1)));
    let mut fit = TextFit::Applied;
    match event {
        TextEvent::Delta { text, .. } => {
            let Part::Text(prior) = &mut row.parts[index] else {
                unreachable!()
            };
            if prior.bounded || prior.provenance == TextProvenance::Closed {
                return Ok(TextFit::Drop);
            }
            if ordinal.is_some() && prior.provenance == TextProvenance::Partial {
                fit = TextFit::Settlement;
            }
            let room = fragment_budget.saturating_sub(old_part_len);
            let added = if text.len() > room {
                let cut = text.floor_char_boundary(room);
                fit = TextFit::Settlement;
                prior.provenance = TextProvenance::Partial;
                prior.bounded = true;
                &text[..cut]
            } else if text.is_empty() && prior.provenance == TextProvenance::Partial {
                prior.provenance = TextProvenance::Partial;
                prior.bounded = false;
                ""
            } else {
                prior.provenance = TextProvenance::Live;
                prior.bounded = false;
                text.as_str()
            };
            prior.text.push_str(added);
            if is_last_text && row.body.len() == expected_body_len {
                row.body.push_str(added);
            } else {
                row.body = text_body(&row.parts);
            }
            return Ok(fit);
        }
        TextEvent::End { text, .. } => {
            let Part::Text(prior) = &mut row.parts[index] else {
                unreachable!()
            };
            if text.len() > fragment_budget {
                let cut = text.floor_char_boundary(fragment_budget);
                if prior.provenance == TextProvenance::Closed && prior.text == *text {
                    prior.bounded = false;
                } else if prior.text.len() > cut && text.starts_with(&prior.text) {
                    fit = TextFit::Settlement;
                    prior.provenance = TextProvenance::Partial;
                    prior.bounded = true;
                } else {
                    fit = TextFit::Settlement;
                    prior.text.clear();
                    prior.text.push_str(&text[..cut]);
                    prior.provenance = TextProvenance::Partial;
                    prior.bounded = true;
                }
            } else {
                if prior.text != *text {
                    prior.text.clear();
                    prior.text.push_str(text);
                }
                prior.provenance = TextProvenance::Closed;
                prior.bounded = false;
            }
            row.body = text_body(&row.parts);
            return Ok(fit);
        }
        TextEvent::Start { .. } => unreachable!(),
    }
}
