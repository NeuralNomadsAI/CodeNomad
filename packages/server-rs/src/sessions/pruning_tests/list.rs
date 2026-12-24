//! A cleanup of a whole conversation as a client makes it, through the routes and without the
//! plugin: what the list names, the prune must accept.
use super::*;

async fn post(h: &Harness, route: &str, body: &Value) -> Value {
    h.client.post(h.url(route)).json(body).send().await.unwrap().json().await.unwrap()
}

/// Every candidate of `session`, page after page.
async fn listed(h: &Harness, session: &str) -> Vec<Value> {
    let mut body = json!({ "sessionID": session, "query": "", "purpose": "prune", "includeTechnical": true });
    let mut found = Vec::new();
    loop {
        let page = post(h, "/session-history/query", &body).await;
        assert_eq!(page["status"], "page", "{page}");
        found.extend(page["candidates"].as_array().unwrap().clone());
        if page["cursor"].is_null() {
            return found;
        }
        body["cursor"] = page["cursor"].clone();
    }
}

async fn prune_all(h: &Harness, session: &str, candidates: &[Value]) {
    let batch = post(h, "/session-history/prune", &json!({ "sessionID": session, "candidates": candidates })).await;
    let results = batch["results"].as_array().unwrap_or_else(|| panic!("no results: {batch}"));
    assert_eq!(results.len(), candidates.len());
    assert!(results.iter().all(|entry| entry["result"]["status"] == "pruned"), "{batch}");
}

#[tokio::test]
async fn what_the_list_names_the_prune_removes_without_the_plugin() {
    let h = Harness::new(true).await;
    h.seed("ses_list", &["m1", "m2"]);
    let candidates = listed(&h, "ses_list").await;
    assert_eq!(candidates.len(), 2);
    prune_all(&h, "ses_list", &candidates).await;
    assert!(listed(&h, "ses_list").await.is_empty());
    assert!(h.mock.lock().unwrap().calls.is_empty());

    // Why nothing can be read reaches the client.
    h.database().execute_batch("CREATE TABLE session_part(unknown TEXT)").unwrap();
    let body = json!({ "sessionID": "ses_list", "query": "", "purpose": "prune", "includeTechnical": true });
    assert_eq!(
        post(&h, "/session-history/query", &body).await,
        json!({ "status": "blocked", "reason": "unsupported_storage" })
    );
}
