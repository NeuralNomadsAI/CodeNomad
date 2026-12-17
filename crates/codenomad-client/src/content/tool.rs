use super::{
    Picture,
    size::{bounded_tool_json, resident_json},
    tool_live,
};
use serde_json::Value;
use std::mem::size_of;

#[derive(Clone, Debug, PartialEq)]
pub struct Shell {
    pub command: String,
    pub status: String,
    pub exit: Option<i64>,
    pub output: Option<String>,
    pub created: Option<u64>,
    pub completed: Option<u64>,
}

impl Shell {
    pub(crate) fn resident_bytes(&self) -> usize {
        size_of::<Self>() + self.command.len() + self.status.len()
    }

    pub(crate) fn min_resident_bytes(&self) -> usize {
        size_of::<Self>() + self.status.len()
    }

    pub(crate) fn output_bytes(&self) -> usize {
        self.output.as_ref().map_or(0, String::len)
    }

    pub(crate) fn with_resident_budget(&self, budget: usize) -> Self {
        if self.resident_bytes() <= budget {
            return self.clone();
        }
        let max_cmd = budget.saturating_sub(self.min_resident_bytes());
        let end = self
            .command
            .floor_char_boundary(self.command.len().min(max_cmd));
        Self {
            command: self.command[..end].to_owned(),
            status: self.status.clone(),
            exit: self.exit,
            output: self.output.clone(),
            created: self.created,
            completed: self.completed,
        }
    }

    /// Synthesize a passive `Tool` view for the shared shell renderer.
    /// `failure` carries the localized notice for cancelled, timed-out, or non-zero exits.
    pub fn as_tool(&self, id: &str, failure: Option<String>) -> Tool {
        let status = if self.status == "running" {
            "running"
        } else if failure.is_some() {
            "error"
        } else {
            "completed"
        };
        let input = serde_json::json!({ "command": self.command });
        let metadata = match &self.output {
            Some(output) => serde_json::json!({ "output": output }),
            None => serde_json::json!({}),
        };
        let output = if status == "completed" {
            self.output.clone().unwrap_or_default()
        } else {
            String::new()
        };
        let error = failure.unwrap_or_default();
        let (in_n, in_b) = resident_json(&input);
        let (md_n, md_b) = resident_json(&metadata);
        let bytes =
            size_of::<Tool>() + id.len() + "shell".len() + status.len() + in_n + in_b + md_n;
        let output_bytes = md_b + error.len() + output.len();
        Tool {
            part_index: None,
            tool_ordinal: None,
            id: id.into(),
            name: "shell".into(),
            status: status.into(),
            input,
            metadata,
            output,
            error,
            started: self.created,
            message_created: self.created,
            ended: self.completed,
            pictures: Vec::new(),
            stream: Default::default(),
            bytes,
            output_bytes,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub part_index: Option<usize>,
    pub tool_ordinal: Option<usize>,
    pub id: String,
    pub name: String,
    pub status: String,
    pub input: Value,
    pub metadata: Value,
    pub output: String,
    pub error: String,
    pub started: Option<u64>,
    pub message_created: Option<u64>,
    pub ended: Option<u64>,
    pub pictures: Vec<Picture>,
    pub(super) stream: tool_live::StreamState,
    pub(super) bytes: usize,
    pub(super) output_bytes: usize,
}

impl Tool {
    pub(super) fn is_active(&self) -> bool {
        matches!(self.status.as_str(), "pending" | "streaming" | "running")
    }

    pub fn retained_bytes(&self) -> usize {
        self.bytes + self.output_bytes + self.media_bytes()
    }

    pub(crate) fn resident_bytes(&self) -> usize {
        self.bytes
    }

    pub(crate) fn min_resident_bytes(&self) -> usize {
        self.id.len()
            + self.name.len()
            + self.status.len()
            + size_of::<Tool>()
            + 2 * size_of::<Value>()
    }

    pub(crate) fn with_resident_budget(&self, budget: usize) -> Self {
        if self.bytes <= budget {
            return self.clone();
        }
        let base_bytes = self.id.len() + self.name.len() + self.status.len() + size_of::<Tool>();
        let min_bytes = base_bytes + 2 * size_of::<Value>();
        let rem = budget.saturating_sub(min_bytes);
        let (input, metadata, in_n, in_b, md_n, md_b) =
            bounded_tool_json(&self.input, &self.metadata, rem, usize::MAX);
        Self {
            part_index: self.part_index,
            tool_ordinal: self.tool_ordinal,
            id: self.id.clone(),
            name: self.name.clone(),
            status: self.status.clone(),
            input,
            metadata,
            output_bytes: md_b + self.error.len() + self.output.len(),
            output: self.output.clone(),
            error: self.error.clone(),
            started: self.started,
            message_created: self.message_created,
            ended: self.ended,
            pictures: self.pictures.clone(),
            stream: Default::default(),
            bytes: base_bytes + in_n + in_b + md_n,
        }
    }

    pub fn with_budget(&self, budget: usize) -> Self {
        if self.retained_bytes() <= budget {
            return self.clone();
        }
        let status = if self.status.len() <= 64 {
            self.status.clone()
        } else {
            "unknown".into()
        };
        let base_bytes = self.id.len() + self.name.len() + status.len() + size_of::<Tool>();
        let null_node = size_of::<Value>();
        let mut rem = budget.saturating_sub(base_bytes + 2 * null_node);

        let take_str = |src: &str, rem: &mut usize| -> String {
            if src.is_empty() || *rem == 0 {
                return String::new();
            }
            let keep = src.len().min(*rem);
            let end = src.floor_char_boundary(keep);
            *rem -= end;
            src[..end].to_owned()
        };

        let mut take_json = |value: &Value| {
            let (nodes, text) = resident_json(value);
            let extra = nodes - null_node + text;
            if extra <= rem {
                rem -= extra;
                (value.clone(), nodes, text)
            } else {
                (Value::Null, null_node, 0)
            }
        };
        let (input, in_n, in_b) = take_json(&self.input);
        let (metadata, md_n, md_b) = take_json(&self.metadata);

        let error = take_str(&self.error, &mut rem);
        let output = take_str(&self.output, &mut rem);

        Self {
            part_index: self.part_index,
            tool_ordinal: self.tool_ordinal,
            id: self.id.clone(),
            name: self.name.clone(),
            status,
            input,
            metadata,
            output_bytes: md_b + error.len() + output.len(),
            output,
            error,
            started: self.started,
            message_created: self.message_created,
            ended: self.ended,
            pictures: Vec::new(),
            stream: Default::default(),
            bytes: base_bytes + in_n + in_b + md_n,
        }
    }

    pub(super) fn media_bytes(&self) -> usize {
        self.pictures
            .iter()
            .map(|item| {
                size_of::<Picture>()
                    + item.mime.len()
                    + item.name.as_ref().map_or(0, String::len)
                    + item.source.retained_bytes()
            })
            .sum()
    }
}
