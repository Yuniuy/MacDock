//! 共享状态图形。只绘制到调用者提供的像素缓冲区，不持有窗口或读取设备。
use super::*;

pub(super) fn white(a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(255, 255, 255, a);
    p.anti_alias = true;
    p
}

pub(crate) static WINDOWS_LOGO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(super) const LOGO_WIDTH: f64 = 15.0;

fn windows_logo(pm: &mut Pixmap, left: f32, mid: f32, dpi: f32) {
    // Both logo variants receive the *left* content edge. Align all four
    // panes as one device-pixel grid, including the gap at fractional DPI.
    let gap = dpi.max(1.).round();
    let side = (7. * dpi).round();
    let half = side + gap * 0.5;
    let x = (left + LOGO_WIDTH as f32 * dpi * 0.5 - half).round();
    let y = (mid - half).round();
    let mut ink = tiny_skia::Paint::default();
    ink.set_color_rgba8(255, 255, 255, 250);
    for col in [x, x + side + gap] {
        for row in [y, y + side + gap] {
            if let Some(r) = tiny_skia::Rect::from_xywh(col, row, side, side) {
                pm.fill_rect(r, &ink, Transform::identity(), None);
            }
        }
    }
}

#[test]
fn windows_glyph_is_centered_in_the_highlight_slot() {
    let mut worst = 0_f32;
    for scale in [1., 1.25, 1.5, 1.75, 2., 2.25, 2.5, 3.] {
        for left in [3., 6.5, 12.] {
            let mut pm = Pixmap::new(256, 128).unwrap();
            let origin = (left + PAD_X) as f32 * scale;
            let mid = H as f32 * 0.5 * scale;
            windows_logo(&mut pm, origin, mid, scale);
            let (mut l, mut t, mut r, mut b) = (256, 128, 0, 0);
            for (n, p) in pm.pixels().iter().enumerate() {
                if p.alpha() == 0 {
                    continue;
                }
                let (x, y) = (n % 256, n / 256);
                l = l.min(x);
                t = t.min(y);
                r = r.max(x + 1);
                b = b.max(y + 1);
            }
            let center = (left + (2. * PAD_X + 15.) * 0.5) as f32 * scale;
            assert!(r > l && b > t && r - l == b - t);
            worst = worst.max(((l + r) as f32 * 0.5 - center).abs()).max(((t + b) as f32 * 0.5 - mid).abs());
        }
    }
    println!("24 logo placements, worst center error {worst:.3} px");
    assert!(worst <= 0.501);
}

#[test]
fn windows_logo_center_matches_highlight_at_fractional_dpi() {
    for d in [1., 1.25, 1.5, 1.75, 2., 2.25, 2.5, 3., 4.] {
        let mut pm = Pixmap::new(256, 140).unwrap();
        let start = SIDE + GAP;
        let mid = H as f32 * 0.5 * d;
        let cx = (start + (2. * PAD_X + LOGO_WIDTH) * 0.5) as f32 * d;
        windows_logo(&mut pm, (start + PAD_X) as f32 * d, mid, d);
        let (mut sx, mut sy, mut n) = (0., 0., 0.);
        for (i, px) in pm.data().chunks_exact(4).enumerate() {
            if px[3] != 0 {
                sx += (i % 256) as f32 + 0.5;
                sy += (i / 256) as f32 + 0.5;
                n += 1.;
            }
        }
        assert_eq!(n, 4. * (7. * d).round().powi(2));
        assert!((sx / n - cx).abs() <= 0.501 && (sy / n - mid).abs() <= 0.501, "DPI {d}");
    }
}

