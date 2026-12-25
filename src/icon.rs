// A small tree frog for the window, tray and embedded Windows icon.
pub fn pixels(n: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..n {
        for x in 0..n {
            let mut sum = [0_u32; 4];
            for i in 0..16 {
                let x = (((x * 4 + i % 4) as f32 + 0.5) / (4 * n) as f32 - 0.5).abs() * 2.;
                let y = (((y * 4 + i / 4) as f32 + 0.5) / (4 * n) as f32 - 0.5) * 2.;
                let r = |cx: f32, cy: f32| ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                let ink = [14, 54, 60, 255];
                let c = if r(0.35, -0.22) < 0.085 {
                    ink
                } else if r(0.35, -0.22) < 0.18 {
                    [255, 255, 238, 255]
                } else if x < 0.24 && (r(0., -0.04) - 0.37).abs() < 0.035 && y > 0. {
                    ink
                } else if r(0.35, -0.22) < 0.31
                    || (x / 0.75).powi(2) + ((y - 0.16) / 0.49).powi(2) < 1.
                {
                    [125, 230, 161, 255]
                } else if x.powi(4) + y.powi(4) < 0.99 {
                    ink
                } else {
                    [0; 4]
                };
                for j in 0..4 {
                    sum[j] += c[j];
                }
            }
            out.extend(sum.map(|v| (v / 16) as u8));
        }
    }
    out
}
