use super::*;
use crate::{Message, Phase, content, history, init};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_theme_codenomad::layout::Layout;
use serde_json::{Value, json};

#[test]
fn audit_chat_filtered_reasoning_keeps_the_native_response_usage_boundary() {
    check_filtered_reasoning_usage("Thinking", 1, 30);
}

#[test]
fn audit_chat_filtered_empty_reasoning_keeps_the_native_response_usage_boundary() {
    check_filtered_reasoning_usage("", 0, 150);
}

fn check_filtered_reasoning_usage(reasoning: &str, run: usize, expected: u64) {
    let mut s = init();
    let prior = json!({
        "id":"prior","type":"assistant","time":{"completed":1},"tokens":{"input":120},
        "content":[{"type":"tool","id":"read","name":"read","state":{"status":"completed"}}]
    });
    let mut answer = json!({
        "id":"answer","type":"assistant","time":{"completed":2},"tokens":{"input":30},
        "content":[{"type":"text","text":"Earlier"},{"type":"reasoning","text":reasoning},
                   {"type":"text","text":"Final"}]
    });
    s.messages = vec![
        history::decode_message(&prior).unwrap().into(),
        history::decode_message(&answer).unwrap().into(),
    ];
    assert_eq!(response_total(&s, 1, 2).unwrap().input, expected);
    answer["content"] = json!([
        {"type":"text","text":"Earlier"},
        {"type":"text","text":"Final","partIndex":2,"textRunOrdinal":run}
    ]);
    s.messages[1] = history::decode_message(&answer).unwrap().into();
    assert_eq!(response_total(&s, 1, 1).unwrap().input, expected);
}

#[test]
fn filtered_usage_requires_an_answer_in_an_earlier_visual_run() {
    let mut s = init();
    let mut answer = json!({
        "id":"answer","type":"assistant","time":{"completed":2},
        "tokens":{"input":30,"output":2},"cost":0.25,
        "priorTurnUsage":{"tokens":{"input":120,"output":7,"cache":{"read":11}},"cost":0.5}
    });
    let blank = json!({"type":"text","text":"\u{feff}"});
    let first = json!({"type":"text","text":"First"});
    let last = json!({"type":"text","text":"Final","partIndex":2,"textRunOrdinal":1});
    let later = json!({"type":"text","text":"Final","partIndex":4,"textRunOrdinal":2});
    let visible_tool =
        json!({"type":"tool","id":"read","name":"read","state":{"status":"completed"}});
    let middle = |text: &str| json!({"type":"text","text":text,"partIndex":2,"textRunOrdinal":1});
    let same_run = json!({"type":"text","text":"Final","partIndex":4,"textRunOrdinal":1});
    let own = Usage::decode(&answer).unwrap();
    let full = own.plus(Usage::decode(&answer["priorTurnUsage"]).unwrap());
    for (parts, expected) in [
        (json!([blank, last]), full),
        (json!([first, last]), own),
        (json!([blank, middle(" \u{feff}\u{a0}"), later]), full),
        (json!([blank, middle("Earlier"), later]), own),
        (json!([blank, visible_tool, first, same_run]), full),
        (json!([blank, visible_tool, first, later]), own),
    ] {
        answer["content"] = parts;
        s.messages = vec![history::decode_message(&answer).unwrap().into()];
        let end = last_text(&s.messages[0]).unwrap();
        assert_eq!(response_total(&s, 0, end), Some(expected), "{answer}");
    }
}

#[test]
fn filtered_steps_keep_their_own_usage_separate_from_skipped_rows() {
    let s = init();
    let answer = json!({
        "id":"answer","type":"assistant","time":{"completed":3},
        "tokens":{"input":10,"output":1},"cost":0.25,"content":[{"type":"text","text":"Final"}]
    });
    let mut step = json!({
        "id":"step","type":"assistant","time":{"completed":2},
        "tokens":{"input":30,"output":3,"reasoning":2,"cache":{"read":3,"write":4}},"cost":0.25,
        "priorTurnUsage":{"tokens":{"input":120,"output":12,"reasoning":7,"cache":{"read":11,"write":13}},"cost":0.5}
    });
    let last = Usage::decode(&answer).unwrap();
    let own = last.plus(Usage::decode(&step).unwrap());
    let prior = Usage::decode(&step["priorTurnUsage"]).unwrap();
    let blank = json!({"type":"text","text":"\u{85}\u{feff}\u{3000}"});
    let first = json!({"type":"text","text":"First"});
    let tool = json!({"type":"tool","id":"read","name":"read","state":{"status":"completed"}});
    for (parts, after, expected) in [
        (vec![blank.clone()], None, last.plus(prior)),
        (vec![blank.clone()], Some(1), own.plus(prior)),
        (vec![tool, blank.clone()], Some(2), own.plus(prior)),
        (vec![first.clone()], Some(1), own),
        (vec![first], None, last),
        (vec![blank.clone(); 1000], Some(0), own.plus(prior)),
        (vec![blank.clone(); 1001], Some(0), last),
        (vec![blank; 1001], Some(1001), own),
    ] {
        step["content"] = Value::Array(parts);
        step["hiddenTechnicalAfter"] = json!(after);
        let rows = history::decode(json!({
            "status":"window","latest":true,"messages":[step,answer]
        }))
        .unwrap()
        .rows;
        assert_eq!(response_total_in(&s, &rows, 1, 0), Some(expected));
    }
}

