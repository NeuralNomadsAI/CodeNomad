//! Closed semantic page operations for native WebViews.
//!
//! The host maps each operation to fixed protocol calls or the DOM reader, which `WebKit` runs in
//! an isolated world and Android's `WebView` in the page's own.
//! Only the session preview's `Evaluate` operation takes agent JavaScript.
use crate::WebViewError;
use std::time::Instant;

const MAX_SAFE_INT: u64 = 9_007_199_254_740_991;
const MAX_COORD: f64 = 10_000_000.0;
const MAX_HANDLE_LEN: usize = 512;
const MAX_TEXT_ARG_LEN: usize = 200_000;
pub const MAX_SCRIPT_UNITS: usize = 100_000;

#[derive(Clone, Debug, PartialEq)]
pub enum PageArg {
    String(String),
    Bool(bool),
    Strings(Vec<String>),
    Handle(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointerEvent {
    pub kind: &'static str,
    pub x: f64,
    pub y: f64,
    pub button: Option<&'static str>,
    pub buttons: Option<u32>,
    pub click_count: Option<u32>,
    pub modifiers: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WheelEvent {
    pub x: f64,
    pub y: f64,
    pub delta_x: f64,
    pub delta_y: f64,
    pub modifiers: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct KeyboardEvent {
    pub kind: &'static str,
    pub key: String,
    pub code: String,
    pub windows_virtual_key_code: u32,
    pub modifiers: u32,
    pub text: Option<String>,
    pub location: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PageOp {
    Tree,
    Viewport,
    ReleaseHandles,
    Checkpoint,
    History {
        /// Retain the origin and both neighbours for this traversal on WebKit.
        capture: bool,
    },
    Resolve {
        node: u64,
    },
    ScrollIntoView {
        node: u64,
    },
    Geometry {
        node: u64,
    },
    HitTest {
        x: i64,
        y: i64,
    },
    Call {
        function: &'static str,
        handle: Option<String>,
        args: Vec<PageArg>,
    },
    Evaluate {
        script: String,
        handle: Option<String>,
        deadline: Instant,
    },
    Pointer(PointerEvent),
    Wheel(WheelEvent),
    Keyboard(KeyboardEvent),
    InsertText {
        handle: String,
        text: String,
    },
    Screenshot,
    SetFileChooserIntercept {
        enabled: bool,
    },
    DescribeFileInput {
        node: u64,
    },
    SetFileInputFiles {
        node: u64,
        files: Vec<String>,
    },
    ResponseBody {
        request: String,
        session: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArgRule {
    String,
    Bool,
    Strings,
    Handle,
}

fn function_signature(name: &str) -> Option<(bool, &'static [ArgRule])> {
    use ArgRule::{Bool, Handle, String as Str, Strings};
    Some(match name {
        "option-click" | "programmatic-click" | "file-input" | "focus" | "describe" | "field"
        | "delete-selection" | "read-value" | "checked-state" => (true, &[]),
        "select" | "select-values" => (true, &[Strings]),
        "prepare" => (true, &[Bool]),
        "set-value" => (true, &[Str, Bool]),
        "receives" | "receives-wheel" => (true, &[Handle]),
        "contains" | "body-text-includes" => (true, &[Str]),
        "active-element" | "document-root" | "input-acceptance" => (false, &[]),
        _ => return None,
    })
}

fn valid_handle(handle: &str) -> bool {
    !handle.is_empty() && handle.len() <= MAX_HANDLE_LEN
}

fn valid_coord(value: f64) -> bool {
    value.is_finite() && value.abs() <= MAX_COORD
}

impl PageOp {
    pub fn validate(&self) -> Result<(), WebViewError> {
        match self {
            Self::Tree
            | Self::Viewport
            | Self::ReleaseHandles
            | Self::Checkpoint
            | Self::History { .. }
            | Self::Screenshot
            | Self::SetFileChooserIntercept { .. } => Ok(()),
            Self::Resolve { node }
            | Self::ScrollIntoView { node }
            | Self::Geometry { node }
            | Self::DescribeFileInput { node } => {
                if *node == 0 || *node > MAX_SAFE_INT {
                    return Err(WebViewError::InvalidBounds);
                }
                Ok(())
            }
            Self::SetFileInputFiles { node, files } => {
                Self::DescribeFileInput { node: *node }.validate()?;
                if !(1..=8).contains(&files.len())
                    || files
                        .iter()
                        .any(|file| !std::path::Path::new(file).is_absolute())
                {
                    return Err(WebViewError::InvalidBounds);
                }
                Ok(())
            }
            Self::HitTest { x, y } => {
                if x.unsigned_abs() > MAX_COORD as u64 || y.unsigned_abs() > MAX_COORD as u64 {
                    return Err(WebViewError::InvalidBounds);
                }
                Ok(())
            }
            Self::Call {
                function,
                handle,
                args,
            } => {
                let Some((needs_handle, rules)) = function_signature(function) else {
                    return Err(WebViewError::UnsupportedPlatform);
                };
                if needs_handle {
                    if !handle.as_deref().is_some_and(valid_handle) {
                        return Err(WebViewError::InvalidBounds);
                    }
                } else if handle.is_some() {
                    return Err(WebViewError::InvalidBounds);
                }
                if args.len() != rules.len() {
                    return Err(WebViewError::InvalidBounds);
                }
                for (arg, rule) in args.iter().zip(rules.iter()) {
                    let ok = match (arg, rule) {
                        (PageArg::String(s), ArgRule::String) => s.len() <= MAX_TEXT_ARG_LEN,
                        (PageArg::Bool(_), ArgRule::Bool) => true,
                        (PageArg::Strings(items), ArgRule::Strings) => {
                            items.len() <= 512 && items.iter().all(|s| s.len() <= 4096)
                        }
                        (PageArg::Handle(h), ArgRule::Handle) => valid_handle(h),
                        _ => false,
                    };
                    if !ok {
                        return Err(WebViewError::InvalidBounds);
                    }
                }
                Ok(())
            }
            Self::Evaluate { script, handle, .. } => {
                if script.len() > MAX_SCRIPT_UNITS
                    && (script.len() > MAX_SCRIPT_UNITS.saturating_mul(3)
                        || script.encode_utf16().nth(MAX_SCRIPT_UNITS).is_some())
                    || handle
                        .as_deref()
                        .is_some_and(|handle| !valid_handle(handle))
                {
                    return Err(WebViewError::InvalidBounds);
                }
                Ok(())
            }
            Self::Pointer(ev) => {
                if !matches!(ev.kind, "mouseMoved" | "mousePressed" | "mouseReleased")
                    || !valid_coord(ev.x)
                    || !valid_coord(ev.y)
                    || ev
                        .button
                        .is_some_and(|b| !matches!(b, "left" | "right" | "middle" | "none"))
                    || ev.buttons.is_some_and(|b| b > 7)
                    || ev.click_count.is_some_and(|c| c > 3)
                    || ev.modifiers > 15
                {
                    return Err(WebViewError::InvalidBounds);
                }
                Ok(())
            }
            Self::Wheel(ev) => {
                if !valid_coord(ev.x)
                    || !valid_coord(ev.y)
                    || !valid_coord(ev.delta_x)
                    || !valid_coord(ev.delta_y)
                    || ev.modifiers > 15
                {
                    return Err(WebViewError::InvalidBounds);
                }
                Ok(())
            }
            Self::Keyboard(ev) => {
                if !matches!(ev.kind, "keyDown" | "rawKeyDown" | "keyUp")
                    || ev.key.len() > 256
                    || ev.code.len() > 256
                    || ev.text.as_ref().is_some_and(|t| t.len() > 256)
                    || ev.windows_virtual_key_code > 65_535
                    || ev.modifiers > 15
                    || ev.location.is_some_and(|l| l > 3)
                {
                    return Err(WebViewError::InvalidBounds);
                }
                Ok(())
            }
            Self::InsertText { handle, text } => {
                if !valid_handle(handle) || text.len() > MAX_TEXT_ARG_LEN {
                    return Err(WebViewError::InvalidBounds);
                }
                Ok(())
            }
            Self::ResponseBody { request, session } => {
                if request.is_empty()
                    || request.len() > 256
                    || session
                        .as_ref()
                        .is_some_and(|s| s.is_empty() || s.len() > 256)
                {
                    return Err(WebViewError::InvalidBounds);
                }
                Ok(())
            }
        }
    }
}

#[cfg(any(
    test,
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "android"
))]
fn push_json_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Serialize a validated operation into the JSON request payload accepted by `read.generated.js`.
#[cfg(any(
    test,
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "android"
))]
pub(crate) fn webkit_request_json(
    op: &PageOp,
    expected_document: Option<&str>,
) -> Result<String, WebViewError> {
    op.validate()?;
    let mut out = String::from("{");
    match op {
        PageOp::Tree => out.push_str(r#""op":"tree""#),
        PageOp::Viewport => out.push_str(r#""op":"viewport""#),
        PageOp::ReleaseHandles => out.push_str(r#""op":"release-handles""#),
        PageOp::Checkpoint => out.push_str(r#""op":"checkpoint""#),
        PageOp::Resolve { node } => {
            out.push_str(&format!(r#""op":"resolve","node":{node}"#));
        }
        PageOp::ScrollIntoView { node } => {
            out.push_str(&format!(r#""op":"scroll-into-view","node":{node}"#));
        }
        PageOp::Geometry { node } => {
            out.push_str(&format!(r#""op":"geometry","node":{node}"#));
        }
        PageOp::HitTest { x, y } => {
            out.push_str(&format!(r#""op":"hit-test","x":{x},"y":{y}"#));
        }
        PageOp::InsertText { handle, text } => {
            out.push_str(r#""op":"insert-text","handle":"#);
            push_json_string(&mut out, handle);
            out.push_str(r#","text":"#);
            push_json_string(&mut out, text);
        }
        PageOp::Call {
            function,
            handle,
            args,
        } => {
            out.push_str(r#""op":"call","function":"#);
            push_json_string(&mut out, function);
            if let Some(handle) = handle {
                out.push_str(r#","handle":"#);
                push_json_string(&mut out, handle);
            }
            out.push_str(r#","args":["#);
            for (index, arg) in args.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                match arg {
                    PageArg::String(s) => push_json_string(&mut out, s),
                    PageArg::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
                    PageArg::Strings(items) => {
                        out.push('[');
                        for (i, item) in items.iter().enumerate() {
                            if i > 0 {
                                out.push(',');
                            }
                            push_json_string(&mut out, item);
                        }
                        out.push(']');
                    }
                    PageArg::Handle(h) => {
                        out.push_str(r#"{"handle":"#);
                        push_json_string(&mut out, h);
                        out.push('}');
                    }
                }
            }
            out.push(']');
        }
        // macOS and Linux send pointer and wheel input natively before this; Android and iOS
        // have the reader dispatch it, with the primary button and single clicks only.
        PageOp::Pointer(event) => {
            if matches!(event.button, Some("right" | "middle"))
                || event.click_count.is_some_and(|count| count > 1)
            {
                return Err(WebViewError::UnsupportedPlatform);
            }
            out.push_str(&format!(
                r#""op":"pointer","event":{{"type":"{}","x":{},"y":{},"modifiers":{}"#,
                event.kind, event.x, event.y, event.modifiers
            ));
            if let Some(button) = event.button {
                out.push_str(&format!(r#","button":"{button}""#));
            }
            if let Some(buttons) = event.buttons {
                out.push_str(&format!(r#","buttons":{buttons}"#));
            }
            out.push('}');
        }
        PageOp::Wheel(event) => {
            out.push_str(&format!(
                r#""op":"wheel","event":{{"type":"mouseWheel","x":{},"y":{},"deltaX":{},"deltaY":{},"modifiers":{}}}"#,
                event.x, event.y, event.delta_x, event.delta_y, event.modifiers
            ));
        }
        PageOp::Keyboard(_)
        | PageOp::Screenshot
        | PageOp::History { .. }
        | PageOp::SetFileChooserIntercept { .. }
        | PageOp::DescribeFileInput { .. }
        | PageOp::SetFileInputFiles { .. }
        | PageOp::ResponseBody { .. }
        | PageOp::Evaluate { .. } => return Err(WebViewError::UnsupportedPlatform),
    }
    if let Some(doc) = expected_document {
        if doc.is_empty() || doc.len() > 128 {
            return Err(WebViewError::InvalidBounds);
        }
        out.push_str(r#","expectedDocument":"#);
        push_json_string(&mut out, doc);
    }
    out.push('}');
    Ok(out)
}

#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "android"
))]
pub(crate) fn webkit_script(
    op: &PageOp,
    expected_document: Option<&str>,
) -> Result<String, WebViewError> {
    let request = webkit_request_json(op, expected_document)?;
    let mut script = String::with_capacity(request.len() + 64 + crate::WEBKIT_READ_PROGRAM.len());
    script.push_str("(() => { const request = ");
    push_json_string(&mut script, &request);
    script.push(';');
    script.push_str(crate::WEBKIT_READ_PROGRAM);
    script.push_str("})()");
    Ok(script)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_operations_refuse_unknown_functions_and_bad_args() {
        assert_eq!(
            PageOp::Call {
                function: "mark-input",
                handle: None,
                args: Vec::new(),
            }
            .validate(),
            Err(WebViewError::UnsupportedPlatform)
        );
        assert_eq!(
            PageOp::Call {
                function: "Runtime.evaluate",
                handle: None,
                args: Vec::new(),
            }
            .validate(),
            Err(WebViewError::UnsupportedPlatform)
        );
        assert_eq!(
            PageOp::Call {
                function: "select",
                handle: Some("h".into()),
                args: vec![PageArg::String("wrong".into())],
            }
            .validate(),
            Err(WebViewError::InvalidBounds)
        );
        assert_eq!(
            PageOp::Resolve { node: 0 }.validate(),
            Err(WebViewError::InvalidBounds)
        );
        assert_eq!(
            PageOp::Pointer(PointerEvent {
                kind: "mouseMoved",
                x: f64::NAN,
                y: 0.0,
                button: None,
                buttons: None,
                click_count: None,
                modifiers: 0,
            })
            .validate(),
            Err(WebViewError::InvalidBounds)
        );
    }

    #[test]
    fn webkit_request_json_encodes_calls_and_escapes_hostile_strings() {
        let json = webkit_request_json(
            &PageOp::Call {
                function: "set-value",
                handle: Some("h1".into()),
                args: vec![
                    PageArg::String("\";</script>\u{2028}".into()),
                    PageArg::Bool(false),
                ],
            },
            Some("doc-1"),
        )
        .unwrap();
        assert!(json.contains(r#""op":"call""#));
        assert!(json.contains(r#""expectedDocument":"doc-1""#));
        assert!(!json.contains("</script>"));
        assert!(!json.contains('\u{2028}'));
        assert_eq!(
            webkit_request_json(&PageOp::Screenshot, None),
            Err(WebViewError::UnsupportedPlatform)
        );
        assert_eq!(
            webkit_request_json(&PageOp::DescribeFileInput { node: 42 }, None),
            Err(WebViewError::UnsupportedPlatform)
        );
    }

    #[test]
    fn webkit_request_json_encodes_primary_pointer_and_wheel_input() {
        let pointer = |button, click_count| {
            PageOp::Pointer(PointerEvent {
                kind: "mousePressed",
                x: 10.5,
                y: 20.0,
                button: Some(button),
                buttons: Some(1),
                click_count: Some(click_count),
                modifiers: 8,
            })
        };
        assert_eq!(
            webkit_request_json(&pointer("left", 1), Some("doc-1")).unwrap(),
            r#"{"op":"pointer","event":{"type":"mousePressed","x":10.5,"y":20,"modifiers":8,"button":"left","buttons":1},"expectedDocument":"doc-1"}"#
        );
        for refused in [
            pointer("right", 1),
            pointer("middle", 1),
            pointer("left", 2),
        ] {
            assert_eq!(
                webkit_request_json(&refused, Some("doc-1")),
                Err(WebViewError::UnsupportedPlatform)
            );
        }
        let wheel = PageOp::Wheel(WheelEvent {
            x: 1.0,
            y: 2.0,
            delta_x: 0.0,
            delta_y: -600.0,
            modifiers: 0,
        });
        assert_eq!(
            webkit_request_json(&wheel, None).unwrap(),
            r#"{"op":"wheel","event":{"type":"mouseWheel","x":1,"y":2,"deltaX":0,"deltaY":-600,"modifiers":0}}"#
        );
    }
}
