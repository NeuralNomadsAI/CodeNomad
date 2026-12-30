//! Ordered native message blocks. Tool data is passive; this module never executes calls.
use std::{mem::size_of, sync::Arc};

mod apply;
mod decode;
mod media;
mod merge;
mod reasoning;
mod size;
mod subagent;
#[cfg(test)]
mod tests;
mod text;
mod tool;
mod tool_live;
mod usage;
mod user;

pub use apply::{ToolEventOutcome, apply_tool_event};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use apply::{apply_reasoning_checked, apply_text_checked};
pub(crate) use apply::{
    apply_reasoning_checked_with_totals, apply_text_checked_with_totals,
    apply_tool_checked_with_totals,
};
pub use decode::decode;
pub(crate) use decode::{decode_bounded, notice_gap};
pub use media::{Picture, PictureSource, is_image};
pub use merge::{merge_page, merge_page_if_needed, merge_page_needed};
pub use reasoning::{Reasoning, ReasoningEvent, apply_window as apply_reasoning};
use size::resident_json;
pub use size::{attachment_bytes, bytes};
pub(crate) use size::{json_bytes, part_bytes, reasoning_bytes};
#[cfg(test)]
pub(crate) use size::{media_bytes, tool_text_bytes};
pub use subagent::SubagentReport;
pub(crate) use subagent::decode as decode_subagent_report;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use text::LIVE_TEXT_BUDGET;
pub use text::{Text, TextEvent, TextFit, TextProvenance, apply_text, text_body};
pub use tool::{Shell, Tool};
pub(crate) use tool_live::Fit as ToolFit;
pub use tool_live::install as install_tool;
pub use usage::{FAMILY_LIMIT, Family, FamilyChange, FamilyMember, FamilySnapshot, Usage};
pub use user::{File, Reference, Skill};
pub(crate) use user::{
    decode_payload as decode_user_payload, digest as attachment_digest, file as decode_user_file,
};

#[derive(Clone, Debug, PartialEq)]
pub struct SystemContext {
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(Text),
    Reasoning(Reasoning),
    SubagentReport(SubagentReport),
    System(SystemContext),
    Shell(Arc<Shell>),
    Tool(Arc<Tool>),
    Skill(Skill),
    File(File),
    PriorUsage(ProjectionMetadata),
    /// A message too large to serve: its place is kept, its content is not sent.
    TooLarge,
}

/// Window provenance kept outside the native fragment list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectionMetadata {
    pub prior: Usage,
    pub(crate) has_prior: bool,
    pub prior_turn_complete: bool,
    /// Only filtered work since the preceding visible assistant, for a joined page.
    pub(crate) prior_gap: Option<(Box<str>, Usage)>,
    pub hidden_technical_after: Option<usize>,
    /// Display positions of the first and last named files in this step.
    pub named_file_bounds: Option<(usize, usize)>,
    pub separated_answer: bool,
    pub continuation_part_index: Option<usize>,
}

impl ProjectionMetadata {
    pub(crate) fn gap_bytes(&self) -> usize {
        self.prior_gap.as_ref().map_or(0, |(id, _)| id.len())
    }

    fn resident_bytes(&self) -> usize {
        size_of::<Part>() + self.gap_bytes()
    }
}

impl crate::Message {
    /// Usage metadata follows all native fragments, outside display and stream limits.
    pub fn display_parts(&self) -> &[Part] {
        match self.parts.split_last() {
            Some((Part::PriorUsage(_), parts)) => parts,
            _ => &self.parts,
        }
    }

    pub fn projection(&self) -> Option<&ProjectionMetadata> {
        match self.parts.last() {
            Some(Part::PriorUsage(metadata)) => Some(metadata),
            _ => None,
        }
    }

    fn append_fragment(&mut self, part: Part) {
        self.parts.insert(self.display_parts().len(), part);
    }
}

impl std::ops::Deref for ProjectionMetadata {
    type Target = Usage;
    fn deref(&self) -> &Usage {
        &self.prior
    }
}
