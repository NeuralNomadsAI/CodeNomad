use super::regex_ast::{
    CaptureNameKind, ClassItem, Expr, classify_capture_name, hex_nibble_u16, is_digit_u16,
};
use super::regex_compiler::{expr_has_captures_or_backrefs, resolve_backrefs};
use super::{CompileError, MAX_AST_NODES, MAX_NESTING, MAX_REPEAT};
use std::collections::HashMap;
use std::sync::Arc;
pub(super) struct Parser {
    units: Vec<u16>,
    pos: usize,
    depth: usize,
    nodes: usize,
    captures: usize,
    named_captures: HashMap<String, usize>,
    has_named_captures: bool,
    malformed_k_escape: bool,
    needs_backtrack: bool,
    deferred: bool,
}

impl Parser {
    pub(super) fn new(src: &str) -> Self {
        Self {
            units: src.encode_utf16().collect(),
            pos: 0,
            depth: 0,
            nodes: 0,
            captures: 0,
            named_captures: HashMap::new(),
            has_named_captures: false,
            malformed_k_escape: false,
            needs_backtrack: false,
            deferred: false,
        }
    }

    fn charge_node(&mut self) -> Result<(), CompileError> {
        self.nodes += 1;
        if self.nodes > MAX_AST_NODES {
            Err(CompileError::DeferToServer)
        } else {
            Ok(())
        }
    }

    fn peek(&self) -> Option<u16> {
        self.units.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u16> {
        let u = self.peek()?;
        self.pos += 1;
        Some(u)
    }

    pub(super) fn parse(mut self) -> Result<(Expr, usize, bool, bool), CompileError> {
        let mut expr = self.parse_alt()?;
        if self.pos != self.units.len() {
            return Err(CompileError::InvalidSyntax);
        }
        if self.has_named_captures && self.malformed_k_escape {
            return Err(CompileError::InvalidSyntax);
        }
        resolve_backrefs(
            &mut expr,
            self.captures,
            &self.named_captures,
            self.has_named_captures,
            &mut self.deferred,
        )?;
        Ok((expr, self.captures, self.needs_backtrack, self.deferred))
    }

    fn parse_alt(&mut self) -> Result<Expr, CompileError> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some(b'|' as u16) {
            self.pos += 1;
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(Expr::Alt(branches))
        }
    }

    fn parse_seq(&mut self) -> Result<Expr, CompileError> {
        let mut items = Vec::new();
        while let Some(u) = self.peek() {
            if u == b')' as u16 || u == b'|' as u16 {
                break;
            }
            items.push(self.parse_quantified()?);
        }
        Ok(match items.len() {
            0 => Expr::Empty,
            1 => items.pop().unwrap(),
            _ => Expr::Concat(items),
        })
    }

    fn try_parse_quantifier(&mut self) -> Result<Option<(usize, Option<usize>)>, CompileError> {
        let Some(u) = self.peek() else {
            return Ok(None);
        };
        if u == b'*' as u16 {
            self.pos += 1;
            Ok(Some((0, None)))
        } else if u == b'+' as u16 {
            self.pos += 1;
            Ok(Some((1, None)))
        } else if u == b'?' as u16 {
            self.pos += 1;
            Ok(Some((0, Some(1))))
        } else if u == b'{' as u16 {
            self.try_parse_brace_quantifier()
        } else {
            Ok(None)
        }
    }

