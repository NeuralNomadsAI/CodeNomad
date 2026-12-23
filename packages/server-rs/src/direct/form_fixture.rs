//! Synthetic OpenCode form routes shared by the messenger bridge tests.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::Path,
    http::StatusCode as Status,
    routing::{get, post},
};
use serde_json::{Value, json};

use super::{forms, model::FormStatus};
use crate::Shared;

#[derive(Default)]
pub(crate) struct FakeForms {
    rows: Mutex<BTreeMap<String, Value>>,
    pub(crate) answers: Mutex<Vec<Value>>,
    /// Bodies of the messenger's message edits.
    pub(crate) edits: Mutex<Vec<Value>>,
}

impl FakeForms {
    pub(crate) fn routes(self: Arc<Self>) -> Router {
        let answered = self.clone();
        let read = move |Path((_, form)): Path<(String, String)>| {
            let row = self.rows.lock().unwrap()[&form].clone();
            async move { Json(json!({ "data": row })) }
        };
        let reply = move |Path((_, form)): Path<(String, String)>, Json(body): Json<Value>| {
            answered.answers.lock().unwrap().push(body["answer"].clone());
            answered.rows.lock().unwrap().get_mut(&form).unwrap()["state"] = json!({ "status": "answered" });
            async { Status::NO_CONTENT }
        };
        Router::new()
            .route("/api/session/{id}/form/{form}", get(read))
            .route("/api/session/{id}/form/{form}/reply", post(reply))
    }

    /// An agent of `session` asks two questions: a choice, then a number.
    pub(crate) fn ask(&self, app: &Shared, session: &str, id: &str) {
        let row = json!({
            "id": id,
            "sessionID": session,
            "title": "Questions",
            "metadata": { "kind": "question" },
            "fields": [
                { "key": "db", "type": "string", "required": true, "description": "Which database?",
                  "options": [{ "value": "sqlite", "label": "SQLite" }, { "value": "pg", "label": "Postgres" }] },
                { "key": "port", "type": "integer", "required": true, "description": "Which port?" }
            ],
            "state": { "status": "pending" }
        });
        self.rows.lock().unwrap().insert(id.to_owned(), row.clone());
        forms::observe(
            app,
            &app.native.endpoint().unwrap(),
            &json!({ "type": "form.created", "data": { "form": row } }),
        );
    }

    /// The question was answered in the conversation instead.
    pub(crate) fn settle_elsewhere(&self, app: &Shared, id: &str, answer: &Value) {
        self.rows.lock().unwrap().get_mut(id).unwrap()["state"] = json!({ "status": "answered", "answer": answer });
        let event = json!({ "type": "form.replied", "data": { "id": id, "answer": answer } });
        forms::observe(app, &app.native.endpoint().unwrap(), &event);
    }
}

pub(crate) fn status(app: &Shared, session: &str, id: &str) -> Option<FormStatus> {
    let threads = app.direct.list_for_session(session, None).unwrap();
    let forms = threads.iter().flat_map(|t| &t.messages).filter_map(|m| m.form.as_ref());
    forms.into_iter().find(|form| form.id == id).map(|form| form.status)
}

pub(crate) async fn until<T>(what: &str, probe: impl Fn() -> Option<T>) -> T {
    for _ in 0..500 {
        if let Some(value) = probe() {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}
