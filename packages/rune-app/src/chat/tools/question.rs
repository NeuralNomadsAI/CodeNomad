use super::{Display, TOOL_LIMIT, Tool, string, window};
use crate::{
    State, screen,
    strings::{locale, t},
};
use rune::El;
use rune_theme_codenomad::{catalogue, question_receipt as receipt};

const MAX_ITEMS: usize = 32;

pub(super) fn title(tool: &Tool) -> &str {
    t(if tool.status == "completed" {
        "toolCall.question.title.questions"
    } else {
        "toolCall.question.title.askingQuestions"
    })
}

pub(super) fn view(s: &State, key: &str, tool: &Tool) -> Option<El> {
    if tool.status != "completed" {
        return None;
    }
    let mut items = Vec::new();
    for (i, question) in tool.input["questions"]
        .as_array()?
        .iter()
        .take(MAX_ITEMS)
        .enumerate()
    {
        let header = string(question, &["header"]);
        let prompt = question["question"]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(header);
        if prompt.trim().is_empty() {
            continue;
        }
        let options: Vec<_> = question["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|option| {
                let label = string(option, &["label"]);
                (!label.trim().is_empty()).then(|| (label, string(option, &["description"])))
            })
            .take(MAX_ITEMS)
            .collect();
        let selected = tool.metadata["answers"]
            .get(i)
            .and_then(|row| row.as_array())
            .filter(|row| row.iter().all(|label| label.is_string()));
        let is_selected =
            |label: &str| selected.is_some_and(|row| row.iter().any(|value| value == label));
        let remaining: Vec<_> = options
            .iter()
            .copied()
            .filter(|(label, _)| !is_selected(label))
            .collect();
        let answers: Vec<_> = selected
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .filter(|label| !label.trim().is_empty())
            .take(MAX_ITEMS)
            .enumerate()
            .map(|(answer, label)| {
                let mut matches = options.iter().filter(|(option, _)| *option == label);
                let description = matches
                    .next()
                    .filter(|_| matches.next().is_none())
                    .map_or("", |v| v.1);
                receipt::option(
                    window(
                        s,
                        format!("{key}-question-{i}-answer-{answer}"),
                        &[label],
                        TOOL_LIMIT,
                        |shown, _| receipt::option_label(shown, true),
                    ),
                    description_text(description),
                )
            })
            .collect();
        let answer = if answers.is_empty() {
            receipt::missing_answer(t(if selected.is_some() {
                "interruption.noAnswer"
            } else {
                "question-receipt.unavailable"
            }))
        } else {
            receipt::selected_answers(answers)
        };
        let folded_choices = (!remaining.is_empty()).then(|| {
            let choices = format!("{key}-question-{i}-choices");
            let label = catalogue::format(
                locale(),
                if selected.is_some() {
                    "question-receipt.otherChoices"
                } else {
                    "question-receipt.offeredChoices"
                },
                &[("count", &remaining.len().to_string())],
            );
            let options = s.transcript_display.toggled(&choices).then(|| {
                remaining
                    .into_iter()
                    .map(|(label, description)| {
                        receipt::option(
                            receipt::option_label(short(label), false),
                            description_text(description),
                        )
                    })
                    .collect()
            });
            receipt::choices(
                choices.clone(),
                &label,
                options,
                screen::action(&s.input_scope, move |s| Display::toggle(s, &choices)),
            )
        });
        items.push(receipt::item(
            (!header.trim().is_empty() && header != prompt).then(|| short(header)),
            short(prompt),
            t("question-receipt.answer"),
            answer,
            folded_choices,
            !items.is_empty(),
        ));
    }
    (!items.is_empty()).then(|| receipt::receipt(items))
}

fn description_text(value: &str) -> Option<&str> {
    (!value.trim().is_empty()).then(|| short(value))
}

fn short(value: &str) -> &str {
    let end = value
        .char_indices()
        .nth(4096)
        .map_or(value.len(), |(i, _)| i);
    &value[..end]
}

#[cfg(test)]
#[test]
fn question_receipt_uses_native_answers_and_reveals_other_choices() {
    use crate::{Phase, history, init};
    use rune::{Env, Runtime};
    use serde_json::json;
    let row = history::decode_message(&json!({
        "id":"answer","type":"assistant","time":{"completed":1},"content":[{
          "type":"tool","name":"question","id":"ask","state":{
            "status":"completed","input":{"questions":[
              {"question":"Choose the route","options":[{"label":"Route A","description":"Primary route"},{"label":"Route B"}]},
              {"question":"Pick extras","multiple":true,"options":[{"label":"Map"},{"label":"Compass"},{"label":"Torch"}]},
              {"question":"Confirm?","options":[{"label":"Yes"}]},
              {"question":"Fallback?","options":[{"label":"Return home"}]},
              {"question":"Optional?","options":[]}
            ]},"metadata":{"answers":[["Route A"],["Map","Personal compass"],["Yes"],null,[]]}}}]
    })).unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages.push(row.into());
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    let mut click = |key: &str| {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
        }
        rt.accessibility_json().to_string()
    };
    assert!(tree.contains("Primary route") && tree.contains("Answer unavailable"));
    assert!(tree.contains("Personal compass") && tree.contains("\"Map\""));
    assert!(tree.contains("No answer") && tree.contains("Choices offered (1)"));
    assert!(tree.contains("\"Yes\""));
    assert!(!tree.contains("Route B"));
    let first = click("tool-answer:3:ask-question-0-choices");
    assert!(first.contains("Route B") && !first.contains("Torch"));
    let second = click("tool-answer:3:ask-question-1-choices");
    assert!(second.contains("Route B") && second.contains("Torch"));
    let first_closed = click("tool-answer:3:ask-question-0-choices");
    assert!(!first_closed.contains("Route B") && first_closed.contains("Torch"));
    assert!(rt.find("tool-answer:3:ask-question-2-choices").is_none());
    assert!(rt.find("tool-answer:3:ask-question-4-choices").is_none());
}

#[cfg(test)]
#[test]
fn free_answer_keeps_whitespace_and_reveals_the_verbatim_tail() {
    use crate::history;
    use rune::{Env, Runtime};
    use serde_json::json;
    let answer = format!("  Première ligne 🦀\n  {}  FIN\r\n", "x".repeat(10_020));
    let row = history::decode_message(&json!({
        "id":"answer","type":"assistant","time":{"completed":1},"content":[{
          "type":"tool","name":"question","id":"ask","state":{
            "status":"completed","input":{"questions":[{"question":"Free answer?"}]},
            "metadata":{"answers":[[answer]]}}}]
    }))
    .unwrap();
    let mut s = crate::init();
    s.messages.push(row.into());
    let mut rt = Runtime::new(
        s,
        |s, _| {
            crate::strings::with_locale("en", || {
                let crate::content::Part::Tool(tool) = &s.messages[0].parts[0] else {
                    panic!("question tool")
                };
                view(s, "ask", tool).unwrap()
            })
        },
        (1600.0, 4000.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let before = rt.accessibility_json().to_string();
    assert!(before.contains("  Première ligne 🦀\\n  ") && !before.contains("  FIN"));
    let (x, y) = rt.find("reveal-ask-question-0-answer-0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..8 {
        rt.frame(0.02);
    }
    let after = rt.accessibility_json().to_string();
    assert!(after.contains(&serde_json::to_string(&answer).unwrap()));
}