    fn parse_quantified(&mut self) -> Result<Expr, CompileError> {
        let expr = self.parse_atom()?;
        let Some((min, max)) = self.try_parse_quantifier()? else {
            return Ok(expr);
        };
        if matches!(
            expr,
            Expr::AssertStart | Expr::AssertEnd | Expr::AssertWord(_)
        ) {
            return Err(CompileError::InvalidSyntax);
        }
        let lazy = if self.peek() == Some(b'?' as u16) {
            self.pos += 1;
            true
        } else {
            false
        };
        if self
            .peek()
            .is_some_and(|u| u == b'*' as u16 || u == b'+' as u16 || u == b'?' as u16)
            || self.try_parse_brace_quantifier()?.is_some()
        {
            return Err(CompileError::InvalidSyntax);
        }
        self.charge_node()?;
        if (min == 0 && max == Some(0) && !expr_has_captures_or_backrefs(&expr))
            || matches!(expr, Expr::Empty)
        {
            Ok(Expr::Empty)
        } else {
            Ok(Expr::Repeat {
                inner: Box::new(expr),
                min,
                max,
                lazy,
            })
        }
    }

    fn try_parse_brace_quantifier(
        &mut self,
    ) -> Result<Option<(usize, Option<usize>)>, CompileError> {
        let saved = self.pos;
        if self.peek() != Some(b'{' as u16) {
            return Ok(None);
        }
        self.pos += 1; // consume '{'
        let Some(min) = self.parse_usize() else {
            self.pos = saved;
            return Ok(None);
        };
        let max = match self.peek() {
            Some(u) if u == b'}' as u16 => {
                self.pos += 1;
                Some(min)
            }
            Some(u) if u == b',' as u16 => {
                self.pos += 1;
                if self.peek() == Some(b'}' as u16) {
                    self.pos += 1;
                    None
                } else {
                    let Some(hi) = self.parse_usize() else {
                        self.pos = saved;
                        return Ok(None);
                    };
                    if self.peek() != Some(b'}' as u16) {
                        self.pos = saved;
                        return Ok(None);
                    }
                    self.pos += 1;
                    Some(hi)
                }
            }
            _ => {
                self.pos = saved;
                return Ok(None);
            }
        };
        if max.is_some_and(|m| m < min) {
            return Err(CompileError::InvalidSyntax);
        }
        if min > MAX_REPEAT || max.is_some_and(|m| m > MAX_REPEAT) {
            self.deferred = true;
            return Ok(Some((min, max)));
        }
        Ok(Some((min, max)))
    }

    fn parse_usize(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut val: usize = 0;
        while let Some(u) = self.peek().filter(|&u| is_digit_u16(u)) {
            self.pos += 1;
            val = val.saturating_mul(10).saturating_add((u - 0x0030) as usize);
        }
        (self.pos > start).then_some(val)
    }