#[test]
fn assistant_files_bound_usage_without_splitting_text_markers() {
    let s = init();
    let tool = json!({"type":"tool","id":"read","name":"read","state":{"status":"completed"}});
    let first = json!({"id":"first","type":"assistant","time":{"completed":1},
        "tokens":{"input":120},"content":[tool]});
    let answer = json!({"id":"answer","type":"assistant","time":{"completed":3},
        "tokens":{"input":10},"cost":0.25,"content":[{"type":"text","text":"Final"}]});
    let file = json!({"type":"file","name":"notes.txt"});
    let unnamed = json!({"type":"file","name":""});
    for (parts, filtered, expected) in [
        (json!([file, tool]), false, 40),
        (json!([file]), true, 40),
        (json!([tool, file]), false, 10),
        (json!([unnamed, tool]), false, 160),
        (json!([unnamed]), true, 160),
    ] {
        let mut step = json!({"id":"step","type":"assistant","time":{"completed":2},
            "tokens":{"input":30},"content":parts});
        let messages = if filtered {
            step["priorTurnUsage"] = json!({"tokens":{"input":120}});
            step["hiddenTechnicalAfter"] = json!(0);
            json!([step, answer])
        } else {
            json!([first, step, answer])
        };
        let rows = history::decode(json!({"status":"window","latest":true,"messages":messages}))
            .unwrap()
            .rows;
        let total = response_total_in(&s, &rows, rows.len() - 1, 0).unwrap();
        assert_eq!(total.input, expected);
    }
    let step = json!({"id":"step","type":"assistant","time":{"completed":2},
        "cost":0.25,"content":[tool]});
    let rows = history::decode(json!({"status":"window","latest":true,"messages":[step,answer]}))
        .unwrap()
        .rows;
    assert_eq!(response_total_in(&s, &rows, 1, 0).unwrap().cost, 0.5);
}

#[test]
fn restored_overlap_counts_only_the_uncovered_technical_steps() {
    let s = init();
    let step = json!({"id":"m104","type":"assistant","time":{"completed":1},
        "tokens":{"input":30,"output":3,"cache":{"read":4}},"cost":0.25,
        "content":[{"type":"text","text":"Earlier"},{"type":"tool","id":"read","name":"read","state":{"status":"completed"}}]});
    let answer = json!({"id":"m105","type":"assistant","time":{"completed":2},
        "tokens":{"input":10},"cost":0.1,"content":[{"type":"text","text":"Final"}]});
    let left = history::decode(json!({"status":"window","latest":false,
        "newer":{"kind":"after","messageID":"m105"},"messages":[step,answer]}))
    .unwrap();
    let expected = Usage::decode(&answer)
        .unwrap()
        .plus(Usage::decode(&step).unwrap());
    for complete in [true, false] {
        let mut overlap = answer.clone();
        if complete {
            overlap["priorTurnUsage"] = json!({"tokens":step["tokens"],"cost":step["cost"]});
            overlap["priorTurnComplete"] = json!(true);
        } else {
            overlap["priorTurnUsage"] = json!({"tokens":{"input":7},"cost":0.125});
        }
        let right = history::decode(json!({"status":"window","latest":true,"messages":[
            overlap,{"id":"m106","type":"user","text":"Next"}
        ]}))
        .unwrap();
        let joined = history::join(&left.rows, &right.rows).unwrap();
        let total = response_total_in(&s, &joined, 1, 0).unwrap();
        if complete {
            assert_eq!(total, expected);
        } else {
            let gap = Usage::decode(&overlap["priorTurnUsage"]).unwrap();
            assert_eq!(total, expected.plus(gap));
        }
    }
}

#[test]
fn restored_overlap_respects_the_local_omission_until_revealed() {
    let blank = json!({"type":"text","text":""});
    let mut parts = vec![blank; 1001];
    parts[0]["text"] = json!("Earlier");
    parts[500] = json!({"type":"tool","id":"read","name":"read","state":{"status":"completed"}});
    for (role, gap) in [
        ("system", 0),
        ("system", 7),
        ("synthetic", 0),
        ("synthetic", 7),
    ] {
        let mut s = init();
        let mut answer = json!({"id":"m105","type":"assistant","time":{"completed":2},
            "tokens":{"input":10},"cost":0.1,"content":[{"type":"text","text":"Final"}]});
        if gap != 0 {
            answer["priorTurnUsage"] = json!({"tokens":{"input":gap}});
        }
        let step = json!({"id":"m104","type":"assistant","time":{"completed":1},
                          "content":parts,"tokens":{"input":30},"cost":0.25});
        let notices: Vec<_> = (0..16)
            .map(|n| json!({"id":format!("notice{n}"),"type":role,"text":"notice"}))
            .collect();
        let mut left = vec![step];
        left.extend_from_slice(&notices);
        let mut direct = left.clone();
        direct.push(answer.clone());
        answer["priorTurnUsage"] = json!({"tokens":{"input":30 + gap},"cost":0.25});
        answer["priorTurnComplete"] = json!(true);
        let mut right = notices;
        right.push(answer);
        let decode = |messages: &[Value]| {
            history::decode(json!({"status":"window","latest":true,"messages":messages}))
                .unwrap()
                .rows
        };
        let left = decode(&left);
        let direct = decode(&direct);
        let overlapping = history::join(&direct, &decode(&right)).unwrap();
        right.last_mut().unwrap()["priorGapAfter"] = json!("m104");
        right.last_mut().unwrap()["priorGapUsage"] = json!({"tokens":{"input":gap}});
        let right = decode(&right);
        let joined = history::join(&left, &right).unwrap();
        let total = |s: &State, rows: &[history::Row]| {
            let usage = response_total_in(s, rows, rows.len() - 1, 0).unwrap();
            (usage.input, usage.cost)
        };
        assert_eq!(total(&s, &right), (40 + gap, 0.35));
        for rows in [&direct, &overlapping, &joined] {
            assert_eq!(total(&s, rows), (10 + gap, 0.1));
        }
        super::super::actions::Display::reveal_next(&mut s, "parts-gap-m104");
        for rows in [&direct, &overlapping, &joined] {
            assert_eq!(total(&s, rows), (40 + gap, 0.35));
        }
    }
}

