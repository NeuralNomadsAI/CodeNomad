//! Answers a question form from a messenger, one question per screen, with buttons and typed messages.
//!
//! Telegram, Discord and Slack share this dialogue and only draw its screens. OpenCode validates the
//! answer.
use axum::http::StatusCode as Status;
use serde_json::{Value, json};

use super::{
    bridge_text::{self, Texts},
    form_drafts::Draft,
    forms,
    model::{DirectMessage, DirectThread, FormCard, FormStatus, Sender},
};
use crate::{Shared, auth::Principal};

/// Discord and Slack accept 25 buttons per message; four are kept for the dialogue itself.
const MAX_OPTIONS: usize = 21;
/// Telegram's limit for the notice of a button.
const MAX_NOTICE: usize = 200;

#[derive(Clone, Copy)]
pub(crate) struct Chat {
    pub(crate) name: &'static str,
    /// Longest question text, in UTF-16 units, below the messenger's own message limit.
    pub(crate) text_limit: usize,
}

#[derive(Debug)]
pub(crate) struct Button {
    pub(crate) label: String,
    pub(crate) action: String,
}

#[derive(Debug)]
pub(crate) struct Screen {
    pub(crate) text: String,
    pub(crate) buttons: Vec<Button>,
}

/// `screen` is absent when this turn settled the form: the settlement redraws its card.
pub(crate) struct Turn {
    pub(crate) screen: Option<Screen>,
    pub(crate) notice: Option<String>,
    before: Draft,
}

