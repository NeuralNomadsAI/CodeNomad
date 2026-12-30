use super::{Part, TextFit, TextProvenance};
use crate::Message;
use serde_json::Value;

/// A native reasoning fragment, identified by its ordinal within the assistant step.
#[derive(Clone, Debug, PartialEq)]
pub struct Reasoning {
    pub part_index: Option<usize>,
    pub run_ordinal: Option<usize>,
    pub ordinal: usize,
    pub text: String,
    pub units: usize,
    pub retained_units: usize,
    pub provenance: TextProvenance,
    pub bounded: bool,
    pub created: Option<u64>,
    pub completed: Option<u64>,
}

#[derive(Debug)]
pub enum ReasoningEvent {
    Start {
        ordinal: usize,
        at: u64,
    },
    Delta {
        ordinal: usize,
        text: String,
    },
    End {
        ordinal: usize,
        at: u64,
        text: String,
    },
}

pub fn apply_window(rows: &mut [crate::history::Row], id: &str, event: &ReasoningEvent) -> TextFit {
    let Some(index) = rows.iter().rposition(|row| row.id == id) else {
        return TextFit::Repair;
    };
    let total_reasoning: usize = rows
        .iter()
        .map(|row| super::reasoning_bytes(&row.parts))
        .sum();
    apply_with_window_reasoning(
        std::sync::Arc::make_mut(&mut rows[index]),
        total_reasoning,
        event,
    )
}

impl Reasoning {
    pub fn visible(&self) -> bool {
        self.units > self.retained_units || !self.text.trim().is_empty()
    }
}

pub(crate) fn apply_with_window_reasoning(
    row: &mut Message,
    window_reasoning: usize,
    event: &ReasoningEvent,
) -> TextFit {
    apply_inner(row, event, Some(window_reasoning), None)
}

#[cfg(test)]
fn apply(row: &mut Message, event: &ReasoningEvent, capacity: usize) -> TextFit {
    apply_inner(row, event, None, Some(capacity))
}

fn apply_inner(
    row: &mut Message,
    event: &ReasoningEvent,
    window_reasoning: Option<usize>,
    explicit_capacity: Option<usize>,
) -> TextFit {
    if row.role != "assistant" || row.completed {
        return TextFit::Drop;
    }
    let ordinal = match event {
        ReasoningEvent::Start { ordinal, .. }
        | ReasoningEvent::Delta { ordinal, .. }
        | ReasoningEvent::End { ordinal, .. } => *ordinal,
    };
    let mut count = 0usize;
    let mut row_bytes = 0usize;
    let mut other_bytes = 0usize;
    let mut target_idx = None;
    for (i, part) in row.parts.iter().enumerate() {
        if let Part::Reasoning(p) = part {
            count += 1;
            let len = p.text.len();
            row_bytes = row_bytes.saturating_add(len);
            if p.ordinal == ordinal {
                target_idx = Some(i);
            } else {
                other_bytes = other_bytes.saturating_add(len);
            }
        }
    }
    if let ReasoningEvent::Start { at, .. } = event {
        return if ordinal < count {
            TextFit::Drop
        } else if ordinal != count || row.display_parts().len() >= 1000 {
            TextFit::Repair
        } else {
            row.append_fragment(Part::Reasoning(Reasoning {
                part_index: None,
                run_ordinal: None,
                ordinal,
                text: String::new(),
                units: 0,
                retained_units: 0,
                provenance: TextProvenance::Live,
                bounded: false,
                created: Some(*at),
                completed: None,
            }));
            TextFit::Applied
        };
    }
    if ordinal.saturating_add(1) < count {
        return TextFit::Drop;
    }
    let Some(target_idx) = target_idx else {
        return TextFit::Repair;
    };
    let capacity = match explicit_capacity {
        Some(cap) => cap,
        None => {
            let outside = window_reasoning
                .unwrap_or(row_bytes)
                .saturating_sub(row_bytes);
            crate::history::WINDOW_BYTES
                .saturating_sub(outside)
                .min(crate::history::MAX_BYTES.max(row_bytes))
        }
    };
    let budget = capacity.saturating_sub(other_bytes);
    let Part::Reasoning(part) = &mut row.parts[target_idx] else {
        unreachable!()
    };
    if part.provenance == TextProvenance::Closed {
        return TextFit::Drop;
    }
    match event {
        ReasoningEvent::Delta { text, .. } => {
            if part.bounded {
                return TextFit::Drop;
            }
            let delta_units = utf16_units(text);
            if part.retained_units == part.units {
                let cut = text
                    .floor_char_boundary(text.len().min(budget.saturating_sub(part.text.len())));
                part.retained_units += if cut == text.len() {
                    delta_units
                } else {
                    utf16_units(&text[..cut])
                };
                part.text.push_str(&text[..cut]);
            }
            part.units = part.units.saturating_add(delta_units);
        }
        ReasoningEvent::End { at, text, .. } => {
            let cut = text.floor_char_boundary(text.len().min(budget));
            part.text.clear();
            part.text.push_str(&text[..cut]);
            let total_units = utf16_units(text);
            part.retained_units = if cut == text.len() {
                total_units
            } else {
                utf16_units(&part.text)
            };
            part.units = total_units;
            part.completed = Some(*at);
            part.provenance = TextProvenance::Closed;
            part.bounded = false;
        }
        _ => return TextFit::Repair,
    }
    TextFit::Applied
}