#[test]
fn a_filtered_gap_only_applies_after_its_own_predecessor() {
    let s = init();
    let step = json!({"id":"B","type":"assistant","time":{"completed":2},
        "tokens":{"input":30},"cost":0.25,"content":[{"type":"reasoning","text":""}]});
    let notice = json!({"id":"n","type":"system","text":"notice"});
    let decode = |rows: Value| {
        history::decode(json!({"status":"window","latest":true,"messages":rows}))
            .unwrap()
            .rows
    };
    let left = decode(json!([step, notice]));
    let mut answer = json!({"id":"C","type":"assistant","time":{"completed":3},
        "tokens":{"input":10},"cost":0.125,"content":[{"type":"text","text":"Final"}]});
    for (after, gap, cost) in [("A", 37, 0.75), ("B", 7, 0.5)] {
        answer["priorGapAfter"] = json!(after);
        answer["priorGapUsage"] = json!({"tokens":{"input":gap},"cost":cost});
        if after == "A" {
            // B is a forced anchor inside the gap; the complete total includes it.
            answer["priorTurnComplete"] = json!(true);
            answer["priorTurnUsage"] = answer["priorGapUsage"].clone();
        } else {
            // The scan reached its limit after proving just the B..C gap.
            answer["priorTurnComplete"] = Value::Null;
            answer["priorTurnUsage"] = Value::Null;
        }
        let right = decode(json!([notice, answer]));
        let standalone = response_total_in(&s, &right, 1, 0).unwrap();
        assert_eq!(standalone.input, if after == "A" { 47 } else { 10 });
        let joined = history::join(&left, &right).unwrap();
        let total = response_total_in(&s, &joined, 2, 0).unwrap();
        assert_eq!((total.input, total.cost), (47, 0.875));
    }
}

#[test]
fn a_forced_anchor_at_the_scan_cap_joins_only_proven_cursor_intervals() {
    let s = init();
    let decode = |rows: Value| {
        history::decode(json!({"status":"window","latest":true,"messages":rows}))
            .unwrap()
            .rows
    };
    let anchor = json!({"id":"B","type":"assistant","time":{"completed":1},
        "tokens":{"input":30},"content":[{"type":"reasoning","text":""}],
        "priorTurnUsage":{"tokens":{"input":16383}}});
    let notice = |id: &str, after: &str, input: u64| {
        json!({"id":id,"type":"system","text":"notice","priorGapAfter":after,
               "priorGapUsage":{"tokens":{"input":input},"cost":0.125}})
    };
    let first = notice("n119", "B", 0);
    let left = decode(json!([anchor, first]));
    let answer = |after: &str| {
        json!({"id":"C","type":"assistant","time":{"completed":2},
            "tokens":{"input":10},"content":[{"type":"text","text":"Final"}],
            "priorGapAfter":after,"priorGapUsage":{"tokens":{"input":7},"cost":0.25}})
    };
    let total = |rows: &[history::Row]| {
        let u = response_total_in(&s, rows, rows.len() - 1, 0).unwrap();
        (u.input, u.cost)
    };
    let right = decode(json!([first, answer("n119")]));
    assert_eq!(total(&right), (10, 0.0));
    assert_eq!(
        total(&history::join(&left, &right).unwrap()),
        (16430, 0.375)
    );
    let second = notice("n303", "n119", 4);
    let joined = history::join(&left, &decode(json!([first, second]))).unwrap();
    for (after, expected) in [("n303", (16434, 0.5)), ("unrelated", (16423, 0.0))] {
        let right = decode(json!([second, answer(after)]));
        assert_eq!(total(&history::join(&joined, &right).unwrap()), expected);
    }
}

#[test]
fn shared_answer_keeps_its_proven_gap_at_every_overlap_position() {
    let s = init();
    let decode = |rows: &[Value]| {
        history::decode(json!({"status":"window","latest":true,"messages":rows}))
            .unwrap()
            .rows
    };
    let anchor = json!({"id":"B","type":"assistant","time":{"completed":1},
        "tokens":{"input":30},"content":[{"type":"reasoning","text":""}],
        "priorTurnUsage":{"tokens":{"input":16383}}});
    let answer = json!({"id":"C","type":"assistant","time":{"completed":2},
        "tokens":{"input":10},"content":[{"type":"text","text":"Final"}]});
    let gap = json!({"tokens":{"input":7,"output":2,"reasoning":3,"cache":{"read":4,"write":5}},"cost":0.25});
    let expected = Usage::decode(&gap).unwrap().plus(Usage {
        input: 16423,
        ..Usage::default()
    });
    for offset in 0..16 {
        let mut overlap: Vec<_> = (0..16)
            .map(|n| json!({"id":format!("n{n}"),"type":"system","text":"notice"}))
            .collect();
        overlap[offset] = answer.clone();
        let mut left = vec![anchor.clone()];
        left.extend_from_slice(&overlap);
        left[offset + 1]["priorTurnUsage"] = gap.clone();
        overlap[offset]["content"][0]["text"] = json!("Updated");
        if offset % 2 == 0 {
            overlap[offset]["hiddenTechnicalAfter"] = json!(1);
        }
        overlap.push(json!({"id":"next","type":"system","text":"notice"}));
        let right = decode(&overlap);
        let joined = history::join(&decode(&left), &right).unwrap();
        assert_eq!(joined[offset + 1].body, "Updated");
        assert_eq!(
            response_total_in(&s, &joined, offset + 1, 0),
            Some(expected)
        );
        assert_eq!(response_total_in(&s, &right, offset, 0).unwrap().input, 10);
        assert_eq!(
            joined[offset + 1]
                .projection()
                .unwrap()
                .hidden_technical_after,
            (offset % 2 == 0).then_some(1)
        );
    }
}

