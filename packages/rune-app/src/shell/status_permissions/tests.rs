mod controls_and_a11y;
mod family_reconciliation;
mod lifecycle_and_demand;
mod saved_rules;

use crate::files::test_http::{Http, Request};

async fn request(http: &Http, method: &str) -> Request {
    let request = http.accept().await;
    assert!(request.header.starts_with(&format!(
        "{method} /api/workspaces/owned/sessions/ses_child/permission-mode HTTP/"
    )));
    request
}
