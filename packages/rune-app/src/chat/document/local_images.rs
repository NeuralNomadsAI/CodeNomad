mod cache;
mod candidates;
mod paths;
mod plan;
mod prepare;
#[cfg(test)]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
use crate::chat::media::LocalImageState;
#[cfg(test)]
use crate::{
    State,
    content::{Part, PictureSource},
};
#[cfg(test)]
use std::sync::Arc;

pub(in crate::chat) use cache::Cache;
pub(super) use cache::{FrameStamp, frame_stamp};
#[cfg(all(test, not(target_arch = "wasm32")))]
use candidates::candidate_origin;
#[cfg(test)]
pub(super) use candidates::match_local_image;
pub(in crate::chat) use candidates::tool_image_paths;
pub(super) use candidates::{Candidate, session_candidates};
pub(super) use paths::KnownPath;
#[cfg(test)]
use paths::filename_label_for;
pub(crate) use paths::{is_file_url, local_image_path};
pub(super) use plan::{Plan, SlotStamp};
pub(super) use prepare::prepare;

pub(in crate::chat) type ToolImageShadows = Box<[Box<[Box<str>]>]>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::chat) enum Conversation<'a> {
    Root,
    Child {
        parent: Option<&'a str>,
        id: &'a str,
    },
    None,
}

impl<'a> Conversation<'a> {
    pub(in crate::chat) fn child_id(self) -> Option<&'a str> {
        match self {
            Self::Child { id, .. } => Some(id),
            _ => None,
        }
    }
}
