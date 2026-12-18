use super::{
    QrMatrix, SPECS,
    codewords::{gf_mul, push_bits, rs_generator, rs_remainder},
    encode,
    mask::{format_bits, mask_condition, version_bits},
    matrix::place_function_patterns,
};

/// Independent QR matrix verifier: reads back format/version info, unmasks data bits,
/// de-interleaves blocks, checks every GF(256) Reed-Solomon syndrome == 0, and decodes the
/// exact UTF-8 payload.
fn decode_and_verify(qr: &QrMatrix) -> String {
    let size = qr.side;
    let version = ((size - 17) / 4) as u8;
    let at = |r: usize, c: usize| qr.modules[r * size + c];

    // Verify dark module and timing patterns.
    assert!(at(size - 8, 8), "fixed dark module missing");
    for i in 8..size - 8 {
        assert_eq!(at(6, i), i % 2 == 0, "row timing mismatch at {i}");
        assert_eq!(at(i, 6), i % 2 == 0, "col timing mismatch at {i}");
    }

    // Read both format copies and verify they agree.
    let mut copy1 = 0u16;
    for (idx, (r, c)) in [
        (8, 0),
        (8, 1),
        (8, 2),
        (8, 3),
        (8, 4),
        (8, 5),
        (8, 7),
        (8, 8),
        (7, 8),
        (5, 8),
        (4, 8),
        (3, 8),
        (2, 8),
        (1, 8),
        (0, 8),
    ]
    .into_iter()
    .enumerate()
    {
        if at(r, c) {
            copy1 |= 1 << (14 - idx);
        }
    }
    let mut copy2 = 0u16;
    for i in 0..7 {
        if at(size - 1 - i, 8) {
            copy2 |= 1 << (14 - i);
        }
    }
    for i in 7..15 {
        if at(8, size - 15 + i) {
            copy2 |= 1 << (14 - i);
        }
    }
    assert_eq!(copy1, copy2, "format info copies disagree");
    let unmasked_fmt = copy1 ^ 0x5412;
    let ec_format_bits = (unmasked_fmt >> 13) & 0b11;
    let mask = (unmasked_fmt >> 10) & 0b111;
    assert_eq!(
        copy1,
        format_bits(ec_format_bits, mask),
        "format BCH mismatch"
    );

    if version >= 7 {
        let mut v_bl = 0u32;
        let mut v_tr = 0u32;
        for i in 0..18 {
            let a = size - 11 + (i % 3);
            let b = i / 3;
            if at(a, b) {
                v_bl |= 1 << i;
            }
            if at(b, a) {
                v_tr |= 1 << i;
            }
        }
        assert_eq!(v_bl, v_tr, "version info copies disagree");
        assert_eq!(v_bl, version_bits(version), "version BCH mismatch");
    }

    let spec = *SPECS
        .iter()
        .find(|s| s.version == version && s.ec_format_bits == ec_format_bits)
        .expect("matching version spec");

    let mut dummy_modules = vec![false; size * size];
    let mut function = vec![false; size * size];
    place_function_patterns(spec, &mut dummy_modules, &mut function);

    // Extract and unmask data bits in standard zigzag order.
    let mut raw_bits = Vec::new();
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
                let mut bit = qr.modules[idx];
                if mask_condition(mask, r, c) {
                    bit = !bit;
                }
                raw_bits.push(bit);
            }
        }
        upward = !upward;
        col -= 2;
    }
    let total_blocks = spec.group1_blocks + spec.group2_blocks;
    let total_codewords = spec.total_data_codewords + total_blocks * spec.ec_codewords_per_block;
    assert!(raw_bits.len() >= total_codewords * 8);
    let codewords: Vec<u8> = raw_bits[..total_codewords * 8]
        .as_chunks::<8>()
        .0
        .iter()
        .map(|chunk| chunk.iter().fold(0u8, |acc, &b| (acc << 1) | u8::from(b)))
        .collect();

    // De-interleave data and EC blocks, and verify RS syndrome == 0 for every block.
    let mut data_blocks: Vec<Vec<u8>> = (0..spec.group1_blocks)
        .map(|_| Vec::with_capacity(spec.group1_data))
        .chain((0..spec.group2_blocks).map(|_| Vec::with_capacity(spec.group2_data)))
        .collect();
    let max_data = spec.group1_data.max(spec.group2_data);
    let mut pos = 0;
    for i in 0..max_data {
        for (b_idx, block) in data_blocks.iter_mut().enumerate() {
            let limit = if b_idx < spec.group1_blocks {
                spec.group1_data
            } else {
                spec.group2_data
            };
            if i < limit {
                block.push(codewords[pos]);
                pos += 1;
            }
        }
    }
    let mut ec_blocks: Vec<Vec<u8>> = (0..total_blocks)
        .map(|_| Vec::with_capacity(spec.ec_codewords_per_block))
        .collect();
    for _ in 0..spec.ec_codewords_per_block {
        for ec in &mut ec_blocks {
            ec.push(codewords[pos]);
            pos += 1;
        }
    }
    let generator = rs_generator(spec.ec_codewords_per_block);
    for (data, ec) in data_blocks.iter().zip(&ec_blocks) {
        assert_eq!(rs_remainder(data, &generator), *ec, "RS EC mismatch");
        // Evaluating codeword polynomial at alpha^0 .. alpha^{k-1} must yield 0.
        let mut root = 1u8;
        for _ in 0..spec.ec_codewords_per_block {
            let mut eval = 0u8;
            for &b in data.iter().chain(ec.iter()) {
                eval = gf_mul(eval, root) ^ b;
            }
            assert_eq!(eval, 0, "non-zero RS syndrome");
            root = gf_mul(root, 2);
        }
    }

    // Decode byte-mode payload from concatenated data blocks.
    let mut data_bits = Vec::new();
    for b in data_blocks.into_iter().flatten() {
        push_bits(&mut data_bits, b as u32, 8);
    }
    let read_u32 = |start: usize, len: usize| -> u32 {
        data_bits[start..start + len]
            .iter()
            .fold(0u32, |acc, &b| (acc << 1) | u32::from(b))
    };
    assert_eq!(read_u32(0, 4), 0b0100, "expected Byte mode");
    let count_bits = spec.char_count_bits();
    let len = read_u32(4, count_bits) as usize;
    let mut payload = Vec::with_capacity(len);
    for i in 0..len {
        payload.push(read_u32(4 + count_bits + i * 8, 8) as u8);
    }
    String::from_utf8(payload).expect("valid UTF-8 payload")
}

#[test]
fn encodes_and_decodes_pairing_urls_across_versions() {
    assert_eq!(version_bits(7), 0x07C94);
    assert_eq!(format_bits(0b00, 0), 0x5412);
    let urls = [
        "https://cn.test/p",                                                    // V1-M
        "https://codenomad-a1b2c3d4.opentunnel.xyz/remote-pair?code=AB12-CD34", // V4/5-M
        "https://codenomad-0123456789abcdef0123456789abcdef.opentunnel.xyz/remote-pair?code=ABCD-EFGH-IJKL-MNOP&v=2&origin=direct", // V7-M (version info bits)
        &format!(
            "https://codenomad.example.test/remote-pair?code={}",
            "A".repeat(190)
        ),             // V10-L fallback
    ];
    for url in urls {
        let qr = encode(url).unwrap_or_else(|| panic!("failed to encode {} bytes", url.len()));
        assert_eq!(qr.modules.len(), qr.side * qr.side);
        assert_eq!(decode_and_verify(&qr), url);
    }
}