    fn parse_atom(&mut self) -> Result<Expr, CompileError> {
        self.charge_node()?;
        let u = self.next().ok_or(CompileError::InvalidSyntax)?;
        match u {
            x if x == b'^' as u16 => Ok(Expr::AssertStart),
            x if x == b'$' as u16 => Ok(Expr::AssertEnd),
            x if x == b'.' as u16 => Ok(Expr::Any),
            x if x == b'*' as u16 || x == b'+' as u16 || x == b'?' as u16 => {
                Err(CompileError::InvalidSyntax)
            }
            x if x == b'(' as u16 => {
                self.depth += 1;
                if self.depth > MAX_NESTING {
                    return Err(CompileError::DeferToServer);
                }
                enum GroupKind {
                    NonCapturing,
                    Capture(usize),
                    Lookaround {
                        positive: bool,
                        behind: bool,
                    },
                    Flags {
                        ignore_case: Option<bool>,
                        multiline: Option<bool>,
                        dot_all: Option<bool>,
                    },
                }
                let kind = if self.peek() == Some(b'?' as u16) {
                    self.pos += 1;
                    match self.peek() {
                        Some(ch) if ch == b':' as u16 => {
                            self.pos += 1;
                            GroupKind::NonCapturing
                        }
                        Some(ch) if ch == b'=' as u16 || ch == b'!' as u16 => {
                            let positive = ch == b'=' as u16;
                            self.pos += 1;
                            self.needs_backtrack = true;
                            GroupKind::Lookaround {
                                positive,
                                behind: false,
                            }
                        }
                        Some(ch) if ch == b'<' as u16 => {
                            self.pos += 1;
                            if matches!(self.peek(), Some(c) if c == b'=' as u16 || c == b'!' as u16)
                            {
                                let positive = self.peek() == Some(b'=' as u16);
                                self.pos += 1;
                                self.needs_backtrack = true;
                                GroupKind::Lookaround {
                                    positive,
                                    behind: true,
                                }
                            } else {
                                let name_start = self.pos;
                                while let Some(c) = self.peek() {
                                    if c == b'>' as u16 {
                                        break;
                                    }
                                    self.pos += 1;
                                }
                                let name_end = self.pos;
                                if name_end == name_start || self.next() != Some(b'>' as u16) {
                                    return Err(CompileError::InvalidSyntax);
                                }
                                let name_slice = &self.units[name_start..name_end];
                                match classify_capture_name(name_slice) {
                                    CaptureNameKind::Valid(name) => {
                                        self.has_named_captures = true;
                                        self.captures += 1;
                                        let idx = self.captures;
                                        if self.named_captures.insert(name, idx).is_some() {
                                            // ES2025 allows duplicate capture group names in
                                            // disjoint alternatives; defer to OpenCode instead of
                                            // binding `\k<name>` to only one capture slot.
                                            self.deferred = true;
                                        }
                                        GroupKind::Capture(idx)
                                    }
                                    CaptureNameKind::Defer => {
                                        self.has_named_captures = true;
                                        self.deferred = true;
                                        self.captures += 1;
                                        GroupKind::Capture(self.captures)
                                    }
                                    CaptureNameKind::Invalid => {
                                        return Err(CompileError::InvalidSyntax);
                                    }
                                }
                            }
                        }
                        _ => {
                            let mut seen_dash = false;
                            let mut ignore_case: Option<bool> = None;
                            let mut multiline: Option<bool> = None;
                            let mut dot_all: Option<bool> = None;
                            let mut any_flag = false;
                            let mut closed = false;
                            while let Some(c) = self.peek() {
                                if c == b':' as u16 {
                                    self.pos += 1;
                                    closed = any_flag;
                                    break;
                                }
                                if c == b'-' as u16 && !seen_dash {
                                    seen_dash = true;
                                    self.pos += 1;
                                } else if c == b'i' as u16 {
                                    if ignore_case.is_some() {
                                        return Err(CompileError::InvalidSyntax);
                                    }
                                    ignore_case = Some(!seen_dash);
                                    any_flag = true;
                                    self.pos += 1;
                                } else if c == b'm' as u16 {
                                    if multiline.is_some() {
                                        return Err(CompileError::InvalidSyntax);
                                    }
                                    multiline = Some(!seen_dash);
                                    any_flag = true;
                                    self.pos += 1;
                                } else if c == b's' as u16 {
                                    if dot_all.is_some() {
                                        return Err(CompileError::InvalidSyntax);
                                    }
                                    dot_all = Some(!seen_dash);
                                    any_flag = true;
                                    self.pos += 1;
                                } else {
                                    break;
                                }
                            }
                            if !closed {
                                return Err(CompileError::InvalidSyntax);
                            }
                            self.needs_backtrack = true;
                            GroupKind::Flags {
                                ignore_case,
                                multiline,
                                dot_all,
                            }
                        }
                    }
                } else {
                    self.captures += 1;
                    GroupKind::Capture(self.captures)
                };
                let inner = self.parse_alt()?;
                self.depth -= 1;
                if self.next() != Some(b')' as u16) {
                    return Err(CompileError::InvalidSyntax);
                }
                Ok(match kind {
                    GroupKind::NonCapturing => Expr::Group(Box::new(inner)),
                    GroupKind::Capture(index) => Expr::Capture {
                        index,
                        inner: Box::new(inner),
                    },
                    GroupKind::Lookaround { positive, behind } => {
                        if behind && expr_has_captures_or_backrefs(&inner) {
                            // ECMAScript lookbehinds match right-to-left, which changes greedy
                            // capture allocation (e.g. `(?<=([ab]+)([bc]+))\1`). Defer capture-
                            // bearing lookbehinds to OpenCode instead of applying forward captures.
                            self.deferred = true;
                        }
                        Expr::Lookaround {
                            positive,
                            behind,
                            inner: Box::new(inner),
                        }
                    }
                    GroupKind::Flags {
                        ignore_case,
                        multiline,
                        dot_all,
                    } => Expr::Flags {
                        ignore_case,
                        multiline,
                        dot_all,
                        inner: Box::new(inner),
                    },
                })
            }
            x if x == b'[' as u16 => self.parse_class(),
            x if x == b'\\' as u16 => self.parse_escape(),
            other => Ok(Expr::Literal(other)),
        }
    }