enum Input<'a> {
    Press(&'a str),
    Text(&'a str),
}

enum Next {
    Show(Option<&'static str>),
    Submit,
}

pub(crate) fn screen(app: &Shared, chat: Chat, thread: &DirectThread, form: &FormCard) -> Screen {
    draw(chat, bridge_text::current(app), thread, form, &app.direct.form_drafts.get(chat.name, form))
}

pub(crate) async fn press(
    app: &Shared,
    principal: &Principal,
    chat: Chat,
    thread: &DirectThread,
    form: &FormCard,
    action: &str,
) -> Turn {
    turn(app, principal, chat, thread, form, &Input::Press(action)).await
}

/// The question a message answers: the one it replies to, or the latest one waiting for typed text.
/// `shown` tells whether this messenger displays the card.
pub(crate) fn awaiting_text<'a>(
    app: &Shared,
    chat: Chat,
    thread: &'a DirectThread,
    in_reply_to: Option<&str>,
    shown: impl Fn(&str) -> bool,
) -> Option<(&'a DirectMessage, &'a FormCard)> {
    thread.messages.iter().rev().filter(|message| message.has_pending_form()).find_map(|message| {
        let form = message.form.as_ref().filter(|form| supported(form))?;
        let draft = app.direct.form_drafts.get(chat.name, form);
        let waits = match in_reply_to {
            Some(id) => id == message.id,
            None => draft.typing || options(&form.fields[draft.step]).is_empty(),
        };
        (waits && shown(&message.id)).then_some((message, form))
    })
}

pub(crate) async fn type_text(
    app: &Shared,
    principal: &Principal,
    chat: Chat,
    thread: &DirectThread,
    form: &FormCard,
    text: &str,
) -> Turn {
    turn(app, principal, chat, thread, form, &Input::Text(text)).await
}

/// Takes a turn back when its screen could not be shown, so the next answer goes to the question the
/// user still sees.
pub(crate) fn undo(app: &Shared, chat: Chat, form: &FormCard, turn: Turn) {
    save(app, chat, form, turn.before);
}

fn save(app: &Shared, chat: Chat, form: &FormCard, draft: Draft) {
    app.direct.form_drafts.set(chat.name, form, draft, &app.direct.pending_forms());
}

/// The latest question a plain message answers; a form waits for its own answer instead.
pub(crate) fn latest_unanswered_question(thread: &DirectThread) -> Option<&DirectMessage> {
    use super::model::DeliveryStatus::Delivered;
    thread.messages.iter().rev().find(|m| {
        m.sender == Sender::Agent
            && m.kind.expects_reply()
            && m.form.is_none()
            && !thread.messages.iter().any(|r| {
                r.sender == Sender::User
                    && r.in_reply_to.as_deref() == Some(m.id.as_str())
                    && r.delivery.as_ref().is_some_and(|d| d.status == Delivered)
            })
    })
}

async fn turn(
    app: &Shared,
    principal: &Principal,
    chat: Chat,
    thread: &DirectThread,
    form: &FormCard,
    input: &Input<'_>,
) -> Turn {
    let texts = bridge_text::current(app);
    let closed = texts.get("bridges.form.closed");
    let before = app.direct.form_drafts.get(chat.name, form);
    let done = |screen, notice: Option<&str>| Turn {
        screen,
        notice: notice.map(|text| clip(text, MAX_NOTICE)),
        before: before.clone(),
    };
    if form.status != FormStatus::Pending {
        return done(Some(draw(chat, texts, thread, form, &before)), Some(closed));
    }
    if !supported(form) {
        return done(None, Some(texts.get("bridges.form.openApp")));
    }
    let mut draft = before.clone();
    match advance(&form.fields, &mut draft, input) {
        Next::Show(notice) => {
            let screen = draw(chat, texts, thread, form, &draft);
            save(app, chat, form, draft);
            done(Some(screen), notice.map(|key| texts.get(key)))
        }
        // Until OpenCode takes the answer, the last question stays open.
        Next::Submit => {
            let answer = Value::Object(draft.values);
            match forms::respond(app, principal, &thread.id, &form.id, Some(answer)).await {
                Ok(_) => done(None, None),
                Err((Status::CONFLICT, _)) => done(None, Some(closed)),
                Err((_, body)) => {
                    let reason = body.0["error"].as_str().unwrap_or_else(|| texts.get("bridges.form.tryAgain"));
                    let notice = texts.format("bridges.form.notSent", &[("reason", reason)]);
                    done(Some(draw(chat, texts, thread, form, &before)), Some(&notice))
                }
            }
        }
    }
}

/// Applies one press or message. A button of another step only shows the current one again.
fn advance(fields: &[Value], draft: &mut Draft, input: &Input<'_>) -> Next {
    let field = &fields[draft.step];
    let key = field["key"].as_str().unwrap_or_default().to_owned();
    let choices = options(field);
    let many = field["type"] == "multiselect";
    match input {
        Input::Text(text) => {
            if !choices.is_empty() && field["custom"] != true {
                return Next::Show(Some("bridges.form.chooseOne"));
            }
            let value = match field["type"].as_str() {
                Some("integer") => text.parse::<i64>().map(Value::from).ok(),
                Some("number") => text.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number),
                _ => Some(json!(text)),
            };
            let Some(value) = value else { return Next::Show(Some("bridges.form.sendNumber")) };
            draft.typing = false;
            if many {
                let items = draft.values.entry(key).or_insert_with(|| json!([]));
                if let Some(items) = items.as_array_mut().filter(|items| !items.contains(&value)) {
                    items.push(value);
                }
                return Next::Show(None);
            }
            draft.values.insert(key, value);
        }
        Input::Press(action) => {
            let Some((step, op)) = action.split_once('.') else { return Next::Show(None) };
            if step != draft.step.to_string() {
                return Next::Show(None);
            }
            draft.typing = false;
            match op {
                "w" => {
                    draft.typing = true;
                    return Next::Show(None);
                }
                "b" => {
                    draft.step = draft.step.saturating_sub(1);
                    return Next::Show(None);
                }
                "s" => {
                    draft.values.remove(&key);
                }
                "n" => {
                    if !draft.values.contains_key(&key) {
                        return Next::Show(Some("bridges.form.chooseAtLeastOne"));
                    }
                }
                _ => {
                    let picked = op.strip_prefix('o').and_then(|index| choices.get(index.parse::<usize>().ok()?));
                    let Some((value, _, _)) = picked else { return Next::Show(None) };
                    if many {
                        let mut items =
                            draft.values.remove(&key).and_then(|v| v.as_array().cloned()).unwrap_or_default();
                        match items.iter().position(|item| item == value) {
                            Some(index) => drop(items.remove(index)),
                            None => items.push(value.clone()),
                        }
                        if !items.is_empty() {
                            draft.values.insert(key, Value::Array(items));
                        }
                        return Next::Show(None);
                    }
                    draft.values.insert(key, value.clone());
                }
            }
        }
    }
    if draft.step + 1 < fields.len() {
        draft.step += 1;
        return Next::Show(None);
    }
    Next::Submit
}

