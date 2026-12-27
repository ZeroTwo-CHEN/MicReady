// Regenerate the 32-bit tray icons with "rustc icons.rs && icons.exe".
fn main() {
    for (file, color, shape) in [
        ("active.ico", [0, 133, 112], 0),
        ("paused.ico", [91, 105, 124], 1),
        ("retry.ico", [190, 96, 12], 2),
    ] {
        let mut data = vec![0u8; 22 + 40 + 32 * 32 * 4 + 32 * 4];
        data[..16].copy_from_slice(&[0, 0, 1, 0, 1, 0, 32, 32, 0, 0, 1, 0, 32, 0, 168, 16]);
        data[18] = 22;
        data[22] = 40;
        data[26] = 32;
        data[30] = 64;
        data[34] = 1;
        data[36] = 32;
        for i in 0..1024 {
            let (mut inside, mut white) = (0, 0);
            for k in 0..16 {
                let x = (i % 32) as f32 + (k % 4) as f32 / 4. + 0.125 - 16.;
                let y = 16. - (i / 32) as f32 - (k / 4) as f32 / 4. - 0.125;
                if x * x + y * y > 15.5 * 15.5 {
                    continue;
                }
                inside += 1;
                let bar = |cx: f32, h: f32, r: f32| {
                    (x - cx).powi(2) + (y.abs() - h).max(0.).powi(2) < r * r
                };
                if match shape {
                    0 => {
                        bar(0., 8., 1.55)
                            || bar(x.signum() * 5., 5., 1.55)
                            || bar(x.signum() * 10., 1.6, 1.55)
                    }
                    1 => bar(x.signum() * 4., 5., 2.2),
                    _ => x.abs() < 2. && ((-9.0..3.).contains(&y) || (5.0..9.).contains(&y)),
                } {
                    white += 1;
                }
            }
            let p = 62 + i * 4;
            if inside > 0 {
                for j in 0..3 {
                    data[p + j] = ((color[2 - j] * (inside - white) + 255 * white) / inside) as u8;
                }
                data[p + 3] = (255 * inside / 16) as u8;
            }
        }
        std::fs::write(file, data).unwrap();
    }
}
