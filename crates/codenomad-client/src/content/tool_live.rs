//! The native tool event transitions used before the authoritative page settles.
use super::{Part, Tool, media, resident_json};
use crate::Message;
use serde_json::Value;
use std::{mem::size_of, sync::Arc};

mod apply;
mod execute;
mod merge;
#[cfg(test)]
mod tests;

pub(crate) use apply::{Fit, apply_at, apply_at_checked};
pub(super) use merge::merge;

const LIVE_BYTES: usize = 256 * 1024;

type TrimmedPatch = (usize, [u8; 32]);

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct StreamState {
    input_gapped: bool,
    trimmed_patches: Vec<TrimmedPatch>,
}

fn no_progress(metadata: &Value) -> bool {
    metadata.is_null() || metadata.as_object().is_some_and(|fields| fields.is_empty())
}

fn measure(tool: &mut Tool) {
    let (input_nodes, input_text) = resident_json(&tool.input);
    let (metadata_nodes, metadata_text) = resident_json(&tool.metadata);
    tool.bytes = size_of::<Tool>()
        + tool.id.len()
        + tool.name.len()
        + tool.status.len()
        + std::mem::size_of_val(tool.stream.trimmed_patches.as_slice())
        + input_nodes
        + input_text
        + metadata_nodes;
    tool.output_bytes = metadata_text + tool.output.len() + tool.error.len();
}

pub fn install(row: &mut Message, mut tool: Arc<Tool>) {
    if !tool.pictures.is_empty() {
        let mut images = media::remaining_image_bytes(&row.parts, Some(&tool.id));
        media::fit_images(&mut tool, &mut images);
    }
    if let Some(current) = row.parts.iter_mut().find_map(|part| match part {
        Part::Tool(current) if current.id == tool.id => Some(current),
        _ => None,
    }) {
        *current = tool;
    } else {
        row.append_fragment(Part::Tool(tool));
    }
}
