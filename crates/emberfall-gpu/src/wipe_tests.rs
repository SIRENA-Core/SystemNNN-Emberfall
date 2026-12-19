// These tests share layer_compose::tests' headless GPU and readback helpers.
fn wipe_endpoints(
    width: u32,
    height: u32,
    token: u64,
    before: &[u8],
    after: &[u8],
) -> [EfRenderLayerOp; 2] {
    let rect = EfRenderRect {
        x: 0,
        y: 0,
        width: width as i32,
        height: height as i32,
    };
    let first = EfRenderLayerOp {
        kind: EF_RENDER_OP_PICTURE,
        texture_rgba: before.as_ptr(),
        texture_token: token,
        texture_width: width,
        texture_height: height,
        content: rect,
        source: rect,
        destination: rect,
        opacity: 100,
        ..Default::default()
    };
    let second = EfRenderLayerOp {
        kind: EF_RENDER_OP_WIPE,
        texture_rgba: after.as_ptr(),
        texture_token: token + 1,
        texture_width: width,
        texture_height: height,
        content: rect,
        ..Default::default()
    };
    [first, second]
}

#[test]
fn wipe_rejects_invalid_scanlines_and_shard_links() {
    assert!(valid_wipe(0, 8, 2, &[]));
    assert!(!valid_wipe(96, 8, 2, &[]));
    assert!(!valid_wipe(24, 8, 2, &[0]));
    assert!(!valid_wipe(28, 8, 1, &[2, 4, 3, 6]));
    assert!(!valid_wipe(8, 8, 1, &[2, 9]));
    assert!(!valid_wipe(69, 8, 1, &[2, 0]));
    assert!(valid_wipe(34, 8, 1, &[1, 0, 2, 5, 2, 0]));
    assert!(!valid_wipe(34, 8, 1, &[1, 1, 2, 5, 2, 0])); // self-link
    assert!(!valid_wipe(35, 8, 1, &[1, 0, 2, 5, 3, 0])); // source outside image
    assert!(!valid_wipe(35, 8, 1, &[2, 0, 2, 5, 2, 0])); // invalid span start
    assert!(!valid_wipe(35, 8, 1, &[1, 0, 2, 5, 2])); // truncated
}

#[test]
fn gpu_wipe_endpoints_fade_and_shard_priority() {
    let Some(mut gpu) = test_gpu() else {
        return;
    };
    let before = [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255];
    let after = solid_texture(4, 1, [20, 21, 22, 255]);
    let mut ops = wipe_endpoints(4, 1, 1, &before, &after);
    ops[1].color = [0, 0, 2];
    assert_eq!(
        gpu_render(&mut gpu, 4, 1, &ops),
        (1..=12).collect::<Vec<u8>>()
    );
    ops[1].color = [0, 1, 2];
    assert_eq!(
        gpu_render(&mut gpu, 4, 1, &ops),
        [11, 12, 13, 12, 13, 14, 14, 15, 16, 15, 16, 17]
    );
    ops[1].color = [0, 2, 2];
    assert_eq!(gpu_render(&mut gpu, 4, 1, &ops), [20, 21, 22].repeat(4));
    // Row 0 contains two overlapping spans. The second samples x + 1
    // and wins at x = 2, while x = 3 stays uncovered.
    let data = [6, 0, 0, 3, 0, 0, 1, 2, 3, -1, 0];
    ops[1].color = [34, 1, 2];
    ops[1].wipe_data = data.as_ptr();
    ops[1].wipe_len = data.len() as u32;
    assert_eq!(
        gpu_render(&mut gpu, 4, 1, &ops),
        [1, 2, 3, 4, 5, 6, 10, 11, 12, 20, 21, 22]
    );
}

// The standalone oracle uses the real CPU renderer, not a second version
// of the shader formulas. Pass its executable path to opt into the matrix:
// EMBERFALL_WIPE_REFERENCE=... cargo test -p emberfall-gpu gpu_wipes_match_software
#[test]
fn gpu_wipes_match_software() {
    let Some(reference) = std::env::var_os("EMBERFALL_WIPE_REFERENCE") else {
        eprintln!("Set EMBERFALL_WIPE_REFERENCE to run the C++ wipe comparison matrix");
        return;
    };
    let mut gpu = test_gpu().expect("a GPU adapter is required for the wipe comparison matrix");
    let cases = [
        (1_u32, 1_u32, 1_i32, 2_i32),
        (5, 3, 2, 3),
        (17, 13, 3, 16),
        (97, 65, 5, 11),
        (74, 93, 14, 17),
        (73, 90, 58_300, 65_535),
        (197, 105, 8, 16),
    ];
    for (index, (w, h, frame, frames)) in cases.into_iter().enumerate() {
        let output = std::process::Command::new(&reference)
            .args([
                w.to_string(),
                h.to_string(),
                frame.to_string(),
                frames.to_string(),
            ])
            .output()
            .expect("failed to start wipe_reference");
        assert!(output.status.success(), "failed to run wipe_reference");
        let pixels = (w * h) as usize;
        let (before, rest) = output.stdout.split_at(4 * pixels);
        let (after, mut records) = rest.split_at(4 * pixels);
        let mut ops = wipe_endpoints(w, h, 1 + 2 * index as u64, before, after);
        for kind in 0..=95 {
            let count = u32::from_ne_bytes(records[..4].try_into().unwrap());
            let (raw, rest) = records[4..].split_at(4 * count as usize);
            let geometry: Vec<_> = raw
                .chunks_exact(4)
                .map(|b| i32::from_ne_bytes(b.try_into().unwrap()))
                .collect();
            let (expected, rest) = rest.split_at(3 * pixels);
            records = rest;
            let label = format!("wipe {kind}, frame {frame}/{frames}, {w}x{h}");
            assert!(
                valid_wipe(kind, w, h, &geometry),
                "{label}: invalid geometry"
            );
            ops[1].color = [kind, frame, frames];
            ops[1].wipe_data = if geometry.is_empty() {
                std::ptr::null()
            } else {
                geometry.as_ptr()
            };
            ops[1].wipe_len = count;
            let rendered = gpu_render(&mut gpu, w, h, &ops);
            assert_eq!(rendered.len(), expected.len());
            if let Some(i) = rendered.iter().zip(expected).position(|(a, b)| a != b) {
                panic!(
                    "{label}: x={}, y={}, channel={} rendered={} expected={}",
                    (i / 3) % w as usize,
                    (i / 3) / w as usize,
                    i % 3,
                    rendered[i],
                    expected[i],
                );
            }
        }
        assert!(records.is_empty());
    }
}