pub(super) fn draw_logo(pm: &mut Pixmap, x: f32, mid: f32, dpi: f32) {
    if WINDOWS_LOGO.load(std::sync::atomic::Ordering::Relaxed) {
        return windows_logo(pm, x, mid, dpi);
    }
    let mut p = PathBuilder::new();
    p.move_to(7.4, 4.8);
    p.cubic_to(9.5, 4.3, 11.6, 2.6, 14.3, 5.6);
    p.cubic_to(11.4, 7.3, 11.7, 11.1, 14.8, 12.3);
    p.cubic_to(14.2, 14.1, 12.5, 17.5, 10.7, 17.4);
    p.cubic_to(9.4, 17.4, 8.9, 16.6, 7.4, 16.6);
    p.cubic_to(6.1, 16.6, 5.1, 17.6, 4.1, 17.4);
    p.cubic_to(1.8, 17.1, -0.1, 12.4, 0.1, 9.0);
    p.cubic_to(0.2, 5.6, 2.5, 3.7, 4.6, 4.0);
    p.cubic_to(5.7, 4.1, 6.6, 4.7, 7.4, 4.8);
    p.close();
    p.move_to(7.3, 4.0);
    p.cubic_to(7.0, 2.2, 8.9, 0.1, 11.0, 0.0);
    p.cubic_to(11.1, 2.1, 9.4, 4.1, 7.3, 4.0);
    p.close();
    if let Some(path) = p.finish() {
        pm.fill_path(
            &path,
            &white(255),
            FillRule::Winding,
            Transform::from_scale(dpi, dpi).post_translate(x.round(), (mid - 9.1 * dpi).round()),
            None,
        );
    }
}

/// Two switch pills, knob left in the top one and right in the bottom one.
pub(crate) fn draw_cc(pm: &mut Pixmap, x: f32, mid: f32, dpi: f32) {
    let (w, h, gap) = (19.0 * dpi, 6.9 * dpi, 2.2 * dpi);
    let top = mid - (h * 2.0 + gap) / 2.0;
    for i in 0..2 {
        let y = top + i as f32 * (h + gap);
        if let Some(p) = gfx::rrect(x, y, w, h, h / 2.) {
            pm.fill_path(&p, &white(255), FillRule::Winding, Transform::identity(), None);
        }
        let cx = if i == 0 { x + h / 2. } else { x + w - h / 2. };
        if let Some(p) = PathBuilder::from_circle(cx, y + h / 2., 2.28 * dpi) {
            let mut hole = white(255);
            hole.blend_mode = tiny_skia::BlendMode::Clear;
            pm.fill_path(&p, &hole, FillRule::Winding, Transform::identity(), None);
        }
    }
}

/// A small bell: dome, flared body and clapper, centred on (x + 7.5, mid).
pub(crate) fn draw_bell(pm: &mut Pixmap, x: f32, mid: f32, dpi: f32) {
    let cx = x + 7.5 * dpi;
    let d = dpi;
    let mut p = PathBuilder::new();
    p.move_to(cx - 6. * d, mid + 4.5 * d);
    p.cubic_to(cx - 4.2 * d, mid + 3.6 * d, cx - 4.2 * d, mid + 2.4 * d, cx - 4.2 * d, mid - 0.5 * d);
    p.cubic_to(cx - 4.2 * d, mid - 3.6 * d, cx - 2.2 * d, mid - 5.6 * d, cx, mid - 5.6 * d);
    p.cubic_to(cx + 2.2 * d, mid - 5.6 * d, cx + 4.2 * d, mid - 3.6 * d, cx + 4.2 * d, mid - 0.5 * d);
    p.cubic_to(cx + 4.2 * d, mid + 2.4 * d, cx + 4.2 * d, mid + 3.6 * d, cx + 6. * d, mid + 4.5 * d);
    p.close();
    if let Some(path) = p.finish() {
        pm.fill_path(&path, &white(255), FillRule::Winding, Transform::identity(), None);
    }
    if let Some(clapper) = PathBuilder::from_circle(cx, mid + 6.3 * d, 1.55 * d) {
        pm.fill_path(&clapper, &white(255), FillRule::Winding, Transform::identity(), None);
    }
}

