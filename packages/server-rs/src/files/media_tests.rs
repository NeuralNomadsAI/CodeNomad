use super::*;
use std::io::{Seek, SeekFrom, Write};

#[tokio::test]
async fn media_seeks_past_the_preview_limit_without_splicing_different_files() {
    let dir = crate::shared::test_dir("media-ranges");
    let _cleanup = CleanupDir(dir.clone());
    let root = dunce::canonicalize(dir).unwrap();
    let project = root.join("project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let path = project.join("été #1.mp4");
    let app = make_app(&root, &project, false, opencode::Native::test_connection(([127, 0, 0, 1], 9).into()));
    let id = add_workspace(&app, &project);
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let file = |url: &str, name: &str| client.get(format!("{base}/api/{url}/files/media")).query(&[("path", name)]);
    let workspace = format!("workspaces/{id}");
    for (url, name) in [(&workspace[..], "été #1.mp4"), ("filesystem", path.to_str().unwrap())] {
        let mut clip = std::fs::File::create(&path).unwrap();
        clip.seek(SeekFrom::Start(MAX as u64)).unwrap();
        clip.write_all(b"tail").unwrap();
        drop(clip);
        let r = file(url, name).header(header::RANGE, "bytes=-4").send().await.unwrap();
        assert_eq!(r.status(), Status::PARTIAL_CONTENT);
        assert_eq!(r.headers()[header::CONTENT_RANGE], format!("bytes {MAX}-{}/{}", MAX + 3, MAX + 4));
        let version = r.headers()[header::ETAG].to_str().unwrap().to_owned();
        assert_eq!(r.bytes().await.unwrap().as_ref(), b"tail");
        let unchanged = file(url, name)
            .header(header::RANGE, "bytes=0-524287")
            .header(header::IF_NONE_MATCH, &version)
            .send()
            .await
            .unwrap();
        assert_eq!(unchanged.status(), Status::NOT_MODIFIED);
        assert!(unchanged.bytes().await.unwrap().is_empty());
        let seek =
            || file(url, name).query(&[("version", &version)]).header(header::RANGE, format!("bytes={}-", MAX + 2));
        assert_eq!(seek().send().await.unwrap().bytes().await.unwrap().as_ref(), b"il");
        std::fs::write(&path, b"new").unwrap();
        assert_eq!(seek().send().await.unwrap().status(), Status::PRECONDITION_FAILED);
        assert_eq!(
            file(url, name).header(header::RANGE, "bytes=3-").send().await.unwrap().status(),
            Status::RANGE_NOT_SATISFIABLE
        );
    }
    let outside = root.join("other.mp4");
    std::fs::write(&outside, b"outside").unwrap();
    std::fs::write(project.join(".git/config"), b"protected").unwrap();
    for (url, name) in
        [(&workspace[..], "../other.mp4"), (&workspace[..], ".git/config"), ("filesystem", outside.to_str().unwrap())]
    {
        assert!(!file(url, name).send().await.unwrap().status().is_success());
    }
    server.abort();
}
