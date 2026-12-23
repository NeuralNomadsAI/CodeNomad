//! CodeNomad's bounded HTTP/SSE client and native session contracts.
//!
//! The application owns rendering, editors and environment/profile selection. This
//! crate owns the consumed API data, scoped requests and authoritative recovery.
#![forbid(unsafe_code)]

pub mod agent_api;
mod agent_permissions;
pub mod agents;
pub mod attachments;
pub mod automations;
pub mod backend;
pub mod background_shells;
pub mod blank_session_cleanup;
pub mod btw;
pub mod catalog;
pub mod content;
pub mod context_usage;
pub mod device_approval;
pub mod direct;
pub mod discord;
pub mod files;
pub mod folders;
pub mod git;
pub mod git_ops;
pub mod history;
pub mod http;
pub mod inbox;
pub mod interruption_receipts;
pub mod live_voice;
pub mod message_actions;
pub mod missions;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub mod native_browser;
#[cfg(not(target_arch = "wasm32"))]
pub mod native_developer;
pub mod pairing;
pub mod panel_scripts;
pub mod permission_mode;
pub mod plugins;
pub mod previews;
pub mod prompt;
#[cfg(target_arch = "wasm32")]
mod prompt_browser;
pub mod prompt_catalogue;
mod prompt_command;
pub mod prompt_history;
mod prompt_receipt;
pub mod prompt_recovery;
pub mod prompt_shell;
pub mod provider_usage;
pub mod push;
pub mod recovery;
pub mod runtime;
pub mod search;
mod server_path;
pub mod session_actions;
pub mod session_cleanup;
pub mod session_goal;
pub mod session_instructions;
pub mod session_jobs;
pub mod session_transfer;
pub mod settings;
pub mod sidecars;
pub mod slack;
pub mod speech;
pub use server_path::absolute as absolute_server_path;
pub use server_path::basename as server_path_basename;
pub use server_path::file_uri as server_file_uri;
pub use server_path::{comparison_key as server_path_comparison_key, same as same_server_path};
pub mod stream;
pub mod telegram;
pub mod temporary_workspaces;
pub mod timeline;
pub mod transport;
pub mod wire;
pub mod workspaces_clone;
pub mod worktrees;
pub use async_channel::{Receiver, Sender, TryRecvError, bounded};

/// Notify an owner's event loop after publishing data, without depending on its UI framework.
pub type Wake = std::sync::Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: String,
    pub role: String,
    pub completed: bool,
    pub body: String,
    pub usage: Option<content::Usage>,
    pub parts: Vec<content::Part>,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod catalog_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod files_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod files_write_tests;
#[cfg(test)]
mod folders_tests;
#[cfg(test)]
mod fragment_tests;
#[cfg(test)]
mod history_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod inbox_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod prompt_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod prompt_transport_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod streaming_perf_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod transport_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod workspaces_clone_tests;
