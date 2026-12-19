#[test]
fn effect_op_requires_its_inputs() {
    assert!(valid_effect(100, false, false));
    assert!(valid_effect(124, true, false));
    assert!(valid_effect(120, true, true));
    assert!(!valid_effect(124, false, false));
    assert!(!valid_effect(120, true, false));
    assert!(!valid_effect(-1, false, false));
}

#[test]
fn gpu_effects_match_software() {
    let Some(path) = std::env::var_os("EMBERFALL_EFFECT_REFERENCE") else {
        eprintln!("Set EMBERFALL_EFFECT_REFERENCE to compare GpuLayerOps with the CPU renderer");
        return;
    };
    let records = std::process::Command::new(path)
        .output()
        .expect("failed to run effect_reference");
    assert!(
        records.status.success(),
        "effect_reference failed: {}",
        String::from_utf8_lossy(&records.stderr)
    );
    let mut gpu = test_gpu().expect("the effect matrix needs a hardware or software GPU adapter");
    let mut data = records.stdout.as_slice();
    let mut token = 0u64;
    let mut failures = Vec::new();
    let mut count = 0;
    fn take<'a>(data: &mut &'a [u8], n: usize) -> &'a [u8] {
        let (a, b) = data.split_at(n);
        *data = b;
        a
    }
    fn word(data: &mut &[u8]) -> i32 {
        i32::from_ne_bytes(take(data, 4).try_into().unwrap())
    }
    fn rect(data: &mut &[u8]) -> EfRenderRect {
        EfRenderRect {
            x: word(data), y: word(data), width: word(data), height: word(data),
        }
    }
    while !data.is_empty() {
        let effect = word(&mut data);
        let w = word(&mut data) as u32;
        let h = word(&mut data) as u32;
        let num = word(&mut data) as usize;
        let mut ops = Vec::with_capacity(num);
        let mut tables: Vec<Vec<i32>> = Vec::new();
        for _ in 0..num {
            let mut op = EfRenderLayerOp {
                kind: word(&mut data),
                opacity: word(&mut data),
                has_mask: word(&mut data),
                use_alpha: word(&mut data),
                color_key: word(&mut data),
                additive: word(&mut data),
                content: rect(&mut data),
                source: rect(&mut data),
                destination: rect(&mut data),
                detail_content: rect(&mut data),
                color: std::array::from_fn(|_| word(&mut data)),
                add: std::array::from_fn(|_| word(&mut data)),
                alpha: word(&mut data),
                wipe_len: word(&mut data) as u32,
                ..Default::default()
            };
            if op.wipe_len > 0 {
                tables.push((0..op.wipe_len).map(|_| word(&mut data)).collect());
                op.wipe_data = tables.last().unwrap().as_ptr();
            }
            if op.content.width > 0 {
                token += 1;
                op.texture_token = token;
                op.texture_width = op.content.width as u32;
                op.texture_height = op.content.height as u32;
                let len = (op.texture_width * op.texture_height * 4) as usize;
                op.texture_rgba = take(&mut data, len).as_ptr();
            }
            if op.detail_content.width > 0 {
                token += 1;
                op.detail_token = token;
                let len = (op.detail_content.width * op.detail_content.height * 4) as usize;
                op.detail_rgba = take(&mut data, len).as_ptr();
            }
            ops.push(op);
        }
        let expected = take(&mut data, (w * h * 3) as usize);
        let actual = gpu_render(&mut gpu, w, h, &ops);
        if let Some(i) = actual.iter().zip(expected).position(|(a, b)| a != b) {
            failures.push((effect, w, h, i, expected[i], actual[i]));
        }
        count += 1;
    }
    eprintln!("Compared {count} effect frames against C++ RGB");
    assert!(count >= 206);
    assert!(failures.is_empty(), "effect, width, height, byte, CPU, GPU: {failures:?}");
}
