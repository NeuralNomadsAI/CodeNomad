//! `memory/contract.ts` + `memory/model.ts` + the projections of `memory/service.ts`:
//! limits, safe business errors, zod-equivalent validation and content revisions.

use crate::shared::js_space;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const GLOBAL_LIMIT: usize = 60;
pub const PROJECT_LIMIT: usize = 200;
pub const TITLE_LIMIT: usize = 60;
pub const TEXT_LIMIT: usize = 2000;
pub const INSTRUCTIONS_LIMIT: usize = 8000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Project,
}
impl Scope {
    pub fn parse(value: &str) -> Option<Scope> {
        match value {
            "global" => Some(Scope::Global),
            "project" => Some(Scope::Project),
            _ => None,
        }
    }
    pub fn limit(self) -> usize {
        match self {
            Scope::Global => GLOBAL_LIMIT,
            Scope::Project => PROJECT_LIMIT,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Code {
    Disabled,
    Full,
    Conflict,
    Invalid,
    Unreadable,
    GitUnavailable,
    Malformed,
}
impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::Disabled => "disabled",
            Code::Full => "full",
            Code::Conflict => "conflict",
            Code::Invalid => "invalid",
            Code::Unreadable => "unreadable",
            Code::GitUnavailable => "git_unavailable",
            Code::Malformed => "malformed",
        }
    }
    /// `memoryErrorReply` status table.
    pub fn status(self) -> u16 {
        match self {
            Code::Disabled => 403,
            Code::Full | Code::Conflict => 409,
            Code::Invalid => 400,
            Code::Unreadable | Code::GitUnavailable => 503,
            Code::Malformed => 422,
        }
    }
}

/// `MemoryError`: only the code (and safe capacity titles) ever leave the server.
#[derive(Clone, Debug, PartialEq)]
pub struct MemoryError {
    pub code: Code,
    pub message: &'static str,
    pub titles: Option<Vec<String>>,
}
pub fn fail(code: Code, message: &'static str) -> MemoryError {
    MemoryError { code, message, titles: None }
}
pub type Result<T> = std::result::Result<T, MemoryError>;
pub fn check(cancel: Option<&tokio_util::sync::CancellationToken>) -> Result<()> {
    if cancel.is_some_and(|c| c.is_cancelled()) {
        Err(fail(Code::Unreadable, "Memory request cancelled"))
    } else {
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    pub title: String,
    pub kind: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub text: String,
    pub created_at: String,
    pub updated_at: String,
    pub session_id: String,
}

const KINDS: [&str; 3] = ["fact", "preference", "reference"];
fn control(value: &str) -> bool {
    value.bytes().any(|b| b <= 0x1f || b == 0x7f)
}
/// zod 4 string lengths count Unicode code points.
pub fn points(value: &str) -> usize {
    if value.is_ascii() { value.len() } else { value.chars().count() }
}
pub fn valid_id_shape(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..].iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
}
pub fn valid_id(value: &str) -> bool {
    if !valid_id_shape(value) {
        return false;
    }
    let bytes = value.as_bytes();
    match bytes.len() {
        3 => !matches!(
            [bytes[0].to_ascii_lowercase(), bytes[1].to_ascii_lowercase(), bytes[2].to_ascii_lowercase()],
            [b'c', b'o', b'n'] | [b'p', b'r', b'n'] | [b'a', b'u', b'x'] | [b'n', b'u', b'l']
        ),
        4 => {
            let prefix = [bytes[0].to_ascii_lowercase(), bytes[1].to_ascii_lowercase(), bytes[2].to_ascii_lowercase()];
            !(matches!(prefix, [b'c', b'o', b'm'] | [b'l', b'p', b't']) && (b'1'..=b'9').contains(&bytes[3]))
        }
        _ => true,
    }
}
/// zod 4 `z.string().datetime({ offset: true })`.
pub fn valid_datetime(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return false;
    }
    let digit = |x: u8| x.checked_sub(b'0').filter(|&d| d < 10).map(u16::from);
    let num2 = |i: usize| Some(digit(b[i])? * 10 + digit(b[i + 1])?);
    let (Some(y_hi), Some(y_lo), Some(month), Some(day), Some(hour), Some(min), Some(sec)) =
        (num2(0), num2(2), num2(5), num2(8), num2(11), num2(14), num2(17))
    else {
        return false;
    };
    let year = y_hi * 100 + y_lo;
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    if !(1..=max_day).contains(&day) || hour > 23 || min > 59 || sec > 59 {
        return false;
    }
    let mut rest = &b[19..];
    if rest.first() == Some(&b'.') {
        let frac = rest[1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if frac == 0 {
            return false;
        }
        rest = &rest[1 + frac..];
    }
    match rest {
        [b'Z'] => true,
        [b'+' | b'-', h0, h1, b':', m0, m1] => {
            let (Some(h0), Some(h1), Some(m0), Some(m1)) = (digit(*h0), digit(*h1), digit(*m0), digit(*m1)) else {
                return false;
            };
            h0 * 10 + h1 <= 23 && m0 * 10 + m1 <= 59
        }
        _ => false,
    }
}
fn valid_title(value: &str) -> bool {
    points(value) <= TITLE_LIMIT && value.chars().any(|c| !js_space(c)) && !control(value)
}
fn valid_content(title: &str, kind: &str, text: &str) -> bool {
    valid_title(title) && KINDS.contains(&kind) && points(text) <= TEXT_LIMIT
}

