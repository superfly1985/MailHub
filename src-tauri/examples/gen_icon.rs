//! 生成应用图标源图：圆角方块 + 白色信封 + 未读红点。画好后用
//! `pnpm tauri icon src-tauri/app-icon.png` 切出各个尺寸。
//!
//! ```text
//! cargo run -p mailhub-app --example gen_icon
//! ```
//! 图形用带符号距离场画，每个像素按距离算覆盖率，边缘是抗锯齿的。

use image::{Rgba, RgbaImage};

const SIZE: u32 = 1024;

fn main() {
    let mut img = RgbaImage::new(SIZE, SIZE);
    let s = SIZE as f32;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            img.put_pixel(x, y, paint(px / s, py / s));
        }
    }
    let out = concat!(env!("CARGO_MANIFEST_DIR"), "/app-icon.png");
    img.save(out).expect("写入 app-icon.png");
    println!("已生成 {out}");
}

/// 所有坐标都是相对边长 1 的比例；`aa` 是一个像素对应的长度
fn paint(x: f32, y: f32) -> Rgba<u8> {
    let aa = 1.0 / SIZE as f32;
    // 1. 底：蓝到靛蓝的竖向渐变
    let t = y.clamp(0.0, 1.0);
    let base = mix([0x3D, 0x7B, 0xFF], [0x1B, 0x49, 0xC8], t);
    let mut color = base;
    let mut alpha = coverage(round_rect(x, y, 0.5, 0.5, 0.5, 0.5, 0.225), aa);

    // 2. 信封
    over(&mut color, &mut alpha, [1.0; 3], coverage(round_rect(x, y, 0.5, 0.5, 0.28, 0.19, 0.055), aa));
    // 3. 封盖：两条圆头线段，从上沿两个角收到中间偏下
    let flap = segment(x, y, 0.245, 0.345, 0.5, 0.545)
        .min(segment(x, y, 0.5, 0.545, 0.755, 0.345))
        - 0.024;
    over(&mut color, &mut alpha, [0x27, 0x59, 0xD6].map(|c| c as f32 / 255.0), coverage(flap, aa));
    // 4. 右上角的未读红点，外面一圈白边
    over(&mut color, &mut alpha, [1.0; 3], coverage(circle(x, y, 0.755, 0.255, 0.092), aa));
    over(&mut color, &mut alpha, [0xFF, 0x5A, 0x5F].map(|c| c as f32 / 255.0), coverage(circle(x, y, 0.755, 0.255, 0.062), aa));

    let [r, g, b] = color.map(|c| (c * 255.0 + 0.5) as u8);
    Rgba([r, g, b, (alpha * 255.0 + 0.5) as u8])
}

/// 距离场 → 覆盖率：内部为 1，边缘一个像素宽内过渡
fn coverage(d: f32, aa: f32) -> f32 {
    (0.5 - d / aa).clamp(0.0, 1.0)
}

fn round_rect(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - hw + r;
    let qy = (y - cy).abs() - hh + r;
    qx.max(qy).min(0.0) + (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() - r
}

fn circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r
}

/// 点到线段的距离
fn segment(x: f32, y: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (px, py) = (x - ax, y - ay);
    let (dx, dy) = (bx - ax, by - ay);
    let t = ((px * dx + py * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((px - dx * t).powi(2) + (py - dy * t).powi(2)).sqrt()
}

/// 把一层颜色按覆盖率叠到当前像素上（非预乘的 straight alpha 输出）
fn over(dst: &mut [f32; 3], dst_a: &mut f32, src: [f32; 3], src_a: f32) {
    let out_a = src_a + *dst_a * (1.0 - src_a);
    for i in 0..3 {
        let c = src[i] * src_a + dst[i] * *dst_a * (1.0 - src_a);
        dst[i] = if out_a > 0.0 { c / out_a } else { 0.0 };
    }
    *dst_a = out_a;
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t) / 255.0)
}