/// Wi-Fi as a dot and two arcs (macOS style); missing bars dimmed.
pub(crate) fn draw_wifi(pm: &mut tiny_skia::PixmapMut<'_>, x: f32, y: f32, w: f32, h: f32, bars: u8, off: bool) {
    let (cx, cy) = (x + w / 2.0, y + h * 0.95);
    let width = (h * 0.14).max(1.2);
    let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
    let s45 = std::f32::consts::FRAC_1_SQRT_2;
    for i in 1..=2u8 {
        let r = h * (0.08 + 0.40 * i as f32);
        // a quarter circle from -45° to +45° around straight up, as one cubic
        let (x0, y0, x1) = (cx - r * s45, cy - r * s45, cx + r * s45);
        let k = 0.5523 * r;
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.cubic_to(x0 + k * s45, y0 - k * s45, x1 - k * s45, y0 - k * s45, x1, y0);
        let lit = !off && bars > i;
        if let Some(p) = pb.finish() {
            pm.stroke_path(&p, &white(if lit { 255 } else { 0x4D }), &stroke, Transform::identity(), None);
        }
    }
    let dot = (h * 0.12).max(1.2);
    if let Some(c) = PathBuilder::from_circle(cx, cy - dot, dot) {
        pm.fill_path(
            &c,
            &white(if !off && bars >= 1 { 255 } else { 0x4D }),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

/// Room (DIPs) for the "!" after a network icon that has no internet.
pub(super) const NET_BANG: f64 = 5.0;

/// A small "!" centred on x, top at y, h tall: connected, but no internet.
pub(crate) fn draw_bang(pm: &mut Pixmap, x: f32, y: f32, h: f32) {
    let width = (h * 0.16).max(1.4);
    let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
    let mut pb = PathBuilder::new();
    pb.move_to(x, y + h * 0.12);
    pb.line_to(x, y + h * 0.58);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
    }
    if let Some(c) = PathBuilder::from_circle(x, y + h * 0.86, width * 0.62) {
        pm.fill_path(&c, &white(255), FillRule::Winding, Transform::identity(), None);
    }
}

/// Wi-Fi with nothing connected: the dimmed fan crossed out.
pub(crate) fn draw_wifi_slashed(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32) {
    draw_wifi(&mut pm.as_mut(), x, y, w, h, 0, true);
    let width = (h * 0.14).max(1.2);
    let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
    let (cx, s) = (x + w / 2.0, h * 0.5);
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s, y + h * 0.02);
    pb.line_to(cx + s, y + h * 1.0);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
    }
}

