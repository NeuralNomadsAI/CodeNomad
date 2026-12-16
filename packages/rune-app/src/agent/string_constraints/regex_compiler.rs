use super::regex_ast::{ClassItem, Expr};
use super::regex_parser::Parser;
use super::{CachedPattern, CompileError, MAX_COMPILE_WORK, MAX_PATTERN_BYTES, MAX_STATES};
use std::collections::HashMap;
use std::sync::Arc;
#[derive(Clone, Debug)]
pub(super) enum Inst {
    Literal(u16),
    Any,
    Class {
        negated: bool,
        items: Arc<[ClassItem]>,
    },
    AssertStart,
    AssertEnd,
    AssertWord(bool),
    Split(usize, usize),
    Jmp(usize),
    Match,
}

pub(super) const MAX_BT_CAPTURES: usize = 64;
pub(super) const MAX_BT_STACK: usize = 4_096;
pub(super) const MAX_LOOKAROUND_DEPTH: usize = 16;

#[derive(Clone, Copy, Default)]
pub(super) struct VmFlags {
    ignore_case: bool,
    multiline: bool,
    dot_all: bool,
}

#[derive(Clone, Debug)]
pub(super) enum VmInst {
    Literal {
        unit: u16,
        ignore_case: bool,
    },
    Any {
        dot_all: bool,
    },
    Class {
        negated: bool,
        items: Arc<[ClassItem]>,
        ignore_case: bool,
    },
    AssertStart {
        multiline: bool,
    },
    AssertEnd {
        multiline: bool,
    },
    AssertWord(bool),
    SaveStart(usize),
    SaveEnd(usize),
    ClearCaps(usize, usize),
    ZeroGuardStart(usize),
    ZeroGuardEnd(usize),
    Backref {
        index: usize,
        ignore_case: bool,
    },
    Lookaround {
        positive: bool,
        behind: bool,
        sub: Arc<[VmInst]>,
        zero_slots: usize,
    },
    Split(usize, usize),
    Jmp(usize),
    Match,
}

pub(super) enum Pattern {
    Nfa(Vec<Inst>),
    Backtrack {
        insts: Arc<[VmInst]>,
        captures: usize,
        zero_slots: usize,
    },
}

