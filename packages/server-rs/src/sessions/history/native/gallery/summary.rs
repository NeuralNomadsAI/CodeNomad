//! What the gallery reads of one stored assistant message, as `imageCalls` in
//! `assets-gallery-proof.ts` and `listed` in `assets-store.ts` do. Nothing else of it is kept.
use super::super::{
    gallery_image::{is_gallery_mime, is_mime},
    media::{is_tool_file_ref, ref_hash, settled_tool_content},
    project::ReadError,
};
use super::paths::{Paths, home_relative};
use serde_json::{Number, Value};
use sha2::{Digest, Sha256};
use std::rc::Rc;

const PROMPT_BYTES: usize = 8192;
const LIST_LIMIT: usize = 100_000;

pub(super) fn is_image_tool(name: Option<&str>) -> bool {
    matches!(name, Some("generate_image" | "experimental_image_generate"))
}

/// The times of a tool part.
#[derive(Clone)]
pub(super) struct Times {
    ran: Option<Number>,
    completed: Option<Number>,
    created: Option<Number>,
}

impl Times {
    fn of(part: &Value) -> Result<Self, ReadError> {
        let time = |key: &str| match part["time"].get(key) {
            None => Ok(None),
            Some(Value::Number(number)) => Ok(Some(number.clone())),
            // The plugin's comparisons would coerce it.
            Some(_) => Err(ReadError::Fallback("gallery_time")),
        };
        Ok(Self { ran: time("ran")?, completed: time("completed")?, created: time("created")? })
    }

    /// `NaN` when missing, which compares as the plugin's missing time does.
    pub(super) fn ran(&self) -> f64 {
        self.ran.as_ref().and_then(Number::as_f64).unwrap_or(f64::NAN)
    }

    pub(super) fn completed(&self) -> f64 {
        self.completed.as_ref().and_then(Number::as_f64).unwrap_or(f64::NAN)
    }

    /// `interval`: missing or inconsistent times give none.
    pub(super) fn interval(&self) -> Option<(f64, f64)> {
        let (start, end) = (self.ran(), self.completed());
        (start <= end).then_some((start, end))
    }

    /// `operationTime`, as stored.
    pub(super) fn operation(&self) -> Option<&Number> {
        self.ran.as_ref().or(self.created.as_ref())
    }
}

/// One image generation: a direct tool part, or an entry of a Code Mode `execute` part.
pub(super) struct Call {
    pub(super) seq: i64,
    pub(super) part: usize,
    /// Its place in `toolCalls`; a direct tool part has none.
    pub(super) index: Option<usize>,
    pub(super) part_id: String,
    pub(super) status: &'static str,
    pub(super) job: Option<String>,
    pub(super) stem: Option<String>,
    /// Cut to 8 KiB, and whether it was.
    pub(super) prompt: Option<(String, bool)>,
    /// The `images` of its input, `None` for those that name no file.
    pub(super) refs: Vec<Option<String>>,
    pub(super) model: Option<String>,
    pub(super) times: Times,
}

/// One image file a `read` tool returned.
pub(super) struct Image {
    pub(super) part: usize,
    pub(super) index: usize,
    pub(super) digest: String,
    pub(super) mime: String,
    pub(super) name: Option<String>,
    /// The hash of the blob its stored URI refers to.
    pub(super) blob: Option<String>,
    pub(super) times: Times,
}

pub(super) struct Message {
    pub(super) id: String,
    pub(super) seq: i64,
    pub(super) calls: Vec<Rc<Call>>,
    pub(super) images: Vec<Image>,
    /// The blobs any listed tool file refers to.
    pub(super) blobs: Vec<String>,
    /// Whether the plugin's projection of the image calls fits one notice row.
    pub(super) projectable: bool,
}

fn status(value: &Value) -> &'static str {
    match value.as_str() {
        Some("streaming") => "streaming",
        Some("running") => "running",
        Some("completed") => "completed",
        Some("error") => "error",
        _ => "unknown",
    }
}