/// Forms with conditions, hidden or external fields need the app's own controls.
fn supported(form: &FormCard) -> bool {
    !form.fields.is_empty()
        && form.fields.iter().all(|field| {
            let kind = field["type"].as_str().unwrap_or_default();
            field["key"].as_str().is_some_and(|key| !key.is_empty())
                && matches!(kind, "string" | "number" | "integer" | "boolean" | "multiselect")
                && field["when"].as_array().is_none_or(Vec::is_empty)
                && field["hidden"] != true
                && options(field).len() <= MAX_OPTIONS
                && (kind != "multiselect" || !options(field).is_empty())
        })
}

/// `options` as shown: the labels of a yes/no question are ours, named by their message.
fn shown_options(texts: Texts, field: &Value) -> Vec<(Value, String, String)> {
    let mut rows = options(field);
    if field["type"] == "boolean" {
        rows.iter_mut().for_each(|row| row.1 = texts.get(&row.1).to_owned());
    }
    rows
}

/// `(value, label, description)` of each choice.
fn options(field: &Value) -> Vec<(Value, String, String)> {
    if field["type"] == "boolean" {
        return vec![(json!(true), "rune.yes".into(), String::new()), (json!(false), "rune.no".into(), String::new())];
    }
    let rows = field["options"].as_array().into_iter().flatten();
    rows.filter_map(|row| {
        let value = row["value"].as_str()?;
        let label = row["label"].as_str().filter(|label| !label.trim().is_empty()).unwrap_or(value);
        Some((json!(value), label.to_owned(), row["description"].as_str().unwrap_or_default().to_owned()))
    })
    .collect()
}

fn draw(chat: Chat, texts: Texts, thread: &DirectThread, form: &FormCard, draft: &Draft) -> Screen {
    let label = texts.get("direct.badge.question");
    let header = match form.status {
        FormStatus::Pending if form.fields.len() > 1 && supported(form) => {
            format!("[{} · {label} {}/{}]", thread.title, draft.step + 1, form.fields.len())
        }
        _ => format!("[{} · {label}]", thread.title),
    };
    let compose = |body: &str, tail: &str| {
        let spare = chat.text_limit.saturating_sub(units(&header) + units(tail) + 4);
        let mut text = format!("{header}\n{}", clip(body, spare));
        if !tail.is_empty() {
            text.push_str("\n\n");
            text.push_str(tail);
        }
        text
    };
    let still = |text| Screen { text, buttons: Vec::new() };
    if form.status != FormStatus::Pending {
        let body: Vec<String> = form.fields.iter().filter(|f| f["hidden"] != true).map(question).collect();
        let answers: Vec<String> = form
            .fields
            .iter()
            .filter(|field| field["hidden"] != true)
            .filter_map(|field| chosen(texts, field, form.answer.as_ref()?.get(field["key"].as_str()?)))
            .collect();
        let tail = match form.status {
            FormStatus::Cancelled => texts.get("bridges.form.noAnswer").to_owned(),
            _ if answers.is_empty() => texts.get("bridges.form.answered").to_owned(),
            _ => clip(&answers.join("\n"), chat.text_limit / 2),
        };
        return still(compose(&body.join("\n"), &tail));
    }
    if !supported(form) {
        let body: Vec<String> = form.fields.iter().filter(|f| f["hidden"] != true).map(question).collect();
        return still(compose(&body.join("\n"), texts.get("bridges.form.openApp")));
    }

    let field = &form.fields[draft.step];
    let (choices, many) = (shown_options(texts, field), field["type"] == "multiselect");
    let value = field["key"].as_str().and_then(|key| draft.values.get(key));
    let mut body = question(field);
    for (_, label, description) in &choices {
        body.push_str(&format!("\n• {label}"));
        if !description.trim().is_empty() {
            body.push_str(&format!(": {}", description.trim()));
        }
    }
    let mut tail: Vec<String> =
        chosen(texts, field, value).map(|text| clip(&text, chat.text_limit / 2)).into_iter().collect();
    if choices.is_empty() || draft.typing {
        tail.push(texts.get("bridges.form.sendAsMessage").to_owned());
    }

    let mut buttons = Vec::new();
    let mut add = |label: String, op: &str| buttons.push(Button { label, action: format!("{}.{op}", draft.step) });
    for (index, (option, label, _)) in choices.iter().enumerate() {
        let picked = value.is_some_and(|value| value == option || value.as_array().is_some_and(|v| v.contains(option)));
        add(if picked { format!("✓ {label}") } else { label.clone() }, &format!("o{index}"));
    }
    if !choices.is_empty() && field["custom"] == true {
        add(texts.get("bridges.form.otherAnswer").to_owned(), "w");
    }
    if many {
        let last = draft.step + 1 == form.fields.len();
        add(texts.get(if last { "direct.reply.send" } else { "bridges.form.next" }).to_owned(), "n");
    }
    if field["required"] != true {
        add(texts.get("bridges.form.skip").to_owned(), "s");
    }
    if draft.step > 0 {
        add(texts.get("sidecars.back").to_owned(), "b");
    }
    Screen { text: compose(&body, &tail.join("\n")), buttons }
}