pub(super) fn resolve_backrefs(
    expr: &mut Expr,
    captures: usize,
    named: &HashMap<String, usize>,
    has_named_captures: bool,
    deferred: &mut bool,
) -> Result<(), CompileError> {
    match expr {
        Expr::Backref(n) => {
            if *n == 0 || *n > captures {
                *deferred = true;
            }
            Ok(())
        }
        Expr::NamedBackref(name) => {
            if let Some(&idx) = named.get(name) {
                *expr = Expr::Backref(idx);
                Ok(())
            } else if !has_named_captures {
                // In flagless ECMAScript RegExp without named capturing groups, `\k` is a valid
                // identity escape (`^\k<id>$` matches `"k<id>"`). Defer to OpenCode so quantifiers
                // and full Annex B semantics match V8.
                *deferred = true;
                Ok(())
            } else if *deferred {
                Ok(())
            } else {
                Err(CompileError::InvalidSyntax)
            }
        }
        Expr::Group(inner)
        | Expr::Capture { inner, .. }
        | Expr::Lookaround { inner, .. }
        | Expr::Flags { inner, .. }
        | Expr::Repeat { inner, .. } => {
            resolve_backrefs(inner, captures, named, has_named_captures, deferred)
        }
        Expr::Concat(items) | Expr::Alt(items) => {
            for item in items {
                resolve_backrefs(item, captures, named, has_named_captures, deferred)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(super) fn expr_has_captures_or_backrefs(expr: &Expr) -> bool {
    match expr {
        Expr::Capture { .. } | Expr::Backref(_) | Expr::NamedBackref(_) => true,
        Expr::Group(inner)
        | Expr::Lookaround { inner, .. }
        | Expr::Flags { inner, .. }
        | Expr::Repeat { inner, .. } => expr_has_captures_or_backrefs(inner),
        Expr::Concat(items) | Expr::Alt(items) => items.iter().any(expr_has_captures_or_backrefs),
        _ => false,
    }
}

fn capture_range(expr: &Expr) -> Option<(usize, usize)> {
    match expr {
        Expr::Capture { index, inner } => {
            let mut lo = *index;
            let mut hi = *index;
            if let Some((ilo, ihi)) = capture_range(inner) {
                lo = lo.min(ilo);
                hi = hi.max(ihi);
            }
            Some((lo, hi))
        }
        Expr::Group(inner)
        | Expr::Lookaround { inner, .. }
        | Expr::Flags { inner, .. }
        | Expr::Repeat { inner, .. } => capture_range(inner),
        Expr::Concat(items) | Expr::Alt(items) => {
            let mut bounds: Option<(usize, usize)> = None;
            for item in items {
                if let Some((ilo, ihi)) = capture_range(item) {
                    bounds = Some(match bounds {
                        Some((lo, hi)) => (lo.min(ilo), hi.max(ihi)),
                        None => (ilo, ihi),
                    });
                }
            }
            bounds
        }
        _ => None,
    }
}

fn push_vm_inst(insts: &mut Vec<VmInst>, inst: VmInst) -> Result<usize, CompileError> {
    if insts.len() >= MAX_STATES {
        return Err(CompileError::DeferToServer);
    }
    let idx = insts.len();
    insts.push(inst);
    Ok(idx)
}

fn compile_vm_expr(
    expr: &Expr,
    flags: VmFlags,
    insts: &mut Vec<VmInst>,
    zero_slots: &mut usize,
    work: &mut usize,
) -> Result<(), CompileError> {
    charge_work(work)?;
    match expr {
        Expr::Empty => Ok(()),
        Expr::Literal(unit) => {
            push_vm_inst(
                insts,
                VmInst::Literal {
                    unit: *unit,
                    ignore_case: flags.ignore_case,
                },
            )?;
            Ok(())
        }
        Expr::Any => {
            push_vm_inst(
                insts,
                VmInst::Any {
                    dot_all: flags.dot_all,
                },
            )?;
            Ok(())
        }
        Expr::Class { negated, items } => {
            if flags.ignore_case
                && items.iter().any(|item| {
                    matches!(
                        *item,
                        ClassItem::Range(lo, hi) if hi >= 128 && hi.saturating_sub(lo) > 64
                    )
                })
            {
                return Err(CompileError::DeferToServer);
            }
            charge_work_n(work, items.len())?;
            push_vm_inst(
                insts,
                VmInst::Class {
                    negated: *negated,
                    items: Arc::clone(items),
                    ignore_case: flags.ignore_case,
                },
            )?;
            Ok(())
        }
        Expr::AssertStart => {
            push_vm_inst(
                insts,
                VmInst::AssertStart {
                    multiline: flags.multiline,
                },
            )?;
            Ok(())
        }
        Expr::AssertEnd => {
            push_vm_inst(
                insts,
                VmInst::AssertEnd {
                    multiline: flags.multiline,
                },
            )?;
            Ok(())
        }
        Expr::AssertWord(b) => {
            push_vm_inst(insts, VmInst::AssertWord(*b))?;
            Ok(())
        }
        Expr::Group(inner) => compile_vm_expr(inner, flags, insts, zero_slots, work),
        Expr::Capture { index, inner } => {
            push_vm_inst(insts, VmInst::SaveStart(*index))?;
            compile_vm_expr(inner, flags, insts, zero_slots, work)?;
            push_vm_inst(insts, VmInst::SaveEnd(*index))?;
            Ok(())
        }
        Expr::Backref(index) => {
            push_vm_inst(
                insts,
                VmInst::Backref {
                    index: *index,
                    ignore_case: flags.ignore_case,
                },
            )?;
            Ok(())
        }
        Expr::NamedBackref(_) => Err(CompileError::InvalidSyntax),
        Expr::Lookaround {
            positive,
            behind,
            inner,
        } => {
            let mut sub = Vec::new();
            let mut sub_zeros = 0usize;
            compile_vm_expr(inner, flags, &mut sub, &mut sub_zeros, work)?;
            push_vm_inst(&mut sub, VmInst::Match)?;
            push_vm_inst(
                insts,
                VmInst::Lookaround {
                    positive: *positive,
                    behind: *behind,
                    sub: Arc::from(sub),
                    zero_slots: sub_zeros,
                },
            )?;
            Ok(())
        }
        Expr::Flags {
            ignore_case,
            multiline,
            dot_all,
            inner,
        } => {
            let child_flags = VmFlags {
                ignore_case: ignore_case.unwrap_or(flags.ignore_case),
                multiline: multiline.unwrap_or(flags.multiline),
                dot_all: dot_all.unwrap_or(flags.dot_all),
            };
            compile_vm_expr(inner, child_flags, insts, zero_slots, work)
        }
        Expr::Concat(items) => {
            for item in items {
                compile_vm_expr(item, flags, insts, zero_slots, work)?;
            }
            Ok(())
        }
        Expr::Alt(branches) => {
            let mut jmp_ends = Vec::with_capacity(branches.len());
            for (i, branch) in branches.iter().enumerate() {
                if i + 1 < branches.len() {
                    let split = push_vm_inst(insts, VmInst::Split(0, 0))?;
                    let left = insts.len();
                    compile_vm_expr(branch, flags, insts, zero_slots, work)?;
                    let jmp = push_vm_inst(insts, VmInst::Jmp(0))?;
                    let right = insts.len();
                    insts[split] = VmInst::Split(left, right);
                    jmp_ends.push(jmp);
                } else {
                    compile_vm_expr(branch, flags, insts, zero_slots, work)?;
                }
            }
            let end = insts.len();
            for jmp in jmp_ends {
                insts[jmp] = VmInst::Jmp(end);
            }
            Ok(())
        }
        Expr::Repeat {
            inner,
            min,
            max,
            lazy,
        } => {
            let cap_bounds = capture_range(inner);
            for _ in 0..*min {
                charge_work(work)?;
                if let Some((lo, hi)) = cap_bounds {
                    push_vm_inst(insts, VmInst::ClearCaps(lo, hi))?;
                }
                compile_vm_expr(inner, flags, insts, zero_slots, work)?;
            }
            match max {
                None => {
                    if *zero_slots >= MAX_BT_CAPTURES {
                        return Err(CompileError::DeferToServer);
                    }
                    let slot = *zero_slots;
                    *zero_slots += 1;
                    let split = push_vm_inst(insts, VmInst::Split(0, 0))?;
                    let body = insts.len();
                    push_vm_inst(insts, VmInst::ZeroGuardStart(slot))?;
                    if let Some((lo, hi)) = cap_bounds {
                        push_vm_inst(insts, VmInst::ClearCaps(lo, hi))?;
                    }
                    compile_vm_expr(inner, flags, insts, zero_slots, work)?;
                    push_vm_inst(insts, VmInst::ZeroGuardEnd(slot))?;
                    push_vm_inst(insts, VmInst::Jmp(split))?;
                    let end = insts.len();
                    insts[split] = if *lazy {
                        VmInst::Split(end, body)
                    } else {
                        VmInst::Split(body, end)
                    };
                }
                Some(hi) => {
                    if *hi > *min {
                        if *zero_slots >= MAX_BT_CAPTURES {
                            return Err(CompileError::DeferToServer);
                        }
                        let slot = *zero_slots;
                        *zero_slots += 1;
                        let mut splits = Vec::with_capacity(*hi - *min);
                        for _ in *min..*hi {
                            charge_work(work)?;
                            let split = push_vm_inst(insts, VmInst::Split(0, 0))?;
                            let body = insts.len();
                            push_vm_inst(insts, VmInst::ZeroGuardStart(slot))?;
                            if let Some((lo, hi_cap)) = cap_bounds {
                                push_vm_inst(insts, VmInst::ClearCaps(lo, hi_cap))?;
                            }
                            compile_vm_expr(inner, flags, insts, zero_slots, work)?;
                            push_vm_inst(insts, VmInst::ZeroGuardEnd(slot))?;
                            splits.push((split, body));
                        }
                        let final_end = insts.len();
                        for (split, body) in splits {
                            insts[split] = if *lazy {
                                VmInst::Split(final_end, body)
                            } else {
                                VmInst::Split(body, final_end)
                            };
                        }
                    }
                }
            }
            Ok(())
        }
    }
}

/// Sound O(AST) lower-bound check: returns `true` only when every match of `expr` MUST consume
/// at least one UTF-16 code unit, so an empty string `""` can never match.
fn ast_cannot_match_empty(expr: &Expr) -> bool {
    match expr {
        Expr::Literal(_) | Expr::Any | Expr::Class { .. } => true,
        Expr::Empty
        | Expr::AssertStart
        | Expr::AssertEnd
        | Expr::AssertWord(_)
        | Expr::Backref(_)
        | Expr::NamedBackref(_)
        | Expr::Lookaround { .. } => false,
        Expr::Group(inner) | Expr::Capture { inner, .. } | Expr::Flags { inner, .. } => {
            ast_cannot_match_empty(inner)
        }
        Expr::Concat(items) => items.iter().any(ast_cannot_match_empty),
        Expr::Alt(branches) => !branches.is_empty() && branches.iter().all(ast_cannot_match_empty),
        Expr::Repeat { inner, min, .. } => *min > 0 && ast_cannot_match_empty(inner),
    }
}

impl Pattern {
    pub(super) fn compile_cached_entry(src: &str) -> CachedPattern {
        if src.len() > MAX_PATTERN_BYTES {
            return CachedPattern::Deferred {
                cannot_match_empty: false,
            };
        }
        let (expr, captures, needs_backtrack, deferred) = match Parser::new(src).parse() {
            Ok(parsed) => parsed,
            Err(CompileError::InvalidSyntax) => return CachedPattern::InvalidSyntax,
            Err(CompileError::DeferToServer) => {
                return CachedPattern::Deferred {
                    cannot_match_empty: false,
                };
            }
        };
        let cannot_match_empty = ast_cannot_match_empty(&expr);
        if deferred {
            return CachedPattern::Deferred { cannot_match_empty };
        }
        match Self::compile_parsed(&expr, captures, needs_backtrack) {
            Ok(pat) => CachedPattern::Compiled(Arc::new(pat)),
            Err(CompileError::InvalidSyntax) => CachedPattern::InvalidSyntax,
            Err(CompileError::DeferToServer) => CachedPattern::Deferred { cannot_match_empty },
        }
    }

    fn compile_parsed(
        expr: &Expr,
        captures: usize,
        needs_backtrack: bool,
    ) -> Result<Self, CompileError> {
        if !needs_backtrack {
            let mut insts = Vec::new();
            let mut work = 0usize;
            compile_expr(expr, &mut insts, &mut work)?;
            push_inst(&mut insts, Inst::Match)?;
            return Ok(Self::Nfa(insts));
        }
        if captures > MAX_BT_CAPTURES {
            return Err(CompileError::DeferToServer);
        }
        let mut insts = Vec::new();
        let mut zero_slots = 0usize;
        let mut work = 0usize;
        compile_vm_expr(
            expr,
            VmFlags::default(),
            &mut insts,
            &mut zero_slots,
            &mut work,
        )?;
        push_vm_inst(&mut insts, VmInst::Match)?;
        Ok(Self::Backtrack {
            insts: Arc::from(insts),
            captures,
            zero_slots,
        })
    }
}

fn push_inst(insts: &mut Vec<Inst>, inst: Inst) -> Result<usize, CompileError> {
    if insts.len() >= MAX_STATES {
        return Err(CompileError::DeferToServer);
    }
    let idx = insts.len();
    insts.push(inst);
    Ok(idx)
}

fn charge_work(work: &mut usize) -> Result<(), CompileError> {
    charge_work_n(work, 1)
}

fn charge_work_n(work: &mut usize, cost: usize) -> Result<(), CompileError> {
    *work = work.saturating_add(cost);
    if *work > MAX_COMPILE_WORK {
        Err(CompileError::DeferToServer)
    } else {
        Ok(())
    }
}

fn compile_expr(expr: &Expr, insts: &mut Vec<Inst>, work: &mut usize) -> Result<(), CompileError> {
    charge_work(work)?;
    match expr {
        Expr::Empty => Ok(()),
        Expr::Literal(c) => {
            push_inst(insts, Inst::Literal(*c))?;
            Ok(())
        }
        Expr::Any => {
            push_inst(insts, Inst::Any)?;
            Ok(())
        }
        Expr::Class { negated, items } => {
            charge_work_n(work, items.len())?;
            push_inst(
                insts,
                Inst::Class {
                    negated: *negated,
                    items: Arc::clone(items),
                },
            )?;
            Ok(())
        }
        Expr::AssertStart => {
            push_inst(insts, Inst::AssertStart)?;
            Ok(())
        }
        Expr::AssertEnd => {
            push_inst(insts, Inst::AssertEnd)?;
            Ok(())
        }
        Expr::AssertWord(b) => {
            push_inst(insts, Inst::AssertWord(*b))?;
            Ok(())
        }
        Expr::Group(inner) | Expr::Capture { inner, .. } => compile_expr(inner, insts, work),
        Expr::Backref(_) | Expr::NamedBackref(_) | Expr::Lookaround { .. } | Expr::Flags { .. } => {
            Err(CompileError::DeferToServer)
        }
        Expr::Concat(items) => {
            for item in items {
                compile_expr(item, insts, work)?;
            }
            Ok(())
        }
        Expr::Alt(branches) => {
            let mut jmp_ends = Vec::with_capacity(branches.len());
            for (i, branch) in branches.iter().enumerate() {
                if i + 1 < branches.len() {
                    let split = push_inst(insts, Inst::Split(0, 0))?;
                    let left = insts.len();
                    compile_expr(branch, insts, work)?;
                    let jmp = push_inst(insts, Inst::Jmp(0))?;
                    let right = insts.len();
                    insts[split] = Inst::Split(left, right);
                    jmp_ends.push(jmp);
                } else {
                    compile_expr(branch, insts, work)?;
                }
            }
            let end = insts.len();
            for jmp in jmp_ends {
                insts[jmp] = Inst::Jmp(end);
            }
            Ok(())
        }
        Expr::Repeat {
            inner,
            min,
            max,
            lazy: _,
        } => {
            for _ in 0..*min {
                charge_work(work)?;
                compile_expr(inner, insts, work)?;
            }
            match max {
                None => {
                    let split = push_inst(insts, Inst::Split(0, 0))?;
                    let body = insts.len();
                    compile_expr(inner, insts, work)?;
                    push_inst(insts, Inst::Jmp(split))?;
                    let end = insts.len();
                    insts[split] = Inst::Split(body, end);
                }
                Some(hi) => {
                    for _ in *min..*hi {
                        charge_work(work)?;
                        let split = push_inst(insts, Inst::Split(0, 0))?;
                        let body = insts.len();
                        compile_expr(inner, insts, work)?;
                        let end = insts.len();
                        insts[split] = Inst::Split(body, end);
                    }
                }
            }
            Ok(())
        }
    }
}