fn string(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn prompt(input: &Value) -> Option<(String, bool)> {
    let prompt = input["prompt"].as_str()?;
    let mut end = prompt.len().min(PROMPT_BYTES);
    while !prompt.is_char_boundary(end) {
        end -= 1;
    }
    Some((prompt[..end].to_owned(), end < prompt.len()))
}

/// `/^(https?|data):/i`
fn is_url(name: &str) -> bool {
    name.split_once(':')
        .is_some_and(|(scheme, _)| ["http", "https", "data"].iter().any(|known| scheme.eq_ignore_ascii_case(known)))
}

/// What a call of the part at `part` takes from its input, whichever form the call has.
fn call(tool: &Value, seq: i64, part: usize, input: &Value) -> Result<Call, ReadError> {
    let part_id = match &tool["id"] {
        Value::Null => String::new(),
        Value::String(id) => id.clone(),
        _ => return Err(ReadError::Fallback("gallery_part_id")),
    };
    let refs = input["images"].as_array().into_iter().flatten();
    Ok(Call {
        seq,
        part,
        index: None,
        part_id,
        status: "unknown",
        job: None,
        stem: None,
        prompt: prompt(input),
        refs: refs.map(|name| name.as_str().filter(|name| !is_url(name)).map(str::to_owned)).collect(),
        model: None,
        times: Times::of(tool)?,
    })
}

fn image_calls(tool: &Value, seq: i64, part: usize, paths: &Paths, calls: &mut Vec<Rc<Call>>) -> Result<(), ReadError> {
    let state = &tool["state"];
    if is_image_tool(tool["name"].as_str()) {
        let metadata = &state["metadata"];
        let status = status(&state["status"]);
        let stem = match metadata["path"].as_str() {
            Some(path) if status == "completed" => paths.norm(path).ok(),
            _ => None,
        };
        let job = metadata["jobID"].as_str().filter(|job| !crate::shared::js_trim(job).is_empty()).map(str::to_owned);
        let model = string(&metadata["model"]);
        calls.push(Rc::new(Call { status, job, stem, model, ..call(tool, seq, part, &state["input"])? }));
    } else if tool["name"] == "execute" {
        for (index, entry) in state["metadata"]["toolCalls"].as_array().into_iter().flatten().enumerate() {
            if !is_image_tool(entry["tool"].as_str()) {
                continue;
            }
            let input = &entry["input"];
            let status = status(&entry["status"]);
            let stem = match input["path"].as_str() {
                Some(path) if status == "completed" && !home_relative(path) => {
                    paths.resolve(path).ok().flatten().and_then(|file| paths.stem_of(&file).ok())
                }
                _ => None,
            };
            let model = string(&input["model"]);
            calls.push(Rc::new(Call { index: Some(index), status, stem, model, ..call(tool, seq, part, input)? }));
        }
    }
    Ok(())
}

pub(super) fn summarize(message: &Value, id: &str, seq: i64, paths: &Paths) -> Result<Message, ReadError> {
    let too_many = ReadError::Fallback("gallery_content");
    let Some(parts) = message["content"].as_array().filter(|parts| parts.len() <= LIST_LIMIT) else {
        return Err(too_many);
    };
    let mut summary =
        Message { id: id.to_owned(), seq, calls: Vec::new(), images: Vec::new(), blobs: Vec::new(), projectable: true };
    let mut files = 0usize;
    for (part, tool) in parts.iter().enumerate().filter(|(_, tool)| tool["type"] == "tool") {
        // The projection keeps only these parts; `Reader::load` measures it when there is one.
        summary.projectable &= !(tool["name"] == "execute" || is_image_tool(tool["name"].as_str()));
        image_calls(tool, seq, part, paths, &mut summary.calls)?;
        let content = tool["state"]["content"].as_array().map_or(&[][..], Vec::as_slice);
        if content.len() > LIST_LIMIT {
            return Err(too_many);
        }
        let settled = settled_tool_content(tool).is_some();
        for (index, file) in content.iter().enumerate() {
            let (Some(uri), Some(mime)) = (file["uri"].as_str(), file["mime"].as_str()) else { continue };
            if file["type"] != "file" || !is_mime(mime) {
                continue;
            }
            files += 1;
            if files >= LIST_LIMIT {
                return Err(too_many);
            }
            let blob = ref_hash(file.get("uri")).filter(|_| settled && is_tool_file_ref(file)).map(str::to_owned);
            summary.blobs.extend(blob.clone());
            if tool["name"] == "read" && is_gallery_mime(mime) {
                summary.images.push(Image {
                    part,
                    index,
                    digest: format!("{:x}", Sha256::digest(uri.as_bytes())),
                    mime: mime.to_owned(),
                    name: string(&file["name"]),
                    blob,
                    times: Times::of(tool)?,
                });
            }
        }
    }
    Ok(summary)
}
