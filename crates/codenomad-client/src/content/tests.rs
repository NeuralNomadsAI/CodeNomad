use super::{
    Part, ReasoningEvent, TextEvent, TextFit, Usage, apply_text, bytes, decode, decode_bounded,
    part_bytes, reasoning, tool_live,
};
use serde_json::Value;
use std::{mem::size_of, sync::Arc};

#[test]
fn projected_usage_keeps_named_file_boundaries_outside_the_display_slots() {
    use serde_json::json;
    for (name, boundary) in [("notes.txt", Some((1, 1))), ("", None)] {
        let row = json!({
            "type":"assistant","time":{"completed":2},"content":[
                {"type":"text","text":"a"},{"type":"file","name":name},{"type":"text","text":"b"}
            ],"priorTurnUsage":{"tokens":{"input":120}}
        });
        for parts in [decode(&row).unwrap(), decode_bounded(&row, 4096).unwrap()] {
            assert!(matches!(parts.as_slice(),
                [Part::Text(_), Part::Text(t), Part::PriorUsage(p)]
                if t.part_index == Some(2) && p.named_file_bounds == boundary));
        }
    }
}

#[test]
fn usage_leaves_the_thousandth_fragment_available_to_each_stream() {
    use serde_json::json;
    let row = crate::history::decode_message(&json!({
        "id":"a","type":"assistant","content":vec![json!({"type":"text","text":"x"});999],
        "priorTurnUsage":{"tokens":{"input":120}}
    }))
    .unwrap();
    let mut text = row.clone();
    let mut thought = row.clone();
    let mut tool = row;
    let start = TextEvent::Start { ordinal: None };
    assert_eq!(apply_text(&mut text, &start).unwrap(), TextFit::Applied);
    assert_eq!(
        reasoning::apply_with_window_reasoning(
            &mut thought,
            0,
            &ReasoningEvent::Start { ordinal: 0, at: 1 }
        ),
        TextFit::Applied
    );
    let mut totals = crate::history::RowTotals::of_rows(&[Arc::new(tool.clone())]);
    tool_live::apply_at_checked(
        &mut tool,
        &mut totals,
        "session.tool.input.started",
        &json!({"id":"read","name":"read"}),
        None,
    );
    for mut row in [text, thought, tool] {
        assert_eq!(row.display_parts().len(), 1000);
        assert!(matches!(row.parts.last(), Some(Part::PriorUsage(p)) if p.input == 120));
        assert_eq!(apply_text(&mut row, &start).unwrap(), TextFit::Repair);
    }
}

#[test]
fn gap_only_provenance_fits_both_decoders_without_becoming_a_turn_total() {
    let source = "a".repeat(256);
    let row = serde_json::json!({
        "type":"assistant","time":{"completed":1},"content":[{"type":"text","text":"ok"}],
        "priorGapAfter":source,"priorGapUsage":{"tokens":{"input":7},"cost":0.125}
    });
    let budget = 2 * size_of::<Part>() + source.len() + 2;
    let parts = decode_bounded(&row, budget).unwrap();
    assert_eq!(parts, decode(&row).unwrap());
    assert_eq!(bytes(&parts), budget);
    assert_eq!(part_bytes(&parts).bytes, budget);
    assert!(matches!(parts.last(), Some(Part::PriorUsage(p))
        if !p.prior_turn_complete && p.prior == Usage::default()
        && p.prior_gap.as_ref().is_some_and(|(id, usage)| id.as_ref() == source && usage.input == 7)));
    assert!(bytes(&decode_bounded(&row, budget - 1).unwrap()) < budget);
}

#[test]
fn both_decoders_keep_filtered_usage_within_the_resident_budget() {
    use serde_json::json;
    let mut row = json!({
        "type":"assistant","time":{"completed":2},"content":[{"type":"text","text":"\u{feff}"}],
        "priorTurnUsage":{"tokens":{"input":120}},"hiddenTechnicalAfter":1
    });
    let budget = 2 * size_of::<Part>() + 3;
    for (hint, expected) in [(json!(1), Some(1)), (json!(2), None), (json!(true), None)] {
        row["hiddenTechnicalAfter"] = hint;
        let parts = decode_bounded(&row, budget).unwrap();
        assert_eq!(parts, decode(&row).unwrap());
        assert!(bytes(&parts) <= budget);
        assert!(matches!(parts.last(), Some(Part::PriorUsage(p))
            if p.input == 120 && p.hidden_technical_after == expected));
    }
    row["hiddenTechnicalAfter"] = json!(1);
    row["time"]["completed"] = Value::Null;
    assert!(
        matches!(decode(&row).unwrap().last(), Some(Part::PriorUsage(p))
        if p.hidden_technical_after.is_none())
    );
    assert!(bytes(&decode_bounded(&row, budget - 1).unwrap()) < budget);
}
