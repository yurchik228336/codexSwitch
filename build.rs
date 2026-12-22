use std::{env, fs, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let mut image = vec![0u8, 0, 1, 0, 1, 0, 64, 64, 0, 0, 1, 0, 32, 0];
    for n in [
        40u32 + 64 * 64 * 4 + 64 * 8,
        22,
        40,
        64,
        128,
        2097153,
        0,
        0,
        0,
        0,
        0,
        0,
    ] {
        image.extend(n.to_le_bytes())
    }
    for y in (0..64).rev() {
        for x in 0..64 {
            let mut rgb = [0u32; 3];
            let mut alpha = 0;
            for i in 0..16 {
                let u = x as f32 + (i % 4) as f32 / 4.;
                let v = y as f32 + (i / 4) as f32 / 4.;
                if ((u - 32.).abs() - 17.)
                    .max(0.)
                    .hypot(((v - 32.).abs() - 17.).max(0.))
                    > 15.
                {
                    continue;
                }
                let arrow = |x: f32, y: f32| {
                    let p = ((x - 37.) + (y - 13.)).clamp(0., 18.) * 0.5;
                    (x - x.clamp(15., 46.)).hypot(y - 22.) < 3.
                        || (x - 37. - p).hypot(y - 13. - p) < 3.
                };
                let c = if arrow(u, v) || arrow(64. - u, 64. - v) {
                    [26, 34, 11]
                } else {
                    [172 + v as u32 / 3, 245 - v as u32 / 2, 115 - v as u32 / 2]
                };
                for j in 0..3 {
                    rgb[j] += c[j]
                }
                alpha += 1;
            }
            for c in rgb {
                image.push((c / alpha.max(1)) as u8)
            }
            image.push((alpha * 255 / 16) as u8);
        }
    }
    image.extend([0u8; 64 * 8]);
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("switch.ico");
    fs::write(&path, image).unwrap();
    winresource::WindowsResource::new()
        .set_icon(path.to_str().unwrap())
        .set("ProductName", "Codex Switch")
        .compile()
        .unwrap();
}
