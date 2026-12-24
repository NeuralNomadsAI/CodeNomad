//! Question forms asked and answered during a voice call. OpenCode validates the final answer.
use serde_json::{Map, Value, json};

use super::model::{DirectMessage, FormCard};

/// The questions of a pending form, as the voice model reads them.
pub(super) fn questions(message: &DirectMessage) -> Option<Value> {
    let form = message.form.as_ref().filter(|_| message.has_pending_form())?;
    if !supported(form) {
        return Some(json!("Only CodeNomad can answer this form."));
    }
    let rows: Vec<Value> = form
        .fields
        .iter()
        .map(|field| {
            let choices: Vec<Value> = options(field)
                .map(|(_, label, option)| match option["description"].as_str().filter(|text| !text.is_empty()) {
                    Some(about) => json!({ "label": label, "description": about }),
                    None => json!({ "label": label }),
                })
                .collect();
            let question = ["description", "title"]
                .into_iter()
                .find_map(|name| field[name].as_str().filter(|text| !text.is_empty()));
            let mut row = json!({
                "key": field["key"],
                "question": question,
                "type": field["type"],
                "required": field["required"],
            });
            if !choices.is_empty() {
                row["options"] = json!(choices);
                row["ownAnswerAllowed"] = json!(field["custom"] == true);
            }
            row
        })
        .collect();
    Some(json!({ "formId": form.id, "questions": rows }))
}

/// Turns spoken answers (`[{ "key", "values" }]`) into the form's own values. An error tells the
/// voice model what to ask again.
pub(super) fn answer(form: &FormCard, spoken: &Value) -> Result<Value, String> {
    if !supported(form) {
        return Err("Only CodeNomad can answer this form.".into());
    }
    let spoken = spoken.as_array().ok_or("answers must be a list of { key, values }.")?;
    if let Some(row) = spoken.iter().find(|row| !form.fields.iter().any(|field| field["key"] == row["key"])) {
        return Err(format!("Unknown question key {}.", row["key"]));
    }
    let mut out = Map::new();
    for field in &form.fields {
        let key = field["key"].as_str().unwrap_or_default();
        let mut values = Vec::new();
        for said in spoken.iter().filter(|row| row["key"] == key).map(|row| &row["values"]) {
            for value in said.as_array().map_or(std::slice::from_ref(said), Vec::as_slice) {
                let text = match value {
                    Value::String(text) => text.trim().to_owned(),
                    Value::Number(_) | Value::Bool(_) => value.to_string(),
                    _ => return Err(format!("values of question {key} must be a list of texts.")),
                };
                if !text.is_empty() {
                    values.push(text);
                }
            }
        }
        if values.is_empty() {
            if field["required"] == true {
                return Err(format!("Question {key} still needs an answer."));
            }
            continue;
        }
        let values = values.iter().map(|text| value(field, text)).collect::<Result<Vec<_>, _>>()?;
        let value = if field["type"] == "multiselect" {
            Value::Array(values)
        } else {
            <[Value; 1]>::try_from(values)
                .map(|[value]| value)
                .map_err(|_| format!("Question {key} takes one answer."))?
        };
        out.insert(key.to_owned(), value);
    }
    if out.is_empty() {
        return Err("No question was answered.".into());
    }
    Ok(Value::Object(out))
}

fn value(field: &Value, text: &str) -> Result<Value, String> {
    let key = field["key"].as_str().unwrap_or_default();
    let number = || format!("Question {key} takes a number.");
    match field["type"].as_str() {
        Some("boolean") => text
            .to_lowercase()
            .parse::<bool>()
            .map(Value::Bool)
            .map_err(|_| format!("Question {key} takes true or false.")),
        Some("integer") => text.parse::<i64>().map(Value::from).map_err(|_| number()),
        Some("number") => {
            text.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number).ok_or_else(number)
        }
        _ => {
            let wanted = text.to_lowercase();
            let choice = options(field)
                .find(|(value, label, _)| label.trim().to_lowercase() == wanted || value.to_lowercase() == wanted);
            if let Some((value, _, _)) = choice {
                return Ok(json!(value));
            }
            if options(field).next().is_none() || field["custom"] == true {
                return Ok(json!(text));
            }
            let labels: Vec<_> = options(field).map(|(_, label, _)| label).collect();
            Err(format!("Question {key} only takes one of: {}.", labels.join(", ")))
        }
    }
}

/// Forms with conditions, hidden or external fields need the app's own controls.
fn supported(form: &FormCard) -> bool {
    form.fields.iter().all(|field| {
        matches!(field["type"].as_str(), Some("string" | "number" | "integer" | "boolean" | "multiselect"))
            && field["key"].as_str().is_some_and(|key| !key.is_empty())
            && field["when"].as_array().is_none_or(Vec::is_empty)
            && field["hidden"] != true
    })
}

/// `(value, label, option)` of each choice.
fn options(field: &Value) -> impl Iterator<Item = (&str, &str, &Value)> {
    field["options"].as_array().into_iter().flatten().filter_map(|option| {
        let value = option["value"].as_str()?;
        let label = option["label"].as_str().filter(|label| !label.trim().is_empty()).unwrap_or(value);
        Some((value, label, option))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direct::model::FormStatus;

    #[test]
    fn spoken_choices_become_the_values_of_the_form_or_a_precise_refusal() {
        let options = json!([{ "value": "sqlite", "label": "SQLite" }, { "value": "pg", "label": "Postgres" }]);
        let form = FormCard {
            id: "form_1".into(),
            session_id: "ses_1".into(),
            title: String::new(),
            fields: vec![
                json!({ "key": "db", "type": "string", "required": true, "options": options }),
                json!({ "key": "on", "type": "multiselect", "custom": true, "options": [{ "value": "web", "label": "Web" }] }),
                json!({ "key": "count", "type": "integer" }),
            ],
            status: FormStatus::Pending,
            answer: None,
        };
        let spoken = json!([
            { "key": "db", "values": ["postgres"] },
            { "key": "on", "values": ["Web", "Montre"] },
            { "key": "count", "values": [3] },
        ]);
        assert_eq!(answer(&form, &spoken), Ok(json!({ "db": "pg", "on": ["web", "Montre"], "count": 3 })));

        for (spoken, reason) in [
            (json!([]), "Question db still needs an answer."),
            (json!({ "db": "SQLite" }), "answers must be a list of { key, values }."),
            (json!([{ "key": "db", "values": [["SQLite"]] }]), "values of question db must be a list of texts."),
            (json!([{ "key": "db", "values": ["Oracle"] }]), "Question db only takes one of: SQLite, Postgres."),
            (json!([{ "key": "db", "values": ["SQLite", "Postgres"] }]), "Question db takes one answer."),
            (json!([{ "key": "other", "values": ["x"] }]), "Unknown question key \"other\"."),
        ] {
            assert_eq!(answer(&form, &spoken), Err(reason.to_owned()));
        }
    }
}