#[test]
fn session_shell_starts_a_turn_but_assistant_shell_tools_do_not() {
    let s = init();
    for (role, expected) in [("shell", 17), ("user", 17), ("assistant", 47)] {
        let prior = json!({"id":"read","type":"assistant","time":{"completed":1},
            "tokens":{"input":30},"content":[{"type":"tool","id":"read","name":"read","state":{"status":"completed"}}]});
        let command = json!({"id":"command","type":role,"text":"echo ok","command":"echo ok",
            "status":"completed","time":{"completed":2},
            "content":[{"type":"tool","id":"bash","name":"bash","state":{"status":"completed"}}]});
        let answer = json!({"id":"answer","type":"assistant","time":{"completed":3},
            "tokens":{"input":10},"content":[{"type":"text","text":"Final"}],
            "priorTurnUsage":{"tokens":{"input":7}}});
        let left = history::decode(
            json!({"status":"window","latest":true,"messages":[prior,command,answer]}),
        )
        .unwrap();
        let mut fresh = answer.clone();
        fresh["priorTurnComplete"] = json!(true);
        fresh["priorTurnUsage"]["tokens"]["input"] = json!(expected - 10);
        let right =
            history::decode(json!({"status":"window","latest":true,"messages":[fresh]})).unwrap();
        let joined = history::join(&left.rows, &right.rows).unwrap();
        for rows in [&left.rows, &joined] {
            assert_eq!(response_total_in(&s, rows, 2, 0).unwrap().input, expected);
        }
    }
}

#[test]
fn files_in_the_final_block_do_not_erase_a_previous_file_boundary() {
    let s = init();
    let prior = json!({"id":"prior","type":"assistant","time":{"completed":1},
        "tokens":{"input":120},"cost":1.0,
        "content":[{"type":"tool","id":"first","name":"read","state":{"status":"completed"}}]});
    let file = json!({"type":"file","name":"a"});
    let tool = json!({"type":"tool","id":"t","name":"read","state":{"status":"completed"}});
    let last = json!({"type":"file","name":"b"});
    let text = json!({"type":"text","text":"Final"});
    for (parts, separated, expected) in [
        (json!([file, tool, last, text]), false, (30, 0.25)),
        (json!([file, last, text]), true, (30, 0.25)),
        (json!([tool, file, last, text]), false, (150, 1.25)),
    ] {
        let rows = history::decode(json!({"status":"window","latest":true,"messages":[prior,{
            "id":"step","type":"assistant","time":{"completed":2},"tokens":{"input":30},
            "cost":0.25,"content":parts,"separatedAnswer":separated
        }]}))
        .unwrap()
        .rows;
        let total = response_total_in(&s, &rows, 1, last_text(&rows[1]).unwrap()).unwrap();
        assert_eq!((total.input, total.cost), expected);
    }
}

#[test]
fn a_hidden_separator_after_a_file_starts_a_new_answer_without_a_new_marker() {
    let s = init();
    let prior = json!({"id":"prior","type":"assistant","time":{"completed":1},
        "tokens":{"input":120},"cost":1.0,
        "content":[{"type":"tool","id":"read","name":"read","state":{"status":"completed"}}]});
    let answer = json!({"id":"answer","type":"assistant","time":{"completed":2},
        "tokens":{"input":30},"cost":0.25,"separatedAnswer":true,
        "content":[{"type":"file","name":"notes.txt"},{"type":"text","text":"Final","partIndex":2,"textRunOrdinal":0}]});
    let expected = Usage::decode(&answer).unwrap();
    let mut skipped = answer.clone();
    skipped["priorTurnUsage"] = json!({"tokens":{"input":120},"cost":1.0});
    for messages in [json!([prior, answer]), json!([skipped])] {
        let rows = history::decode(json!({"status":"window","latest":true,"messages":messages}))
            .unwrap()
            .rows;
        assert_eq!(
            response_total_in(&s, &rows, rows.len() - 1, 0),
            Some(expected)
        );
    }
}

#[test]
fn notice_content_does_not_end_the_assistant_turn() {
    let s = init();
    for role in ["system", "compaction"] {
        let rows = history::decode(json!({"status":"window","latest":true,"messages":[
            {"id":"prior","type":"assistant","time":{"completed":1},"tokens":{"input":120},
             "content":[{"type":"tool","id":"read","name":"read","state":{"status":"completed"}}]},
            {"id":"notice","type":role,"content":[{"type":"text","text":"Notice"}]},
            {"id":"answer","type":"assistant","time":{"completed":3},"tokens":{"input":10},
             "content":[{"type":"text","text":"Final"}]}
        ]}))
        .unwrap()
        .rows;
        assert_eq!(response_total_in(&s, &rows, 2, 0).unwrap().input, 130);
    }
}

#[test]
fn hidden_tool_metadata_keeps_the_middle_fragment_visible_and_anchored() {
    let mut s = init();
    let mut content = vec![json!({"type":"text","text":""}); 1000];
    content[500]["text"] = json!("Middle");
    let row = history::decode_message(&json!({
        "id":"a","type":"assistant","time":{"completed":2},"content":content,
        "tokens":{"input":30},"hiddenTechnicalAfter":1000
    }))
    .unwrap();
    s.messages = vec![row.into()];
    assert!(super::super::transcript::paints_part(&s, 0, 500));
    let blocks = super::super::anchors::blocks(&s.messages[0], 0, false);
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].key, "fragment-a:500");
    assert_eq!(blocks[0].reveal, 0);
}

