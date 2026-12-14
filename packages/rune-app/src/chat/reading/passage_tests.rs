use super::Reading;
use crate::history::{Page, Row};

fn row(id: &str) -> Row {
    crate::history::decode_message(&serde_json::json!({"id": id, "type": "user", "text": id}))
        .unwrap()
        .into()
}

#[test]
fn a_filter_reply_needs_known_edges_and_a_measured_passage_before_reuse() {
    let resident = [row("before"), row("hit"), row("after")];
    let reading = Reading::default();
    let bounds = [0., 0., 500., 300.];
    for leading in [false, true] {
        let mut page = Page {
            rows: if leading {
                resident[1..].to_vec()
            } else {
                resident[..2].to_vec()
            },
            older: leading.then(|| "older".into()),
            newer: (!leading).then(|| "newer".into()),
            running: false,
            user_file_references: false,
        };
        assert!(reading.trims_passage("hit", &resident, &page, bounds));
        let (_alive, rect) = reading.live_row_handle("hit");
        rect.set([0., 100., 500., 100.]);
        assert!(!reading.trims_passage("hit", &resident, &page, bounds));
        if leading {
            page.rows.insert(0, row("revealed"));
        } else {
            page.rows.push(row("revealed"));
        }
        assert!(reading.trims_passage("hit", &resident, &page, bounds));
        page.older = None;
        page.newer = None;
        assert!(!reading.trims_passage("hit", &resident, &page, bounds));
    }
}