fn question(field: &Value) -> String {
    let text = |key: &str| field[key].as_str().map(str::trim).filter(|text| !text.is_empty());
    text("description").or_else(|| text("title")).unwrap_or("?").to_owned()
}

fn chosen(texts: Texts, field: &Value, value: Option<&Value>) -> Option<String> {
    let choices = shown_options(texts, field);
    let label = |value: &Value| match choices.iter().find(|(option, _, _)| option == value) {
        Some((_, label, _)) => label.clone(),
        None => value.as_str().map_or_else(|| value.to_string(), str::to_owned),
    };
    let text = match value? {
        Value::Array(items) => items.iter().map(label).collect::<Vec<_>>().join(", "),
        value => label(value),
    };
    Some(format!("✓ {text}"))
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn clip(text: &str, limit: usize) -> String {
    if units(text) <= limit {
        return text.to_owned();
    }
    let mut left = limit.saturating_sub(1);
    let mut out: String = text
        .chars()
        .take_while(|c| {
            let fits = c.len_utf16() <= left;
            left = left.saturating_sub(c.len_utf16());
            fits
        })
        .collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> Vec<Value> {
        serde_json::from_value(json!([
            { "key": "db", "type": "string", "required": true, "custom": true, "description": "Which database?",
              "options": [{ "value": "sqlite", "label": "SQLite" }, { "value": "pg", "label": "Postgres" }] },
            { "key": "os", "type": "multiselect", "required": true, "custom": true, "description": "Which systems?",
              "options": [{ "value": "win", "label": "Windows" }, { "value": "mac", "label": "macOS" }] },
            { "key": "port", "type": "integer", "required": true, "description": "Which port?" }
        ]))
        .unwrap()
    }

    fn step(draft: &mut Draft, input: Input<'_>) -> Next {
        advance(&fields(), draft, &input)
    }

    #[test]
    fn a_form_is_filled_question_by_question() {
        let mut draft = Draft::default();
        step(&mut draft, Input::Press("0.o1"));
        // A second tap on the first question must not answer the next one.
        step(&mut draft, Input::Press("0.o0"));
        assert_eq!((draft.step, &draft.values["db"]), (1, &json!("pg")));

        assert!(matches!(step(&mut draft, Input::Press("1.n")), Next::Show(Some(_))));
        step(&mut draft, Input::Press("1.o0"));
        step(&mut draft, Input::Press("1.o1"));
        step(&mut draft, Input::Press("1.o0"));
        step(&mut draft, Input::Press("1.w"));
        step(&mut draft, Input::Text("BSD"));
        assert!(matches!(step(&mut draft, Input::Press("1.n")), Next::Show(None)));

        assert!(matches!(step(&mut draft, Input::Text("soon")), Next::Show(Some(_))));
        assert!(matches!(step(&mut draft, Input::Text("8080")), Next::Submit));
        assert_eq!(Value::Object(draft.values), json!({ "db": "pg", "os": ["mac", "BSD"], "port": 8080 }));
    }

    #[test]
    fn a_typed_answer_is_refused_where_only_options_are_allowed() {
        let mut field = fields().remove(0);
        field["custom"] = json!(false);
        let mut draft = Draft::default();
        assert!(matches!(advance(&[field], &mut draft, &Input::Text("Oracle")), Next::Show(Some(_))));
        assert!(draft.values.is_empty());
    }

    #[test]
    fn long_text_keeps_the_instructions_within_the_limit() {
        assert_eq!(clip("été", 3), "été");
        assert_eq!(clip("🦀🦀🦀", 4), "🦀…");
    }
}