#[test]
fn error_metadata_leaves_the_middle_tool_at_the_display_limit() {
    let mut content = vec![json!({"type":"reasoning","text":""}); 1000];
    content[500] = json!({"type":"tool","id":"edit","name":"edit","state":{"status":"completed"}});
    let page = history::decode(json!({"status":"window","latest":true,"messages":[{
        "id":"a","type":"assistant","time":{"completed":2},"content":content,"error":{"message":"failed"}
    }]}))
    .unwrap();
    let blocks = super::super::anchors::blocks(&page.rows[0], 0, false);
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].part, Some(500));
    assert_eq!(blocks[0].marker.tool_name, Some("edit"));
}

#[test]
fn audit_chat_standalone_empty_reasoning_counts_like_filtered_prior_turn_usage() {
    let mut s = init();
    let prior = json!({
        "id":"prior","type":"assistant","time":{"completed":1},"tokens":{"input":120},
        "content":[{"type":"reasoning","text":""}]
    });
    let mut answer = json!({
        "id":"answer","type":"assistant","time":{"completed":2},"tokens":{"input":30},
        "content":[{"type":"text","text":"Final"}]
    });
    s.messages = vec![
        history::decode_message(&prior).unwrap().into(),
        history::decode_message(&answer).unwrap().into(),
    ];
    let unfiltered = response_total(&s, 1, 0).unwrap().input;
    answer["priorTurnUsage"] = json!({"tokens":{"input":120}});
    s.messages = vec![history::decode_message(&answer).unwrap().into()];
    let filtered = response_total(&s, 0, 0).unwrap().input;
    assert_eq!((unfiltered, filtered), (150, 150));
}

#[test]
fn audit_chat_empty_reasoning_after_prior_answer_does_not_carry_its_tokens_forward() {
    let mut s = init();
    let mut prior = json!({
        "id":"prior","type":"assistant","time":{"completed":1},"tokens":{"input":120},
        "content":[{"type":"text","text":"Earlier"},{"type":"reasoning","text":""}]
    });
    let answer = history::decode_message(&json!({
        "id":"answer","type":"assistant","time":{"completed":2},"tokens":{"input":30},
        "content":[{"type":"text","text":"Final"}]
    }))
    .unwrap();
    s.messages = vec![
        history::decode_message(&prior).unwrap().into(),
        answer.into(),
    ];
    let unfiltered = response_total(&s, 1, 0).unwrap().input;
    prior["content"].as_array_mut().unwrap().pop();
    s.messages[0] = history::decode_message(&prior).unwrap().into();
    let filtered = response_total(&s, 1, 0).unwrap().input;
    assert_eq!((unfiltered, filtered), (30, 30));
}

#[test]
fn token_line_counts_distinct_technical_rows_and_precedes_trailing_tools() {
    let row = |id: &str, input, content: Value| {
        history::decode_message(&json!({
            "id":id,"type":"assistant","time":{"completed":1},
            "tokens":{"input":input,"output":10,"reasoning":9,"cache":{"read":8,"write":7}},
            "cost":0.004, "content":content,
        }))
        .unwrap()
        .into()
    };
    let tech = json!({"type":"tool","id":"work","name":"read","state":{
        "status":"completed","input":{"filePath":"trailing.txt"}
    }});
    let prose = |text: &str| json!({"type":"text","text":text});
    let user = history::decode_message(&json!({"id":"user","type":"user","text":"Ask"})).unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![
        row("old", 1000, json!([tech])),
        user.into(),
        row(
            "prior",
            20,
            json!([tech,{"type":"reasoning","text":"Thinking"}]),
        ),
        row("answer", 50, json!([prose("Answer text"), tech])),
    ];
    let total = response_total(&state, 3, 0).unwrap();
    assert_eq!((total.input, total.cache_read), (70, 16));
    assert_eq!(total.cost, 0.008);
    assert!(
        message(&state, 3, 0).is_none(),
        "default visibility is hidden"
    );

    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.update(|s, _| crate::settings::fixture_message_usage(s, "collapsed"));
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    let usage = tree.find("Input: 70").expect("collapsed usage");
    assert!(
        tree.find("Answer text").unwrap() < usage && usage < tree.rfind("trailing.txt").unwrap()
    );
    assert!(!tree.contains("Reasoning: 18"));
    let (x, y) = rt.find("toggle-message-usage-answer").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Reasoning: 18")
    );
}

