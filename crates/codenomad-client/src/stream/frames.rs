//! Incremental SSE decoding for the native byte transport.
use super::{Result, limits::FRAME_LIMIT};

#[derive(Debug, PartialEq)]
pub(super) enum Parsed {
    Data(String, String),
    Skipped,
}

const MAX_LINE_BYTES: usize = FRAME_LIMIT + b"data: \r".len();
const LINE_RETAIN_CAP: usize = 64 * 1024;

#[derive(Default)]
pub(super) struct Parser {
    line: Vec<u8>,
    data: String,
    kind: String,
    has_data: bool,
    skipping: bool,
    nonempty: bool,
}
impl Parser {
    pub(super) fn push_chunk(
        &mut self,
        mut chunk: &[u8],
        mut on_frame: impl FnMut(Parsed),
    ) -> Result<()> {
        while !chunk.is_empty() {
            if self.skipping {
                if let Some(nl) = chunk.iter().position(|&b| b == b'\n') {
                    let has_non_cr = chunk[..nl].iter().any(|&b| b != b'\r');
                    let line_nonempty = std::mem::take(&mut self.nonempty) || has_non_cr;
                    chunk = &chunk[nl + 1..];
                    if !line_nonempty {
                        self.skipping = false;
                        on_frame(Parsed::Skipped);
                    }
                } else {
                    if !self.nonempty && chunk.iter().any(|&b| b != b'\r') {
                        self.nonempty = true;
                    }
                    break;
                }
                continue;
            }
            if let Some(nl) = chunk.iter().position(|&b| b == b'\n') {
                let segment = &chunk[..nl];
                chunk = &chunk[nl + 1..];
                if self.line.len().saturating_add(segment.len()) > MAX_LINE_BYTES {
                    *self = Self {
                        skipping: true,
                        nonempty: false,
                        ..Self::default()
                    };
                    continue;
                }
                let frame = if self.line.is_empty() {
                    self.finish_line(segment)?
                } else {
                    let mut line = std::mem::take(&mut self.line);
                    line.extend_from_slice(segment);
                    let res = self.finish_line(&line);
                    if res.is_ok() && !self.skipping {
                        line.clear();
                        if line.capacity() > LINE_RETAIN_CAP {
                            line.shrink_to(LINE_RETAIN_CAP);
                        }
                        self.line = line;
                    }
                    res?
                };
                if let Some(frame) = frame {
                    on_frame(frame);
                }
            } else {
                if self.line.len().saturating_add(chunk.len()) > MAX_LINE_BYTES {
                    *self = Self {
                        skipping: true,
                        nonempty: true,
                        ..Self::default()
                    };
                } else {
                    self.line.extend_from_slice(chunk);
                }
                break;
            }
        }
        Ok(())
    }

    fn finish_line(&mut self, bytes: &[u8]) -> Result<Option<Parsed>> {
        let line = std::str::from_utf8(bytes)?.trim_end_matches('\r');
        if line.is_empty() {
            self.has_data = false;
            return Ok(Some(Parsed::Data(
                std::mem::take(&mut self.kind),
                std::mem::take(&mut self.data),
            )));
        }
        if let Some(kind) = line.strip_prefix("event:") {
            self.kind.clear();
            self.kind.push_str(kind.trim());
        } else if let Some(data) = line.strip_prefix("data:") {
            let data = data.strip_prefix(' ').unwrap_or(data);
            if self
                .data
                .len()
                .saturating_add(usize::from(self.has_data))
                .saturating_add(data.len())
                > FRAME_LIMIT
            {
                *self = Self {
                    skipping: true,
                    ..Self::default()
                };
                return Ok(None);
            }
            if self.has_data {
                self.data.push('\n');
            }
            self.data.push_str(data);
            self.has_data = true;
        }
        Ok(None)
    }