    fn parse_escape(&mut self) -> Result<Expr, CompileError> {
        let u = self.next().ok_or(CompileError::InvalidSyntax)?;
        match u {
            x if x == b'd' as u16 => Ok(Expr::Class {
                negated: false,
                items: Arc::from([ClassItem::Digit]),
            }),
            x if x == b'D' as u16 => Ok(Expr::Class {
                negated: false,
                items: Arc::from([ClassItem::NonDigit]),
            }),
            x if x == b'w' as u16 => Ok(Expr::Class {
                negated: false,
                items: Arc::from([ClassItem::Word]),
            }),
            x if x == b'W' as u16 => Ok(Expr::Class {
                negated: false,
                items: Arc::from([ClassItem::NonWord]),
            }),
            x if x == b's' as u16 => Ok(Expr::Class {
                negated: false,
                items: Arc::from([ClassItem::Space]),
            }),
            x if x == b'S' as u16 => Ok(Expr::Class {
                negated: false,
                items: Arc::from([ClassItem::NonSpace]),
            }),
            x if x == b'b' as u16 => Ok(Expr::AssertWord(true)),
            x if x == b'B' as u16 => Ok(Expr::AssertWord(false)),
            0x0031..=0x0039 => {
                let mut val = (u - 0x0030) as usize;
                while let Some(d) = self.peek().filter(|&d| is_digit_u16(d)) {
                    self.pos += 1;
                    val = val.saturating_mul(10).saturating_add((d - 0x0030) as usize);
                }
                self.needs_backtrack = true;
                Ok(Expr::Backref(val))
            }
            x if x == b'k' as u16 => {
                if self.peek() == Some(b'<' as u16) {
                    let saved = self.pos;
                    self.pos += 1;
                    let start = self.pos;
                    while let Some(c) = self.peek() {
                        if c == b'>' as u16 {
                            break;
                        }
                        self.pos += 1;
                    }
                    let end = self.pos;
                    if end == start || self.next() != Some(b'>' as u16) {
                        self.pos = saved;
                        self.malformed_k_escape = true;
                        Ok(Expr::Literal(b'k' as u16))
                    } else {
                        match classify_capture_name(&self.units[start..end]) {
                            CaptureNameKind::Valid(name) => {
                                self.needs_backtrack = true;
                                Ok(Expr::NamedBackref(name))
                            }
                            CaptureNameKind::Defer => {
                                self.deferred = true;
                                Ok(Expr::Empty)
                            }
                            CaptureNameKind::Invalid => {
                                self.pos = saved;
                                self.malformed_k_escape = true;
                                Ok(Expr::Literal(b'k' as u16))
                            }
                        }
                    }
                } else {
                    self.malformed_k_escape = true;
                    Ok(Expr::Literal(b'k' as u16))
                }
            }
            other => Ok(match self.decode_u16_escape(other)? {
                Some(ch) => Expr::Literal(ch),
                None => Expr::Empty,
            }),
        }
    }