#[test]
fn status_tokens_accessible_name_contains_its_visible_heading_and_included_cost() {
    let mut rt = Runtime::new(
        init(),
        |s, _| {
            crate::strings::with_locale("en", || {
                rune::col()
                    .full_width()
                    .child(disclosure(
                        s,
                        family::KEY.into(),
                        Usage {
                            input: 1250,
                            ..Usage::default()
                        },
                        true,
                        false,
                        false,
                    ))
                    .child(disclosure(
                        s,
                        "status-included".into(),
                        Usage {
                            input: 9876,
                            output: 543,
                            reasoning: 20,
                            ..Usage::default()
                        },
                        true,
                        false,
                        true,
                    ))
            })
        },
        (600.0, 200.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let value = rt.accessibility_json().to_string();
    assert!(
        value.contains("Tokens. ")
            && value.contains("Input: 1,250")
            && value.contains("Cost: Included"),
        "{value}"
    );
}

#[test]
fn token_lines_toggle_by_enter_space_and_chip_click_and_ellipsize_narrow() {
    let msg = history::decode_message(&json!({
        "id": "answer",
        "type": "assistant",
        "time": { "completed": 1 },
        "tokens": { "input": 1234567, "output": 23456, "reasoning": 500, "cache": { "read": 2400, "write": 48 } },
        "cost": 12.34,
        "content": [{ "type": "text", "text": "Answer text" }],
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![msg.into()];
    crate::settings::fixture_message_usage(&mut state, "collapsed");

    let key_press = |rt: &mut Runtime<State>, key: Key| {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
    };

    let mut rt = Runtime::new(
        state,
        |s, _| {
            crate::strings::with_locale("en", || {
                rune::col()
                    .full_width()
                    .children(message(s, 0, 0))
                    .child(disclosure(
                        s,
                        family::KEY.into(),
                        Usage {
                            input: 1_234_567,
                            output: 23_456,
                            reasoning: 500,
                            cost: 12.34,
                            ..Usage::default()
                        },
                        true,
                        false,
                        false,
                    ))
            })
        },
        (160.0, 400.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);

    let summary = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("summary-message-usage-answer"))
        .expect("collapsed message usage must expose an ellipsized summary node");
    assert!(summary.truncate, "collapsed summary must truncate");
    assert!(
        summary.text_cut,
        "collapsed summary must ellipsize at 160px: {:?}",
        summary.target
    );
    assert!(
        summary.target[0] >= -0.5 && summary.target[0] + summary.target[2] <= 160.5,
        "collapsed summary overflowed 160px: {:?}",
        summary.target
    );
    assert!(
        rt.elements()
            .iter()
            .all(|el| el.target[0] >= -0.5 && el.target[0] + el.target[2] <= 160.5),
        "narrow collapsed token row overflowed 160px"
    );
    assert_eq!(
        rt.elements()
            .iter()
            .filter(|el| el.role == "button")
            .count(),
        2,
        "message and status token lines must each be one button with no nested buttons"
    );
    let collapsed_a11y = rt.accessibility_json().to_string();
    assert!(
        collapsed_a11y.contains("\"collapsed\""),
        "collapsed disclosures must expose collapsed state: {collapsed_a11y}"
    );

    let focused_key = |rt: &mut Runtime<State>| -> Option<String> {
        let mut out = None;
        rt.update(|_, tx| out = tx.focused().map(str::to_owned));
        out
    };

    // Focus the message toggle and press Enter -> expands, keeps focus.
    rt.update(|_, tx| tx.focus("toggle-message-usage-answer", true));
    rt.frame(0.0);
    key_press(&mut rt, Key::Enter);
    let expanded_a11y = rt.accessibility_json().to_string();
    assert!(
        expanded_a11y.contains("Reasoning: 500") && expanded_a11y.contains("\"expanded\""),
        "Enter must expand the message token disclosure and expose expanded state: {expanded_a11y}"
    );
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("toggle-message-usage-answer"),
        "focus must remain on the disclosure after Enter"
    );

    let chevron = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("chevron-message-usage-answer"))
        .expect("chevron element");
    let chips: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| {
            el.key
                .as_deref()
                .is_some_and(|k| k.starts_with("chip-message-usage-answer-"))
        })
        .collect();
    assert_eq!(chips.len(), 6, "expanded message row must render 6 chips");
    assert!(
        chips
            .iter()
            .all(|c| c.target[0] >= -0.5 && c.target[0] + c.target[2] <= 220.5),
        "expanded chips overflowed 220px: {:?}",
        chips.iter().map(|c| c.target).collect::<Vec<_>>()
    );
    let rows: std::collections::BTreeSet<i32> =
        chips.iter().map(|c| c.target[1].round() as i32).collect();
    assert!(
        rows.len() > 1,
        "expanded chips must wrap at 220px: {rows:?}"
    );
    let chevron_mid = chevron.target[1] + chevron.target[3] * 0.5;
    let first_chip_mid = chips[0].target[1] + chips[0].target[3] * 0.5;
    assert!(
        (chevron_mid - first_chip_mid).abs() < 1.0,
        "chevron must stay aligned with the first chip row: chevron={:?} first_chip={:?}",
        chevron.target,
        chips[0].target
    );

    // At desktop width (900px), expanded message chips stay on a single row beside the chevron.
    rt.set_viewport((900.0, 400.0), 1.0);
    rt.frame(1.0 / 60.0);
    let desktop_chips: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| {
            el.key
                .as_deref()
                .is_some_and(|k| k.starts_with("chip-message-usage-answer-"))
        })
        .collect();
    let desktop_rows: std::collections::BTreeSet<i32> = desktop_chips
        .iter()
        .map(|c| c.target[1].round() as i32)
        .collect();
    assert_eq!(
        desktop_rows.len(),
        1,
        "expanded message chips must stay on one row at 900px: {desktop_rows:?}"
    );
    rt.set_viewport((220.0, 400.0), 1.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }

    // Press Space -> collapses, keeps focus.
    key_press(&mut rt, Key::Text(" ".into()));
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Reasoning: 500"),
        "Space must collapse the message token disclosure"
    );
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("toggle-message-usage-answer"),
        "focus must remain on the disclosure after Space"
    );

    // Clicking on the chips area (right half of the row) must also toggle.
    let toggle = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("toggle-message-usage-answer"))
        .expect("toggle element");
    let click_x = toggle.target[0] + toggle.target[2] * 0.7;
    let click_y = toggle.target[1] + toggle.target[3] * 0.5;
    rt.pointer_down(click_x, click_y);
    rt.pointer_up(click_x, click_y);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Reasoning: 500"),
        "clicking the summary chips area must expand the disclosure"
    );

    // Status disclosure: Enter expands, Space collapses, focus stays, no overflow at 220px.
    rt.update(|_, tx| tx.focus("toggle-status-usage", true));
    rt.frame(0.0);
    key_press(&mut rt, Key::Enter);
    assert!(
        rt.state.transcript_display.toggled(family::KEY),
        "Enter must expand Status tokens"
    );
    assert_eq!(focused_key(&mut rt).as_deref(), Some("toggle-status-usage"));
    assert!(
        rt.elements()
            .iter()
            .all(|el| el.target[0] >= -0.5 && el.target[0] + el.target[2] <= 220.5),
        "expanded Status tokens overflowed 220px"
    );
    key_press(&mut rt, Key::Text(" ".into()));
    assert!(
        !rt.state.transcript_display.toggled(family::KEY),
        "Space must collapse Status tokens"
    );

    // RTL narrow check: no overflow and ellipsized in RTL (both narrow message and Status).
    let mut rtl = Runtime::new(
        init(),
        |s, _| {
            crate::strings::with_locale("he", || {
                rune::col()
                    .full_width()
                    .locale_direction("he")
                    .child(disclosure(
                        s,
                        "rtl-msg".into(),
                        Usage {
                            input: 1_234_567,
                            output: 23_456,
                            reasoning: 500,
                            cache_read: 2400,
                            cache_write: 48,
                            cost: 12.34,
                        },
                        false,
                        false,
                        false,
                    ))
                    .child(disclosure(
                        s,
                        "rtl-status".into(),
                        Usage {
                            input: 1_234_567,
                            output: 23_456,
                            reasoning: 500,
                            cost: 12.34,
                            ..Usage::default()
                        },
                        true,
                        false,
                        false,
                    ))
            })
        },
        (160.0, 200.0),
        Env::new(false, 1.0),
    );
    rtl.frame(0.0);
    for key in ["summary-rtl-msg", "summary-rtl-status"] {
        let strip = rtl
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .expect("RTL summary strip");
        assert!(
            strip.truncate && strip.text_cut,
            "RTL narrow summary {key} must ellipsize: {:?}",
            strip.target
        );
    }
    assert!(
        rtl.elements()
            .iter()
            .all(|el| el.target[0] >= -0.5 && el.target[0] + el.target[2] <= 160.5),
        "RTL narrow collapsed token line overflowed 160px"
    );
    rtl.set_viewport((900.0, 200.0), 1.0);
    rtl.frame(1.0 / 60.0);
    for key in ["summary-rtl-msg", "summary-rtl-status"] {
        let wide = rtl
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .expect("RTL wide summary strip");
        assert!(
            !wide.text_cut,
            "RTL wide 900px summary {key} must not ellipsize"
        );
    }
}