/// `validateMemoryContent`: a strict `{ title, type, text }` object.
pub fn content(value: &Value) -> Result<Content> {
    let invalid = || fail(Code::Invalid, "Invalid memory content");
    let object = value.as_object().filter(|o| o.len() == 3).ok_or_else(invalid)?;
    let field = |name: &str| object.get(name).and_then(Value::as_str).ok_or_else(invalid);
    let (title, kind, text) = (field("title")?, field("type")?, field("text")?);
    if !valid_content(title, kind, text) {
        return Err(invalid());
    }
    Ok(Content { title: title.to_owned(), kind: kind.to_owned(), text: text.to_owned() })
}

/// `validateMemoryEntry(value, code)`.
pub fn validate(entry: &Entry, code: Code) -> Result<()> {
    let ok = valid_content(&entry.title, &entry.kind, &entry.text)
        && valid_id(&entry.id)
        && valid_datetime(&entry.created_at)
        && valid_datetime(&entry.updated_at)
        && (1..=200).contains(&points(&entry.session_id))
        && !control(&entry.session_id);
    if ok { Ok(()) } else { Err(fail(code, "Invalid memory entry")) }
}

/// `memoryRevision`: SHA-256 of the JSON array of every field.
pub fn revision(e: &Entry) -> String {
    struct ShaWriter(Sha256);
    impl std::io::Write for ShaWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.update(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut w = ShaWriter(Sha256::new());
    serde_json::to_writer(&mut w, &[&e.id, &e.title, &e.kind, &e.text, &e.created_at, &e.updated_at, &e.session_id])
        .expect("JSON array");
    format!("{:x}", w.0.finalize())
}

/// `JSON.stringify` of strings: serde_json escapes the same set except that JS
/// leaves U+2028/U+2029 raw too, as serde_json does; both use lowercase `\u00xx`.
pub fn js_json(value: &Value) -> String {
    serde_json::to_string(value).expect("JSON value")
}

pub fn versioned(e: &Entry) -> Value {
    json!({"id":e.id,"title":e.title,"type":e.kind,"text":e.text,"createdAt":e.created_at,
        "updatedAt":e.updated_at,"sessionId":e.session_id,"revision":revision(e)})
}
pub fn header(e: &Entry) -> Value {
    json!({"title":e.title,"type":e.kind})
}
pub fn reviewed(e: &Entry, flagged: bool) -> Value {
    let mut v = versioned(e);
    v["flagged"] = json!(flagged);
    if flagged {
        v["warning"] = json!("suspected_injection");
    }
    v
}

/// `memoryErrorReply` body.
pub fn error_body(e: &MemoryError) -> Value {
    let message = if e.code == Code::Full {
        "Memory is full. Merge or delete entries before retrying.".to_owned()
    } else {
        format!("Memory operation failed: {}", e.code.as_str())
    };
    let mut body = json!({"code": e.code.as_str(), "error": message});
    if let Some(titles) = &e.titles {
        body["titles"] = json!(titles);
    }
    body
}