fn utf16_units(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.encode_utf16().count()
    }
}

pub(super) fn decode(part: &Value, ordinal: usize, index: usize, row_completed: bool) -> Reasoning {
    let created = part["time"]["created"].as_u64();
    let completed = part["time"]["completed"].as_u64();
    let text = part["text"].as_str().unwrap_or_default();
    let units = utf16_units(text);
    let run_ordinal = part
        .get("reasoningRunOrdinal")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok());
    Reasoning {
        part_index: Some(index),
        run_ordinal,
        ordinal,
        text: text.into(),
        units,
        retained_units: units,
        provenance: if row_completed || completed.is_some() {
            TextProvenance::Closed
        } else if text.is_empty() {
            TextProvenance::Live
        } else {
            TextProvenance::Partial
        },
        bounded: false,
        created,
        completed,
    }
}

#[cfg(test)]
#[test]
fn decoded_window_keeps_reasoning_ordinals_separate_from_prose() {
    use serde_json::json;

    let page = crate::history::decode(json!({"status":"window","latest":true,"messages":[
        {"id":"step","type":"assistant","content":[
            {"type":"reasoning","text":""},
            {"type":"text","text":"Visible reply"},
            {"type":"reasoning","text":"Working","native":{},"time":{"created":25}},
            {"type":"reasoning","text":"Settled","time":{"created":30,"completed":50}}
        ]}
    ]}))
    .unwrap();
    let row = &page.rows[0];
    assert_eq!(row.body, "Visible reply");
    let [
        Part::Reasoning(first),
        Part::Text(_),
        Part::Reasoning(working),
        Part::Reasoning(settled),
    ] = row.parts.as_slice()
    else {
        panic!("native order")
    };
    assert_eq!([first.ordinal, working.ordinal, settled.ordinal], [0, 1, 2]);
    assert_eq!(working.provenance, TextProvenance::Partial);
    assert_eq!(settled.provenance, TextProvenance::Closed);
    assert_eq!((settled.created, settled.completed), (Some(30), Some(50)));
}

