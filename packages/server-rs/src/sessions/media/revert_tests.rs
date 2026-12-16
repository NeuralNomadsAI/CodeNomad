use super::*;
use axum::{
    Json, Router,
    extract::{Query, Request},
    routing::{any, post},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio_util::sync::CancellationToken;

// The queued prompt's ID sorts between the two images in the opposite order to their sequence.
const ORDER: [&str; 3] = ["msg_z", "msg_b", "msg_a"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Case {
    #[default]
    Normal,
    CancelDuringMessage,
    StageDuringMessage,
    Disabled,
    ChangeDuringActivation,
    ChangeDuringPreview,
    MoveDuringPreview,
    Unavailable,
    Blocked,
    WrongId,
    Duplicate,
    Malformed,
    Oversized,
    AtTransportLimit,
    OverTransportLimit,
}

#[derive(Default)]
struct Scenario {
    boundary: Option<&'static str>,
    case: Case,
    activations: usize,
    previews: usize,
    sessions: usize,
}

struct Native {
    repo: PathBuf,
    uri: String,
    scenario: Mutex<Scenario>,
}

async fn native(State(mock): State<Arc<Native>>, req: Request) -> Response {
    let repo = &mock.repo;
    let mut s = mock.scenario.lock().unwrap();
    match req.uri().path() {
        "/api/config" => Json(json!([])).into_response(),
        "/api/location" => {
            Json(json!({"directory":repo,"project":{"id":"prj_1","directory":repo,"canonical":repo}})).into_response()
        }
        "/api/worktree" => Json(json!([{"directory":repo}])).into_response(),
        "/api/worktree/refresh" => Status::NO_CONTENT.into_response(),
        "/api/session/ses_1" => {
            s.sessions += 1;
            let mut session = json!({"id":"ses_1","projectID":"prj_1","location":{"directory":repo}});
            if let Some(id) = s.boundary {
                session["revert"] = json!({"messageID":id});
            }
            if s.case == Case::MoveDuringPreview && s.previews > 0 {
                session["location"]["directory"] = json!(repo.join("other"));
            }
            Json(json!({"data":session})).into_response()
        }
        "/api/session/ses_1/message/msg_z" | "/api/session/ses_1/message/msg_a" => {
            match s.case {
                Case::CancelDuringMessage => s.boundary = None,
                Case::StageDuringMessage => s.boundary = Some(ORDER[1]),
                _ => {}
            }
            let id = req.uri().path().rsplit('/').next().unwrap();
            Json(json!({"data":{"id":id,"type":"assistant","time":{"created":1},
                "content":[{"type":"tool","name":"read","state":{"status":"completed",
                    "content":[{"type":"file","mime":"image/png","uri":mock.uri}]}}]}}))
            .into_response()
        }
        "/api/plugin" => {
            s.activations += 1;
            if s.case == Case::ChangeDuringActivation {
                s.boundary = Some(ORDER[0]);
            }
            let status = if s.case == Case::Disabled { "disabled" } else { "active" };
            Json(json!({"location":{"directory":repo},"data":[{"id":"codenomad","state":{"status":status}}]}))
                .into_response()
        }
        _ => Status::NOT_FOUND.into_response(),
    }
}

async fn preview(
    State(mock): State<Arc<Native>>,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    let mut s = mock.scenario.lock().unwrap();
    s.previews += 1;
    assert_eq!(query["location[directory]"], mock.repo.to_str().unwrap());
    let target = &body["input"]["messageIDs"][0];
    assert_eq!(body, json!({"input":{"sessionID":"ses_1","messageIDs":[target]}}));
    let limit = ORDER.iter().position(|&id| Some(id) == s.boundary).unwrap_or(ORDER.len());
    let mut entries: Vec<_> = ORDER[..limit]
        .iter()
        .filter(|&&id| target.as_str() == Some(id))
        .map(|id| json!({"id":id,"text":"","tools":"**read**"}))
        .collect();
    match s.case {
        Case::ChangeDuringPreview => s.boundary = Some(ORDER[0]),
        Case::Unavailable => return Status::SERVICE_UNAVAILABLE.into_response(),
        Case::Blocked => {
            return Json(json!({"output":{"status":"blocked","reason":"unsupported_storage"}})).into_response();
        }
        Case::WrongId => entries[0]["id"] = json!(ORDER[2]),
        Case::Duplicate => entries.push(entries[0].clone()),
        Case::Malformed => entries[0]["tools"] = Value::Null,
        Case::Oversized => entries[0]["text"] = json!("x".repeat(4097)),
        _ => {}
    }
    let reply = json!({"output":{"status":"previews","entries":entries}});
    if matches!(s.case, Case::AtTransportLimit | Case::OverTransportLimit) {
        let mut bytes = format!("\u{FEFF}{reply}").into_bytes();
        bytes.resize(64 * 1024 + usize::from(s.case == Case::OverTransportLimit), b' ');
        return ([(header::CONTENT_TYPE, "application/json")], bytes).into_response();
    }
    Json(reply).into_response()
}

#[tokio::test]
async fn deferred_media_respects_session_order_across_staged_undo() {
    let root = dunce::canonicalize(crate::shared::test_dir("media-revert")).unwrap();
    let repo = root.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(26 * 1024, 0);
    let uri = format!("data:image/png;base64,{}", STANDARD.encode(&png));
    let mock = Arc::new(Native { repo: repo.clone(), uri, scenario: Mutex::default() });
    let router = Router::new()
        .route("/api/rpc/codenomad.session-pruning/outlinePreview", post(preview))
        .fallback(any(native))
        .with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = crate::opencode::Native::test_connection(listener.local_addr().unwrap());
    let upstream = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        skip: true,
        managed_local: false,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        root.join("config.yaml").to_str().unwrap(),
    ));
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let app = Arc::new(crate::App::new(
        auth,
        0,
        root.clone(),
        root.clone(),
        false,
        settings,
        Value::Null,
        native,
        Default::default(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let wid = uuid::Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(crate::Workspace {
        id: wid,
        request_id: None,
        path: repo.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: Default::default(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory":repo}),
        temporary: None,
    });
    let routes = crate::sessions::routes(CancellationToken::new())
        .layer(Extension(Principal(CancellationToken::new())))
        .with_state(app);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let get = async |id: &str, boundary: Option<&'static str>, case: Case| {
        *mock.scenario.lock().unwrap() = Scenario { boundary, case, ..Default::default() };
        let path = defer_uri(&wid.to_string(), "ses_1", id, 0, 0, "file", "image/png", &mock.uri).unwrap();
        let result = client.get(format!("http://{addr}{path}")).send().await.unwrap();
        let status = result.status();
        if status == Status::OK {
            assert_eq!(result.bytes().await.unwrap().as_ref(), png.as_slice());
        }
        let s = mock.scenario.lock().unwrap();
        if s.boundary.is_none() {
            assert_eq!((s.sessions, s.activations, s.previews), (2, 0, 0));
        } else if matches!(case, Case::Disabled | Case::ChangeDuringActivation) {
            assert_eq!((s.activations, s.previews), (1, 0));
        } else if boundary != Some(id) {
            assert_eq!((s.activations, s.previews), (1, 1));
        }
        status
    };
    let undo = Some(ORDER[1]);
    let mut statuses = Vec::new();
    for boundary in [None, undo, None] {
        for id in [ORDER[0], ORDER[2]] {
            statuses.push(get(id, boundary, Case::Normal).await);
        }
    }
    assert_eq!(statuses, [Status::OK, Status::OK, Status::OK, Status::NOT_FOUND, Status::OK, Status::OK]);
    assert_eq!(get(ORDER[0], Some(ORDER[0]), Case::Normal).await, Status::NOT_FOUND);
    assert_eq!(get(ORDER[2], undo, Case::CancelDuringMessage).await, Status::OK);
    assert_eq!(get(ORDER[2], None, Case::StageDuringMessage).await, Status::NOT_FOUND);
    assert_eq!(get(ORDER[0], undo, Case::AtTransportLimit).await, Status::OK);
    for case in [Case::ChangeDuringActivation, Case::ChangeDuringPreview, Case::MoveDuringPreview] {
        assert_eq!(get(ORDER[0], undo, case).await, Status::CONFLICT, "{case:?}");
    }
    for case in [
        Case::Disabled,
        Case::Unavailable,
        Case::Blocked,
        Case::WrongId,
        Case::Duplicate,
        Case::Malformed,
        Case::Oversized,
        Case::OverTransportLimit,
    ] {
        assert_eq!(get(ORDER[0], undo, case).await, Status::BAD_GATEWAY, "{case:?}");
    }
    server.abort();
    upstream.abort();
    let _ = std::fs::remove_dir_all(root);
}
