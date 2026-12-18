use super::stream::parse_slice;
use crate::agent_api::PermissionDiff;

#[test]
fn native_file_patches_keep_single_file_identity_and_all_multi_file_source() {
    let rows = br#"{"data":[
        {"sessionID":"s","id":"p1","action":"edit","resources":[],"metadata":{"files":[{"file":"a.rs","patch":"+one\n"}]}},
        {"sessionID":"s","id":"p2","action":"edit","resources":[],"metadata":{"files":[{"file":"a.rs","patch":"+one\n"},{"file":"b.rs","patch":"+two\n"}]}}
    ]}"#;
    let permissions = parse_slice(rows, "s").unwrap().rows;
    assert_eq!(
        permissions[0].diff,
        Some(PermissionDiff::Source {
            text: "+one\n".into(),
            path: Some("a.rs".into())
        })
    );
    assert_eq!(
        permissions[1].diff,
        Some(PermissionDiff::Source {
            text: "Index: \"a.rs\"\n+one\n\nIndex: \"b.rs\"\n+two\n\n".into(),
            path: None
        })
    );
}

#[test]
fn malformed_patch_unicode_keeps_the_request_and_its_siblings_visible() {
    let rows = br#"{"data":[
        {"sessionID":"s","id":"p1","action":"edit","resources":[],"metadata":{"diff":"\uD800"}},
        {"sessionID":"s","id":"p2","action":"edit","resources":[],"metadata":{"diff":"+ok","path":"\uDC00"}},
        {"sessionID":"s","id":"p3","action":"edit","resources":[],"metadata":{"diff":"+valid"}}
    ]}"#;
    let permissions = parse_slice(rows, "s").unwrap().rows;
    assert_eq!(permissions.len(), 3);
    for row in &permissions[..2] {
        assert_eq!(row.diff, Some(PermissionDiff::Unavailable));
        assert!(!row.supported);
    }
    assert!(permissions[2].supported);
}