#[cfg(test)]
#[test]
fn live_reasoning_keeps_the_same_ordinal_until_the_authoritative_end() {
    use crate::transport::Event;
    use serde_json::json;
    let mut row = crate::history::decode_message(&json!({"id":"step","type":"assistant"})).unwrap();
    row.body = "Reply".into();
    let decode = |kind, extra| {
        let mut native = json!({"type":kind,"created":100,"data":extra});
        native["data"]["assistantMessageID"] = json!("step");
        let Some(Event::Reasoning(_, event)) = crate::wire::decode_native(&native) else {
            panic!("native reasoning event");
        };
        event
    };
    let start = decode("session.reasoning.started", json!({"ordinal":0}));
    let delta = decode(
        "session.reasoning.delta",
        json!({"ordinal":0,"delta":"Preview"}),
    );
    let end = decode(
        "session.reasoning.ended",
        json!({"ordinal":0,"text":"Final thought"}),
    );
    assert_eq!(apply(&mut row, &delta, 1024), TextFit::Repair);
    assert_eq!(apply(&mut row, &start, 1024), TextFit::Applied);
    assert_eq!(apply(&mut row, &start, 1024), TextFit::Drop);
    assert_eq!(apply(&mut row, &delta, 1024), TextFit::Applied);
    assert_eq!(apply(&mut row, &end, 1024), TextFit::Applied);
    assert_eq!(apply(&mut row, &delta, 1024), TextFit::Drop);
    assert_eq!(row.body, "Reply");
    assert!(
        matches!(&row.parts[..], [Part::Reasoning(r)] if r.ordinal == 0 && r.text == "Final thought" && r.provenance == TextProvenance::Closed)
    );
}

#[cfg(test)]
#[test]
fn live_reasoning_grows_past_256_kib_and_counts_unretained_units() {
    use serde_json::json;
    let mut row = crate::history::decode_message(&json!({"id":"step","type":"assistant"})).unwrap();
    let capacity = 320 * 1024 + 1;
    assert_eq!(
        apply(
            &mut row,
            &ReasoningEvent::Start { ordinal: 0, at: 1 },
            capacity
        ),
        TextFit::Applied
    );
    for text in [
        "a".repeat(256 * 1024),
        "b".repeat(64 * 1024),
        "🦀".into(),
        "c".into(),
    ] {
        assert_eq!(
            apply(
                &mut row,
                &ReasoningEvent::Delta { ordinal: 0, text },
                capacity
            ),
            TextFit::Applied
        );
    }
    assert!(matches!(&row.parts[..], [Part::Reasoning(part)]
        if part.text.len() == 320 * 1024 && part.units == 320 * 1024 + 3));
}

#[cfg(test)]
#[test]
fn utf16_units_fast_path_matches_ascii_bmp_and_surrogate_pairs() {
    use serde_json::json;
    assert_eq!(utf16_units("hello"), 5);
    assert_eq!(utf16_units("été"), 3);
    assert_eq!(utf16_units("a🦀é"), 4);

    for (text, expected) in [("hello", 5), ("été", 3), ("a🦀é", 4)] {
        let part = decode(&json!({"text": text}), 0, 0, false);
        assert_eq!(part.units, expected);
        assert_eq!(part.retained_units, expected);
    }

    let mut row = crate::history::decode_message(&json!({"id":"step","type":"assistant"})).unwrap();
    assert_eq!(
        apply(&mut row, &ReasoningEvent::Start { ordinal: 0, at: 1 }, 5),
        TextFit::Applied
    );
    assert_eq!(
        apply(
            &mut row,
            &ReasoningEvent::Delta {
                ordinal: 0,
                text: "a🦀é".into()
            },
            5
        ),
        TextFit::Applied
    );
    assert!(matches!(
        &row.parts[..],
        [Part::Reasoning(part)]
            if part.text == "a🦀" && part.retained_units == 3 && part.units == 4
    ));
    assert_eq!(
        apply(
            &mut row,
            &ReasoningEvent::End {
                ordinal: 0,
                at: 2,
                text: "a🦀é".into()
            },
            5
        ),
        TextFit::Applied
    );
    assert!(matches!(
        &row.parts[..],
        [Part::Reasoning(part)]
            if part.text == "a🦀"
                && part.retained_units == 3
                && part.units == 4
                && part.provenance == TextProvenance::Closed
    ));
}