#[test]
fn response_total_respects_boundaries_synthetics_content_blocks_and_omitted_part_gaps() {
    let row = |id: &str, input: u64, content_json: Value| -> crate::history::Row {
        history::decode_message(&json!({
            "id": id,
            "type": "assistant",
            "time": { "completed": 1 },
            "tokens": { "input": input, "output": 5, "reasoning": 2, "cache": { "read": 1, "write": 1 } },
            "cost": 0.01,
            "content": content_json,
        }))
        .unwrap()
        .into()
    };
    let tool = |id: &str| {
        json!({
            "type": "tool",
            "id": id,
            "name": "read",
            "state": { "status": "completed", "input": { "filePath": "a.txt" } }
        })
    };
    let prose = |text: &str| json!({ "type": "text", "text": text });

    // 1. Body-only assistant response (parts empty, non-empty body) stops the walk.
    let mut s = init();
    s.phase = Phase::Ready;
    let body_only = Message {
        id: "body-only".into(),
        role: "assistant".into(),
        completed: true,
        body: "Earlier plain answer".into(),
        usage: Some(Usage {
            input: 900,
            ..Usage::default()
        }),
        parts: vec![],
    };
    s.messages = vec![
        row("before-body-only", 500, json!([tool("t0")])),
        body_only.into(),
        row("after-body-only", 30, json!([tool("t1")])),
        row("answer", 40, json!([prose("Done")])),
    ];
    let total = response_total(&s, 3, 0).unwrap();
    assert_eq!(
        total.input, 70,
        "body-only assistant answer must bound response_total"
    );

    // 2. User stops the walk; compaction, system, synthetic subagent report, U+FEFF blank text,
    //    and usage-less streaming rows stay transparent like Solid.
    let user = history::decode_message(&json!({"id":"u0","type":"user","text":"Hi"})).unwrap();
    let compaction = Message {
        id: "cmp".into(),
        role: "compaction".into(),
        completed: true,
        body: "Compacted".into(),
        usage: None,
        parts: vec![],
    };
    let system = Message {
        id: "sys".into(),
        role: "system".into(),
        completed: true,
        body: "Notice".into(),
        usage: None,
        parts: vec![],
    };
    let synthetic = Message {
        id: "syn".into(),
        role: "synthetic".into(),
        completed: true,
        body: String::new(),
        usage: None,
        parts: vec![Part::SubagentReport(content::SubagentReport {
            child: "child".into(),
            state: "completed".into(),
            body: "Done".into(),
            created: 1,
        })],
    };
    let streaming_tech: crate::history::Row = history::decode_message(&json!({
        "id": "mid-streaming",
        "type": "assistant",
        "content": [tool("t-mid")],
    }))
    .unwrap()
    .into();
    s.messages = vec![
        row("before-user", 800, json!([tool("t-old")])),
        user.into(),
        row("tech-0", 60, json!([tool("t-0")])),
        compaction.into(),
        system.into(),
        row("tech-1", 100, json!([tool("t-1"), prose(" \u{feff} ")])),
        synthetic.into(),
        streaming_tech,
        row("answer-2", 25, json!([prose("Final")])),
    ];
    let total = response_total(&s, 8, 0).unwrap();
    assert_eq!(
        total.input, 185,
        "user stops the walk while compaction, system, synthetic, blank text and usage-less technical rows stay transparent"
    );

    // 3. Consecutive text parts in the final answer stay in one content block (Solid starts
    //    technical cleanup at startPartId), so preceding tool steps are included.
    s.messages = vec![
        row("prior-tool", 120, json!([tool("t-multi")])),
        row("two-texts", 30, json!([prose("Part 1"), prose("Part 2")])),
    ];
    assert_eq!(
        response_total(&s, 1, 1).unwrap().input,
        150,
        "consecutive text fragments in the final answer block must include prior tool steps"
    );
    // An intervening tool inside the same message separates the earlier text into a boundary.
    s.messages = vec![
        row("prior-tool-2", 120, json!([tool("t-before")])),
        row(
            "split-texts",
            30,
            json!([
                prose("Earlier"),
                tool("t-in"),
                prose("Part 1"),
                prose("Part 2")
            ]),
        ),
    ];
    assert_eq!(
        response_total(&s, 1, 3).unwrap().input,
        30,
        "earlier text separated by a tool in the same message still bounds the cleanup walk"
    );

    // 4. Omitted-parts gap (`parts-gap-`) in the current message stops before the gap, then joins after reveal.
    let mut many_parts: Vec<Value> = (0..1005).map(|i| tool(&format!("t-{i}"))).collect();
    many_parts.push(prose("After gap"));
    s.messages = vec![
        row("pre-gap", 400, json!([tool("t-pre")])),
        row("big", 60, Value::Array(many_parts)),
    ];
    let final_idx = s.messages[1].parts.len() - 1;
    assert_eq!(
        response_total(&s, 1, final_idx).unwrap().input,
        60,
        "parts-gap in current message must stop before earlier technical rows"
    );
    super::super::actions::Display::reveal_next(&mut s, "parts-gap-big");
    assert_eq!(
        response_total(&s, 1, final_idx).unwrap().input,
        460,
        "revealing parts-gap-big must reconnect the earlier technical row"
    );

    // 5. Omitted-parts gap in an earlier message includes that message (its visible tail has tools)
    //    but stops before messages prior to the gap.
    let big_prior_parts: Vec<Value> = (0..1005).map(|i| tool(&format!("p-{i}"))).collect();
    s.messages = vec![
        row("before-big-prior", 700, json!([tool("t-earliest")])),
        row("big-prior", 200, Value::Array(big_prior_parts)),
        row("answer-after-big", 50, json!([prose("After big prior")])),
    ];
    assert_eq!(
        response_total(&s, 2, 0).unwrap().input,
        250,
        "gap in prior technical message keeps its visible tail's usage but stops before earlier messages"
    );

    // 6. Named Part::File bounds the walk like Solid; unnamed Part::File does not.
    let named_file = Message {
        id: "file-msg".into(),
        role: "assistant".into(),
        completed: true,
        body: String::new(),
        usage: Some(Usage {
            input: 333,
            ..Usage::default()
        }),
        parts: vec![Part::File(content::File {
            id: "file-1".into(),
            name: Some("spec.md".into()),
            mime: "text/markdown".into(),
            reference: None,
            picture: None,
        })],
    };
    let unnamed_file = Message {
        id: "unnamed-file-msg".into(),
        role: "assistant".into(),
        completed: true,
        body: String::new(),
        usage: None,
        parts: vec![Part::File(content::File {
            id: "file-2".into(),
            name: None,
            mime: "application/octet-stream".into(),
            reference: None,
            picture: None,
        })],
    };
    s.messages = vec![
        row("before-file", 600, json!([tool("t-before-file")])),
        named_file.into(),
        row("after-file", 15, json!([tool("t-after-file")])),
        unnamed_file.into(),
        row("answer-file", 35, json!([prose("After file")])),
    ];
    assert_eq!(
        response_total(&s, 4, 0).unwrap().input,
        50,
        "named Part::File must bound response_total while unnamed Part::File stays transparent"
    );
}

