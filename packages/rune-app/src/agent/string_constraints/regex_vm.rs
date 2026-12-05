use super::MatchBudget;
use super::regex_ast::{eq_u16_icase, is_line_terminator_u16, is_word_u16};
use super::regex_compiler::{Inst, MAX_BT_STACK, MAX_LOOKAROUND_DEPTH, Pattern, VmInst};
#[derive(Clone)]
struct BtFrame {
    pc: usize,
    pos: usize,
    caps: Vec<Option<(usize, usize)>>,
    open: Vec<Option<usize>>,
    zeros: Vec<Option<usize>>,
}

#[allow(clippy::too_many_arguments)]
fn run_vm(
    insts: &[VmInst],
    captures: usize,
    zero_slots: usize,
    units: &[u16],
    start_pos: usize,
    required_end: Option<usize>,
    init_caps: Option<&[Option<(usize, usize)>]>,
    budget: &mut MatchBudget,
    depth: usize,
) -> Option<Option<Vec<Option<(usize, usize)>>>> {
    if depth > MAX_LOOKAROUND_DEPTH {
        return None;
    }
    let mut stack = Vec::with_capacity(32);
    let mut caps = vec![None; captures];
    if let Some(seed) = init_caps {
        let len = seed.len().min(captures);
        caps[..len].copy_from_slice(&seed[..len]);
    }
    stack.push(BtFrame {
        pc: 0,
        pos: start_pos,
        caps,
        open: vec![None; captures],
        zeros: vec![None; zero_slots],
    });
    while let Some(mut frame) = stack.pop() {
        loop {
            if !budget.consume(1) {
                return None;
            }
            let Some(inst) = insts.get(frame.pc) else {
                break;
            };
            match inst {
                VmInst::Match => {
                    if required_end.is_none_or(|end| frame.pos == end) {
                        return Some(Some(frame.caps));
                    }
                    break;
                }
                VmInst::Jmp(target) => {
                    frame.pc = *target;
                }
                VmInst::Split(first, second) => {
                    if stack.len() >= MAX_BT_STACK {
                        return None;
                    }
                    let mut alt = frame.clone();
                    alt.pc = *second;
                    stack.push(alt);
                    frame.pc = *first;
                }
                VmInst::Literal { unit, ignore_case } => {
                    let Some(&u) = units.get(frame.pos) else {
                        break;
                    };
                    let ok = if *ignore_case {
                        eq_u16_icase(u, *unit)
                    } else {
                        u == *unit
                    };
                    if !ok {
                        break;
                    }
                    frame.pos += 1;
                    frame.pc += 1;
                }
                VmInst::Any { dot_all } => {
                    let Some(&u) = units.get(frame.pos) else {
                        break;
                    };
                    if !*dot_all && is_line_terminator_u16(u) {
                        break;
                    }
                    frame.pos += 1;
                    frame.pc += 1;
                }
                VmInst::Class {
                    negated,
                    items,
                    ignore_case,
                } => {
                    let Some(&u) = units.get(frame.pos) else {
                        break;
                    };
                    if !budget.consume(items.len()) {
                        return None;
                    }
                    let hit = items.iter().any(|item| {
                        if *ignore_case {
                            item.matches_icase(u)
                        } else {
                            item.matches(u)
                        }
                    });
                    if (*negated && hit) || (!*negated && !hit) {
                        break;
                    }
                    frame.pos += 1;
                    frame.pc += 1;
                }
                VmInst::AssertStart { multiline } => {
                    let ok = frame.pos == 0
                        || (*multiline
                            && frame
                                .pos
                                .checked_sub(1)
                                .and_then(|i| units.get(i))
                                .is_some_and(|&u| is_line_terminator_u16(u)));
                    if !ok {
                        break;
                    }
                    frame.pc += 1;
                }
                VmInst::AssertEnd { multiline } => {
                    let ok = frame.pos == units.len()
                        || (*multiline
                            && units
                                .get(frame.pos)
                                .is_some_and(|&u| is_line_terminator_u16(u)));
                    if !ok {
                        break;
                    }
                    frame.pc += 1;
                }
                VmInst::AssertWord(want_boundary) => {
                    let prev = frame.pos.checked_sub(1).and_then(|i| units.get(i).copied());
                    let curr = units.get(frame.pos).copied();
                    let is_boundary =
                        prev.is_some_and(is_word_u16) != curr.is_some_and(is_word_u16);
                    if is_boundary != *want_boundary {
                        break;
                    }
                    frame.pc += 1;
                }
                VmInst::SaveStart(index) => {
                    if let Some(slot) = frame.open.get_mut(index.saturating_sub(1)) {
                        *slot = Some(frame.pos);
                    }
                    frame.pc += 1;
                }
                VmInst::SaveEnd(index) => {
                    let i = index.saturating_sub(1);
                    if let Some(start) = frame.open.get(i).copied().flatten()
                        && let Some(slot) = frame.caps.get_mut(i)
                    {
                        *slot = Some((start, frame.pos));
                    }
                    frame.pc += 1;
                }
                VmInst::ClearCaps(lo, hi) => {
                    for idx in *lo..=*hi {
                        let i = idx.saturating_sub(1);
                        if let Some(slot) = frame.caps.get_mut(i) {
                            *slot = None;
                        }
                        if let Some(slot) = frame.open.get_mut(i) {
                            *slot = None;
                        }
                    }
                    frame.pc += 1;
                }
                VmInst::ZeroGuardStart(slot) => {
                    if let Some(cell) = frame.zeros.get_mut(*slot) {
                        *cell = Some(frame.pos);
                    }
                    frame.pc += 1;
                }
                VmInst::ZeroGuardEnd(slot) => {
                    if frame.zeros.get(*slot).copied().flatten() == Some(frame.pos) {
                        break;
                    }
                    frame.pc += 1;
                }
                VmInst::Backref { index, ignore_case } => {
                    let captured = frame.caps.get(index.saturating_sub(1)).copied().flatten();
                    if let Some((start, end)) = captured {
                        let len = end.saturating_sub(start);
                        if !budget.consume(len.max(1)) {
                            return None;
                        }
                        let Some(target) = units.get(frame.pos..frame.pos + len) else {
                            break;
                        };
                        let source = &units[start..end];
                        let matched = if *ignore_case {
                            source
                                .iter()
                                .zip(target.iter())
                                .all(|(&a, &b)| eq_u16_icase(a, b))
                        } else {
                            source == target
                        };
                        if !matched {
                            break;
                        }
                        frame.pos += len;
                    }
                    frame.pc += 1;
                }
                VmInst::Lookaround {
                    positive,
                    behind,
                    sub,
                    zero_slots: sub_zeros,
                } => {
                    let sub_match = if *behind {
                        let mut found = None;
                        for s in (0..=frame.pos).rev() {
                            if !budget.consume(1) {
                                return None;
                            }
                            let res = run_vm(
                                sub,
                                captures,
                                *sub_zeros,
                                units,
                                s,
                                Some(frame.pos),
                                Some(&frame.caps),
                                budget,
                                depth + 1,
                            )?;
                            if let Some(new_caps) = res {
                                found = Some(new_caps);
                                break;
                            }
                        }
                        found
                    } else {
                        run_vm(
                            sub,
                            captures,
                            *sub_zeros,
                            units,
                            frame.pos,
                            None,
                            Some(&frame.caps),
                            budget,
                            depth + 1,
                        )?
                    };
                    if *positive {
                        let Some(new_caps) = sub_match else {
                            break;
                        };
                        frame.caps = new_caps;
                    } else if sub_match.is_some() {
                        break;
                    }
                    frame.pc += 1;
                }
            }
        }
    }
    Some(None)
}