    fn decode_u16_escape(&mut self, u: u16) -> Result<Option<u16>, CompileError> {
        match u {
            x if x == b'n' as u16 => Ok(Some(0x000A)),
            x if x == b'r' as u16 => Ok(Some(0x000D)),
            x if x == b't' as u16 => Ok(Some(0x0009)),
            x if x == b'f' as u16 => Ok(Some(0x000C)),
            x if x == b'v' as u16 => Ok(Some(0x000B)),
            x if x == b'0' as u16 => {
                if self.peek().is_some_and(is_digit_u16) {
                    self.deferred = true;
                    return Ok(None);
                }
                Ok(Some(0x0000))
            }
            x if x == b'x' as u16 => match self.try_parse_hex_u16(2) {
                Some(v) => Ok(Some(v)),
                None => {
                    self.deferred = true;
                    Ok(None)
                }
            },
            x if x == b'u' as u16 => {
                if self.peek() == Some(b'{' as u16) {
                    self.deferred = true;
                    return Ok(None);
                }
                match self.try_parse_hex_u16(4) {
                    Some(v) => Ok(Some(v)),
                    None => {
                        self.deferred = true;
                        Ok(None)
                    }
                }
            }
            x if x == b'p' as u16 || x == b'P' as u16 || x == b'k' as u16 || x == b'c' as u16 => {
                self.deferred = true;
                Ok(None)
            }
            other => Ok(Some(other)),
        }
    }

    fn try_parse_hex_u16(&mut self, count: usize) -> Option<u16> {
        let saved = self.pos;
        let mut val: u16 = 0;
        for _ in 0..count {
            let Some(h) = self.next().and_then(hex_nibble_u16) else {
                self.pos = saved;
                return None;
            };
            val = (val << 4) | h;
        }
        Some(val)
    }

    fn parse_class(&mut self) -> Result<Expr, CompileError> {
        let negated = if self.peek() == Some(b'^' as u16) {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut items = Vec::new();
        while let Some(u) = self.peek() {
            if u == b']' as u16 {
                self.pos += 1;
                return Ok(Expr::Class {
                    negated,
                    items: Arc::from(items),
                });
            }
            self.charge_node()?;
            let item = self.parse_class_atom()?;
            if self.peek() == Some(b'-' as u16)
                && self.units.get(self.pos + 1).copied() != Some(b']' as u16)
            {
                self.pos += 1; // consume '-'
                self.charge_node()?;
                let end = self.parse_class_atom()?;
                match (item, end) {
                    (ClassItem::Single(lo), ClassItem::Single(hi)) if lo <= hi => {
                        items.push(ClassItem::Range(lo, hi));
                    }
                    (ClassItem::Single(_), ClassItem::Single(_)) => {
                        return Err(CompileError::InvalidSyntax);
                    }
                    _ => {
                        self.deferred = true;
                    }
                }
            } else {
                items.push(item);
            }
        }
        Err(CompileError::InvalidSyntax)
    }

    fn parse_class_atom(&mut self) -> Result<ClassItem, CompileError> {
        let u = self.next().ok_or(CompileError::InvalidSyntax)?;
        if u != b'\\' as u16 {
            return Ok(ClassItem::Single(u));
        }
        let esc = self.next().ok_or(CompileError::InvalidSyntax)?;
        match esc {
            x if x == b'd' as u16 => Ok(ClassItem::Digit),
            x if x == b'D' as u16 => Ok(ClassItem::NonDigit),
            x if x == b'w' as u16 => Ok(ClassItem::Word),
            x if x == b'W' as u16 => Ok(ClassItem::NonWord),
            x if x == b's' as u16 => Ok(ClassItem::Space),
            x if x == b'S' as u16 => Ok(ClassItem::NonSpace),
            x if x == b'b' as u16 => Ok(ClassItem::Single(0x0008)),
            0x0031..=0x0039 => {
                self.deferred = true;
                Ok(ClassItem::Deferred)
            }
            other => Ok(match self.decode_u16_escape(other)? {
                Some(ch) => ClassItem::Single(ch),
                None => ClassItem::Deferred,
            }),
        }
    }
}