pub(super) fn draw_activity(pm: &mut Pixmap, x: f32, mid: f32, dpi: f32, pct: Option<f64>, live: bool) {
    // A fixed silhouette keeps the AI item legible when status colours change.
    let white_ink = white(255);
    let mut ink = white(255);
    if let Some(v) = pct.filter(|p| *p >= 70.) {
        let (r, g, b) = crate::fly_ai::level(v);
        ink.set_color_rgba8(b, g, r, 255);
    } else if live {
        ink.set_color_rgba8(210, 248, 135, 255);
    }
    for (dx, dy, r) in [(7.5, 1., 7.9), (15.6, -5.1, 3.7), (15.9, 5.3, 2.5)] {
        let (a, b, t) = (x + dx * dpi, mid + dy * dpi, r * dpi);
        let mut p = PathBuilder::new();
        p.move_to(a, b - t);
        for (u, v) in [(1., -1.), (1., 1.), (-1., 1.), (-1., -1.)] {
            let end = if u == v { (a, b + t * v) } else { (a + t * u, b) };
            p.quad_to(a + u * t * 0.19, b + v * t * 0.19, end.0, end.1);
        }
        p.close();
        if let Some(shape) = p.finish() {
            pm.fill_path(
                &shape,
                if dx < 10. { &white_ink } else { &ink },
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
}

pub(crate) fn draw_wired(pm: &mut Pixmap, x: f32, mid: f32, dpi: f32) {
    let mut p = PathBuilder::new();
    for (base, dir) in [(1., 1.), (16., -1.)] {
        let x = x + base * dpi;
        p.move_to(x + dir * 4. * dpi, mid - 4.5 * dpi);
        p.line_to(x, mid);
        p.line_to(x + dir * 4. * dpi, mid + 4.5 * dpi);
    }
    if let Some(path) = p.finish() {
        pm.stroke_path(
            &path,
            &white(255),
            &Stroke {
                width: 1.9 * dpi,
                line_cap: LineCap::Round,
                line_join: tiny_skia::LineJoin::Round,
                ..Default::default()
            },
            Transform::identity(),
            None,
        );
    }
    if let Some(dot) = PathBuilder::from_circle(x + 8.5 * dpi, mid, 1.6 * dpi) {
        pm.fill_path(&dot, &white(255), FillRule::Winding, Transform::identity(), None);
    }
}

/// macOS battery: outline, fill by charge, terminal nub, bolt while plugged in.
pub(crate) fn draw_battery(
    pm: &mut tiny_skia::PixmapMut<'_>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pct: u8,
    plugged: bool,
    charging: bool,
) {
    let nub_w = (w * 0.07).max(1.5);
    let body_w = w - nub_w - w * 0.03;
    let stroke = (h * 0.10).max(1.0);
    let r = h * 0.3;
    if let Some(p) = gfx::rrect(x + stroke / 2.0, y + stroke / 2.0, body_w - stroke, h - stroke, r) {
        pm.stroke_path(&p, &white(0x8C), &Stroke { width: stroke, ..Default::default() }, Transform::identity(), None);
    }
    let nub_h = h * 0.36;
    if let Some(p) = gfx::rrect(x + w - nub_w, y + (h - nub_h) / 2.0, nub_w, nub_h, nub_w / 2.0) {
        pm.fill_path(&p, &white(0x8C), FillRule::Winding, Transform::identity(), None);
    }
    let inset = stroke + (h * 0.075).max(0.85);
    let (iw, ih) = (body_w - 2.0 * inset, h - 2.0 * inset);
    let fill_w = (iw * pct as f32 / 100.0).max(if pct > 0 { ih * 0.5 } else { 0.0 });
    let (cr, cg, cb) = if charging {
        (0x34, 0xC7, 0x59)
    } else if pct <= 10 && !plugged {
        (0xFF, 0x45, 0x3A)
    } else if pct <= 20 && !plugged {
        (0xFF, 0x9F, 0x0A)
    } else {
        (255, 255, 255)
    };
    let ir = (r - inset + stroke / 2.0).max(0.5);
    if fill_w > 0.0 {
        if let Some(p) = gfx::rrect(x + inset, y + inset, fill_w, ih, ir) {
            let mut paint = Paint::default();
            paint.set_color_rgba8(cb, cg, cr, 255);
            paint.anti_alias = true;
            pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
    if plugged {
        let (bh, bw) = (h * 0.86, h * 0.86 * 0.56);
        let (cx, cy) = (x + stroke / 2.0 + (body_w - stroke) / 2.0, y + h / 2.0);
        let mut pb = PathBuilder::new();
        pb.move_to(cx + bw * 0.12, cy - bh / 2.0);
        pb.line_to(cx - bw * 0.50, cy + bh * 0.08);
        pb.line_to(cx - bw * 0.02, cy + bh * 0.08);
        pb.line_to(cx - bw * 0.12, cy + bh / 2.0);
        pb.line_to(cx + bw * 0.50, cy - bh * 0.08);
        pb.line_to(cx + bw * 0.02, cy - bh * 0.08);
        pb.close();
        if let Some(p) = pb.finish() {
            let mut rim = Paint::default();
            rim.set_color_rgba8(0, 0, 0, 0xCC);
            rim.anti_alias = true;
            let s = Stroke { width: (h * 0.14).max(1.2), line_join: tiny_skia::LineJoin::Round, ..Default::default() };
            pm.stroke_path(&p, &rim, &s, Transform::identity(), None);
            pm.fill_path(&p, &white(255), FillRule::Winding, Transform::identity(), None);
        }
    }
}

#[cfg(test)]
mod net_icon_tests {
    use super::*;

    /// The network icon states side by side on a dark strip, to target/net_icons.png
    /// (cargo test net_icons_snapshot -- --ignored).
    #[test]
    #[ignore]
    fn net_icons_snapshot() {
        let s = 4.0f32; // big, to judge the shapes
        let (w, h) = ((5.0 * 30.0 * s) as u32, (24.0 * s) as u32);
        let mut pm = Pixmap::new(w, h).unwrap();
        pm.fill(Color::from_rgba8(40, 44, 52, 255));
        let (y, ih) = (6.0 * s, 12.5 * s);
        draw_wifi(&mut pm.as_mut(), 6.0 * s, y, 17.0 * s, ih, 3, false);
        draw_wifi(&mut pm.as_mut(), 36.0 * s, y, 17.0 * s, ih, 0, true);
        draw_bang(&mut pm, (36.0 + 17.0 + NET_BANG as f32 * 0.55) * s, y, ih);
        draw_wifi_slashed(&mut pm, 66.0 * s, y, 17.0 * s, ih);
        draw_wifi(&mut pm.as_mut(), 96.0 * s, y, 17.0 * s, ih, 1, false);
        let _ = unsafe {
            windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED)
        };
        let path = format!(r"{}/target/net_icons.png", env!("CARGO_MANIFEST_DIR"));
        assert!(crate::gfx::save_png(&path, w, h, pm.data()));
    }
}
