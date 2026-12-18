use super::super::*;
use crate::{history, init};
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
    assert!(super::super::super::transcript::paints_part(&s, 0, 500));
    let blocks = super::super::super::anchors::blocks(&s.messages[0], 0, false);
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
    let blocks = super::super::super::anchors::blocks(&page.rows[0], 0, false);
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