    #[cfg(test)]
    pub(super) fn byte(&mut self, byte: u8) -> Result<Option<Parsed>> {
        let mut parsed = None;
        self.push_chunk(std::slice::from_ref(&byte), |frame| parsed = Some(frame))?;
        Ok(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use crate::stream::{Backend, Input, State, dispatch};
    #[cfg(not(target_arch = "wasm32"))]
    use serde_json::json;
    #[test]
    fn split_unicode_crlf_and_multiline_event_preserve_named_ping_and_data() {
        let mut parser = Parser::default();
        let input = "event: codenomad.client.ping\r\ndata: été 🦀\r\ndata: next\r\n\r\n";
        let frames = input
            .bytes()
            .filter_map(|b| parser.byte(b).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            frames,
            [Parsed::Data(
                "codenomad.client.ping".into(),
                "été 🦀\nnext".into()
            )]
        );
    }
    #[test]
    fn oversized_line_and_event_drain_to_the_next_blank_line() {
        let mut parser = Parser::default();
        for _ in 0..FRAME_LIMIT + b"data: \r".len() + 10 {
            assert!(parser.byte(b'x').unwrap().is_none());
        }
        assert!(parser.line.is_empty());
        let tail = "\r\ndata: ignored\r\n\r\ndata: ok\n\n";
        assert_eq!(
            tail.bytes()
                .filter_map(|b| parser.byte(b).unwrap())
                .collect::<Vec<_>>(),
            [Parsed::Skipped, Parsed::Data(String::new(), "ok".into())],
        );
        let mut parser = Parser {
            data: "x".repeat(FRAME_LIMIT),
            ..Default::default()
        };
        for b in b"data: x" {
            parser.byte(*b).unwrap();
        }
        assert_eq!(parser.byte(b'\n').unwrap(), None);
        assert_eq!(parser.byte(b'\n').unwrap(), Some(Parsed::Skipped));
    }

    #[test]
    fn chunk_parsing_matches_byte_parsing_across_split_boundaries_and_limits() {
        let input = concat!(
            ": keepalive\r\n",
            "event: first\r\n",
            "event: codenomad.client.ping\r\n",
            "data: été 🦀\r\n",
            "data: next\r\n",
            "\r\n",
            "data:\r\n",
            "data: next\n",
            "\n",
            "data:\n",
            "\n",
            "data: ok\r\n\r\n",
        );
        let mut ref_parser = Parser::default();
        let expected: Vec<_> = input
            .bytes()
            .filter_map(|b| ref_parser.byte(b).unwrap())
            .collect();
        for size in [1, 2, 3, 5, 7, 13, 64, input.len()] {
            let mut parser = Parser::default();
            let mut got = Vec::new();
            for chunk in input.as_bytes().chunks(size) {
                parser.push_chunk(chunk, |frame| got.push(frame)).unwrap();
            }
            assert_eq!(got, expected, "mismatch for chunk size {size}");
        }

        // Exact MAX_LINE_BYTES line is accepted; MAX_LINE_BYTES + 1 drains through \r\r\n.
        let mut exact = Parser::default();
        let mut exact_line = Vec::with_capacity(MAX_LINE_BYTES + 2);
        exact_line.extend_from_slice(b"data: ");
        exact_line.resize(6 + FRAME_LIMIT, b'a');
        exact_line.extend_from_slice(b"\r\n\n");
        let mut exact_frames = Vec::new();
        exact
            .push_chunk(&exact_line, |frame| exact_frames.push(frame))
            .unwrap();
        assert_eq!(exact_frames.len(), 1);
        match &exact_frames[0] {
            Parsed::Data(kind, data) => {
                assert!(kind.is_empty());
                assert_eq!(data.len(), FRAME_LIMIT);
            }
            Parsed::Skipped => panic!("exact MAX_LINE_BYTES line must not be skipped"),
        }

        let mut over = Parser::default();
        let mut over_wire = Vec::with_capacity(MAX_LINE_BYTES + 32);
        over_wire.extend_from_slice(b"data: ");
        over_wire.resize(MAX_LINE_BYTES + 1, b'b');
        over_wire.extend_from_slice(b"\n\r\r\ndata: ok\n\n");
        let mut over_frames = Vec::new();
        for chunk in over_wire.chunks(4096) {
            over.push_chunk(chunk, |frame| over_frames.push(frame))
                .unwrap();
        }
        assert_eq!(
            over_frames,
            [Parsed::Skipped, Parsed::Data(String::new(), "ok".into())]
        );

        // Exact FRAME_LIMIT data followed by an empty `data:` line overflows via the joining '\n'.
        let mut join_over = Parser::default();
        let mut join_wire = Vec::with_capacity(FRAME_LIMIT + 32);
        join_wire.extend_from_slice(b"data: ");
        join_wire.resize(6 + FRAME_LIMIT, b'c');
        join_wire.extend_from_slice(b"\ndata:\n\n");
        let mut join_frames = Vec::new();
        join_over
            .push_chunk(&join_wire, |frame| join_frames.push(frame))
            .unwrap();
        assert_eq!(join_frames, [Parsed::Skipped]);

        // Invalid UTF-8 mid-chunk emits prior valid frame, returns Err, and stops before the next.
        let mut bad_utf8 = Parser::default();
        let mut bad_frames = Vec::new();
        let err = bad_utf8.push_chunk(b"data: before\n\ndata: \xff\n\ndata: after\n\n", |frame| {
            bad_frames.push(frame);
        });
        assert!(err.is_err());
        assert_eq!(bad_frames, [Parsed::Data(String::new(), "before".into())]);

        // Split lines reuse capacity; oversized split lines shrink back to <= LINE_RETAIN_CAP.
        let mut reuse = Parser::default();
        let mut reuse_frames = Vec::new();
        reuse
            .push_chunk(b"data: he", |frame| reuse_frames.push(frame))
            .unwrap();
        reuse
            .push_chunk(b"llo\n\n", |frame| reuse_frames.push(frame))
            .unwrap();
        let ptr = reuse.line.as_ptr();
        let cap = reuse.line.capacity();
        assert!(cap >= 11);
        reuse
            .push_chunk(b"data: wo", |frame| reuse_frames.push(frame))
            .unwrap();
        assert_eq!(reuse.line.as_ptr(), ptr);
        assert_eq!(reuse.line.capacity(), cap);
        let mut huge = Vec::with_capacity(6 + LINE_RETAIN_CAP + 1024);
        huge.extend_from_slice(b"data: ");
        huge.resize(6 + LINE_RETAIN_CAP + 1024, b'z');
        reuse.push_chunk(&huge, |_| {}).unwrap();
        assert!(reuse.line.capacity() > LINE_RETAIN_CAP);
        reuse.push_chunk(b"\n\n", |_| {}).unwrap();
        assert!(reuse.line.is_empty());
        assert!(reuse.line.capacity() <= LINE_RETAIN_CAP);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn large_owner_invalidation_does_not_close_the_conversation_stream() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let backend = Backend::connect("http://127.0.0.1:9/", "").await.unwrap();
            let (out, recovery) = crate::bounded(4);
            let state = State::default();
            let body = json!({"owner":"ui","type":"storage.stateChanged","value":{"serviceUsage":"x".repeat(1024*1024)}}).to_string();
            let mut parser = Parser::default();
            let wire = format!("data: {body}\n\ndata: {{\"type\":\"ignored\"}}\n\n");
            for frame in wire.bytes().filter_map(|byte| parser.byte(byte).unwrap()) {
                if let Parsed::Data(kind, data) = frame {
                    dispatch(&backend, 1, &out, &state, "test", &kind, &data).await.unwrap();
                }
            }
            assert!(matches!(recovery.try_recv(), Ok(Input::Preferences(crate::settings::Owner::State))));
            assert!(recovery.is_empty());
        });
    }
}