impl Pattern {
    pub(super) fn is_match_budgeted(&self, text: &str, budget: &mut MatchBudget) -> Option<bool> {
        match self {
            Self::Nfa(insts) => Self::is_match_nfa(insts, text, budget),
            Self::Backtrack {
                insts,
                captures,
                zero_slots,
            } => {
                let units: Vec<u16> = text.encode_utf16().collect();
                for start in 0..=units.len() {
                    let res = run_vm(
                        insts,
                        *captures,
                        *zero_slots,
                        &units,
                        start,
                        None,
                        None,
                        budget,
                        0,
                    )?;
                    if res.is_some() {
                        return Some(true);
                    }
                }
                Some(false)
            }
        }
    }

    fn is_match_nfa(insts: &[Inst], text: &str, budget: &mut MatchBudget) -> Option<bool> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let n = insts.len();
        let mut visited = vec![0u32; n];
        let mut stamp = 1u32;
        let mut current = Vec::with_capacity(n.min(64));
        let mut next = Vec::with_capacity(n.min(64));
        let mut stack = Vec::with_capacity(n.min(64));
        if !Self::add_state(
            insts,
            0,
            0,
            &units,
            &mut visited,
            stamp,
            &mut current,
            &mut stack,
            budget,
        ) {
            return None;
        }
        if current.iter().any(|&pc| matches!(insts[pc], Inst::Match)) {
            return Some(true);
        }
        for (pos, &unit) in units.iter().enumerate() {
            stamp = stamp.wrapping_add(1);
            if stamp == 0 {
                for slot in &mut visited {
                    *slot = 0;
                }
                stamp = 1;
            }
            next.clear();
            for &pc in &current {
                if !budget.consume(1) {
                    return None;
                }
                let matched = match &insts[pc] {
                    Inst::Literal(u) => unit == *u,
                    Inst::Any => !is_line_terminator_u16(unit),
                    Inst::Class { negated, items } => {
                        if !budget.consume(items.len()) {
                            return None;
                        }
                        let hit = items.iter().any(|item| item.matches(unit));
                        if *negated { !hit } else { hit }
                    }
                    _ => false,
                };
                if matched
                    && !Self::add_state(
                        insts,
                        pc + 1,
                        pos + 1,
                        &units,
                        &mut visited,
                        stamp,
                        &mut next,
                        &mut stack,
                        budget,
                    )
                {
                    return None;
                }
            }
            // Unanchored ECMAScript RegExp.test semantics: a match may start at any UTF-16 offset.
            if !Self::add_state(
                insts,
                0,
                pos + 1,
                &units,
                &mut visited,
                stamp,
                &mut next,
                &mut stack,
                budget,
            ) {
                return None;
            }
            std::mem::swap(&mut current, &mut next);
            if current.iter().any(|&pc| matches!(insts[pc], Inst::Match)) {
                return Some(true);
            }
        }
        Some(false)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_state(
        insts: &[Inst],
        start: usize,
        pos: usize,
        units: &[u16],
        visited: &mut [u32],
        stamp: u32,
        out: &mut Vec<usize>,
        stack: &mut Vec<usize>,
        budget: &mut MatchBudget,
    ) -> bool {
        stack.clear();
        stack.push(start);
        while let Some(pc) = stack.pop() {
            if !budget.consume(1) {
                return false;
            }
            if pc >= insts.len() || visited[pc] == stamp {
                continue;
            }
            visited[pc] = stamp;
            match insts[pc] {
                Inst::Jmp(target) => stack.push(target),
                Inst::Split(a, b) => {
                    stack.push(b);
                    stack.push(a);
                }
                Inst::AssertStart => {
                    if pos == 0 {
                        stack.push(pc + 1);
                    }
                }
                Inst::AssertEnd => {
                    if pos == units.len() {
                        stack.push(pc + 1);
                    }
                }
                Inst::AssertWord(want_boundary) => {
                    let prev = pos.checked_sub(1).and_then(|i| units.get(i).copied());
                    let curr = units.get(pos).copied();
                    let is_boundary =
                        prev.is_some_and(is_word_u16) != curr.is_some_and(is_word_u16);
                    if is_boundary == want_boundary {
                        stack.push(pc + 1);
                    }
                }
                _ => out.push(pc),
            }
        }
        true
    }
}