#[test]
fn tokens_panel_does_not_render_lingering_loading_label() {
    let mut s = init();
    s.phase = Phase::Ready;
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    s.agent = Some(crate::agent::Ui::new(crate::agent::start(
        backend.clone(),
        s.wake.clone(),
    )));
    s.transcript_display.usage_family.bind(backend);
    s.messages = vec![
        Message {
            id: "m1".into(),
            role: "assistant".into(),
            completed: true,
            body: "Done".into(),
            usage: Some(Usage {
                input: 1200,
                output: 300,
                ..Usage::default()
            }),
            parts: vec![],
        }
        .into(),
    ];
    s.transcript_display.usage_family.set_loading_for_test(true);
    assert!(session_usage(&s).is_some(), "precondition: session usage");
    assert!(s.agent.is_some(), "precondition: attached agent");
    assert!(
        s.transcript_display.usage_family.loading(),
        "precondition: usage family is loading"
    );
    assert!(
        session_thread_body(&s).is_none(),
        "loading family totals must not emit a standalone Loading text node under Tokens"
    );

    // Failed (not loading) state still exposes the unavailable/retry row.
    s.transcript_display
        .usage_family
        .set_loading_for_test(false);
    s.transcript_display.usage_family.failed = true;
    assert!(
        session_thread_body(&s).is_some(),
        "failed thread totals must still surface the retry notice"
    );
}
