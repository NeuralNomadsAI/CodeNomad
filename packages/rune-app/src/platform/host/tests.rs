use super::*;
use std::{fs, path::PathBuf};

mod desktop_launch;
mod protocol_and_control;
#[cfg(not(mobile))]
mod remote_drafts;
mod service_start_and_lifecycle;

fn fresh_root(label: &str) -> PathBuf {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/host-tests");
    fs::create_dir_all(&parent).unwrap();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    parent.join(format!("trial-{label}-{}-{nonce}", std::process::id()))
}
