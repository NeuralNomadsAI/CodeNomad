//! QR function patterns (timing, finder, alignment, reserved areas) and zigzag data bit placement.

use super::VersionSpec;

fn set_fn(
    size: usize,
    r: usize,
    c: usize,
    dark: bool,
    modules: &mut [bool],
    function: &mut [bool],
) {
    let idx = r * size + c;
    modules[idx] = dark;
    function[idx] = true;
}

fn place_finder(size: usize, top: isize, left: isize, modules: &mut [bool], function: &mut [bool]) {
    for dr in -1..=7 {
        for dc in -1..=7 {
            let r = top + dr;
            let c = left + dc;
            if r < 0 || c < 0 || r >= size as isize || c >= size as isize {
                continue;
            }
            let dist = (dr - 3).abs().max((dc - 3).abs());
            let dark = (0..=6).contains(&dr) && (0..=6).contains(&dc) && (dist != 2 && dist <= 3);
            set_fn(size, r as usize, c as usize, dark, modules, function);
        }
    }
}

fn alignment_centers(version: u8) -> Vec<usize> {
    let size = version as usize * 4 + 17;
    match version {
        1 => Vec::new(),
        2..=6 => vec![6, size - 7],
        7..=10 => vec![6, 6 + (size - 13) / 2, size - 7],
        _ => Vec::new(),
    }
}

pub(super) fn place_function_patterns(
    spec: VersionSpec,
    modules: &mut [bool],
    function: &mut [bool],
) {
    let size = spec.side();
    // Timing patterns (placed first so finder/alignment override intersections cleanly).
    for i in 0..size {
        let dark = i % 2 == 0;
        set_fn(size, 6, i, dark, modules, function);
        set_fn(size, i, 6, dark, modules, function);
    }

    // Finder patterns + white separators.
    place_finder(size, 0, 0, modules, function);
    place_finder(size, 0, (size - 7) as isize, modules, function);
    place_finder(size, (size - 7) as isize, 0, modules, function);

    // Alignment patterns (skipping corners occupied by the 3 finders).
    let centers = alignment_centers(spec.version);
    for (ri, &cr) in centers.iter().enumerate() {
        for (ci, &cc) in centers.iter().enumerate() {
            let last = centers.len() - 1;
            if (ri == 0 && ci == 0) || (ri == 0 && ci == last) || (ri == last && ci == 0) {
                continue;
            }
            for dr in -2..=2isize {
                for dc in -2..=2isize {
                    let dark = dr.abs().max(dc.abs()) != 1;
                    set_fn(
                        size,
                        (cr as isize + dr) as usize,
                        (cc as isize + dc) as usize,
                        dark,
                        modules,
                        function,
                    );
                }
            }
        }
    }

    // Reserve format information areas + fixed dark module.
    for i in 0..=8 {
        if i != 6 {
            set_fn(size, 8, i, false, modules, function);
            set_fn(size, i, 8, false, modules, function);
        }
    }
    for i in 0..8 {
        set_fn(size, 8, size - 1 - i, false, modules, function);
        set_fn(size, size - 1 - i, 8, false, modules, function);
    }
    set_fn(size, size - 8, 8, true, modules, function);

    // Reserve version information blocks for V7+.
    if spec.version >= 7 {
        for i in 0..18 {
            let a = size - 11 + (i % 3);
            let b = i / 3;
            set_fn(size, a, b, false, modules, function);
            set_fn(size, b, a, false, modules, function);
        }
    }
}

pub(super) fn place_data_bits(
    codewords: &[u8],
    size: usize,
    function: &[bool],
    modules: &mut [bool],
) {
    let mut bit_index = 0usize;
    let total_bits = codewords.len() * 8;
    let mut col = size as isize - 1;
    let mut upward = true;
    while col > 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..size {
            let r = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let c = (col - dx) as usize;
                let idx = r * size + c;
                if function[idx] {
                    continue;
                }
                let dark = if bit_index < total_bits {
                    let byte = codewords[bit_index / 8];
                    ((byte >> (7 - (bit_index % 8))) & 1) != 0
                } else {
                    false
                };
                modules[idx] = dark;
                bit_index += 1;
            }
        }
        upward = !upward;
        col -= 2;
    }
}
