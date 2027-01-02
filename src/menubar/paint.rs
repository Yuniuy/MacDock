//! 菜单栏按钮布局、光泽胶囊动画、文字度量与整条绘制逻辑。

use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};
use windows::Win32::UI::WindowsAndMessaging::KillTimer;

use super::app_menu::bar_caption;
use super::glyphs::{
    draw_activity, draw_bang, draw_battery, draw_bell, draw_cc, draw_logo, draw_wifi, draw_wifi_slashed, draw_wired,
    white, LOGO_WIDTH, NET_BANG,
};
use super::{BarLight, Item, MenuBar, Net, Slot, FONT_PX, GAP, GLYPH_PX, H, PAD_X, SIDE, TIMER_LIGHT};
use crate::gfx::{self, Font, Surface};

impl MenuBar {
    pub(super) fn display_app_name(&self) -> &str {
        match (self.app_name.as_str(), crate::i18n::lang()) {
            ("File Explorer", crate::i18n::Lang::ZhCn) => "访达",
            ("File Explorer", _) => crate::i18n::t("File Explorer"),
            _ => &self.app_name,
        }
    }

    pub(super) fn font(&self, weight: i32) -> Font {
        Font { face: gfx::ui_face(), px: (FONT_PX * self.dpi).round() as i32, weight }
    }

    pub(super) fn glyph_font(&self, px: f64) -> Font {
        Font { face: gfx::ICONS, px: (px * self.dpi).round() as i32, weight: 400 }
    }

    pub(super) fn text_w(&self, s: &str, f: Font) -> f64 {
        gfx::smooth_text_width(s, f) / self.dpi
    }

    pub(super) fn battery_text(&self) -> String {
        match self.battery {
            // macOS hides the number by default; we still show it when the battery runs low
            Some((pct, ac, _)) if self.battery_pct || (pct <= 20 && !ac) => format!("{pct}%"),
            _ => String::new(),
        }
    }

    /// Content width (DIPs) of each item.
    pub(super) fn content_w(&self, it: Item) -> f64 {
        match it {
            Item::Logo => LOGO_WIDTH,
            Item::App => self.text_w(self.display_app_name(), self.font(600)),
            Item::Menu(m) => self.text_w(bar_caption(m), self.font(500)),
            Item::Chevron => 18.,
            Item::Ai => 19.,
            Item::Battery => {
                let t = self.battery_text();
                if t.is_empty() {
                    26.0
                } else {
                    self.text_w(&t, self.font(400)) + 6.0 + 26.0
                }
            }
            Item::Net => {
                if matches!(self.net, Net::WifiLimited | Net::WiredLimited) {
                    17.0 + NET_BANG
                } else {
                    17.0
                }
            }
            Item::Search => self.text_w("\u{E721}", self.glyph_font(GLYPH_PX)),
            Item::Apps => 16.,
            Item::Cc => 19.0,
            Item::Notices => 15.,
            Item::Clock => self.text_w(&self.clock, self.font(500)),
        }
    }

    pub(super) fn layout(&mut self) {
        let mut slots = Vec::new();
        let mut x = SIDE;
        for it in [Item::Logo, Item::App, Item::Menu("File"), Item::Menu("Edit"), Item::Menu("View")]
            .into_iter()
            .chain(self.profile.titles().iter().copied().map(Item::Menu))
            .chain([Item::Menu("Window"), Item::Menu("Help")])
        {
            let w = self.content_w(it) + PAD_X * 2.0;
            slots.push(Slot { item: it, x: x + GAP, w });
            x += w + GAP * 2.0;
        }
        let mut right = vec![];
        if self.tray {
            right.push(Item::Chevron);
        }
        if self.ai {
            right.push(Item::Ai);
        }
        if self.battery.is_some() {
            right.push(Item::Battery);
        }
        right.extend([Item::Net, Item::Apps, Item::Search, Item::Cc, Item::Clock, Item::Notices]);
        let mut x = self.screen_w - SIDE;
        for it in right.into_iter().rev() {
            let w = self.content_w(it) + PAD_X * 2.0;
            let gap = if matches!(it, Item::Clock | Item::Battery) { 2.5 } else { 0.5 };
            x -= w + gap;
            slots.push(Slot { item: it, x, w });
            x -= gap;
        }
        // Right-hand status controls take priority over trailing menus on narrow displays.
        slots.retain(|s| !matches!(s.item, Item::Menu(_) | Item::App) || s.x + s.w + GAP <= x);
        self.slots = slots;
    }

    pub(super) fn light_slot(&self, i: Option<usize>) -> Option<(f32, f32)> {
        if self.open.is_some() || self.hidden {
            return None;
        }
        let s = self.slots.get(i?)?;
        Some((s.x as f32, s.w as f32))
    }

    pub(super) fn end_light(&mut self) {
        if self.light.ticking {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_LIGHT);
            }
        }
        self.light = BarLight::default();
    }

    // A short-lived strip cache avoids relayout, font rasterization and shadow blur per move.
    fn dark_strip(&self) -> bool {
        self.over_app && !self.auto_hide
    }

    fn dark_ink(&self) -> bool {
        !self.dark_strip() && if self.solid_mix >= 0.5 { !self.solid_dark } else { self.dark_text }
    }

    pub(super) fn paint_light(&mut self) {
        let Some((x, w)) = self.light_slot(self.hover).filter(|_| !self.hidden && self.open.is_none()) else {
            self.end_light();
            return;
        };
        let dark = self.dark_ink();
        let Some((sf, bg)) = self.surface.as_mut().zip(self.light.base.as_ref()) else {
            self.end_light();
            self.dirty = true;
            return;
        };
        let (a, b) = self.light.capsule.unwrap_or((x, w));
        let snap =
            self.reduce_motion || (x - a).abs() > 150. || !self.light.ticking || (x - a).abs() + (w - b).abs() < 0.42;
        let (u, v) = if snap { (x, w) } else { (a + (x - a) * 0.47, b + (w - b) * 0.47) };
        self.light.capsule = Some((u, v));
        if snap && self.light.ticking {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_LIGHT);
            }
            self.light.ticking = false;
        }
        sf.bytes().copy_from_slice(bg.data());
        let d = self.dpi as f32;
        let tf = Transform::from_scale(d, d);
        let cut = if self.light.down { 2. } else { 0. };
        let rect = (u + cut, 2. + cut * 0.5, v - cut * 2., H as f32 - 4. - cut);
        let mut pm = sf.pixmap();
        if let Some(path) = gfx::rrect(rect.0, rect.1, rect.2, rect.3, 13.) {
            let mut ink = Paint { anti_alias: true, ..Default::default() };
            ink.set_color(if dark { Color::from_rgba8(28, 17, 10, 31) } else { Color::from_rgba8(255, 255, 255, 34) });
            pm.fill_path(&path, &ink, FillRule::Winding, tf, None);
            gfx::glass_light(
                &mut pm,
                tf,
                rect,
                13.,
                self.light.pointer,
                58.,
                (220, 237, 255, if self.light.down { 82 } else { 44 }),
                168,
            );
        }
        sf.present(self.hwnd, 0, 0);
    }

    pub fn render(&mut self) {
        if !self.dirty || self.hidden {
            return;
        }
        self.dirty = false;
        self.layout();
        let (w, h) = (self.px(self.screen_w).max(1) as u32, self.px(H).max(1) as u32);
        if self.surface.as_ref().is_none_or(|s| s.w != w || s.h != h) {
            self.surface = Surface::new(w, h);
        }
        let dpi = self.dpi as f32;
        let text_dark = self.dark_ink();
        let mut pm = Pixmap::new(w, h).unwrap();
        // macOS 26: no bar at all, the content sits on the wallpaper. The bar's own pixels stay at alpha 1 so
        // the whole strip still takes clicks; hover / open highlights go on that layer, under the content.
        if self.dark_strip() {
            // 只有用户要求在真正的非独占全屏上常驻时才使用深色对比底。
            pm.fill(Color::from_rgba8(0x1E, 0x1C, 0x1C, 0xEB));
        } else {
            let veil = 50u8.saturating_sub(gfx::material()[0]);
            let tone = if self.dark_text { 255 } else { 0 };
            if self.overlaps {
                // 触边覆盖标题时用已有壁纸样本挡住底下的文字，不抓取应用画面。
                let fallback = if self.dark_text { 230 } else { 68 };
                pm.fill(Color::from_rgba8(fallback, fallback, fallback, 255));
                if let Some(strip) = self.frost.as_ref() {
                    let transform =
                        Transform::from_scale(w as f32 / strip.width() as f32, h as f32 / strip.height() as f32);
                    let paint = PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
                    pm.draw_pixmap(0, 0, strip.as_ref(), &paint, transform, None);
                }
            } else {
                pm.fill(Color::from_rgba8(tone, tone, tone, 1 + veil * 2));
            }
            if self.solid_mix > 0.0 {
                // a maximized window under the bar: a solid bar fades in over it, dark or light by the system theme
                let v = if self.solid_dark { 30 } else { 246 };
                // 叠加在不透明底层上，淡入淡出期间也不能漏出应用标题。
                let mut paint = Paint::default();
                paint.set_color_rgba8(v, v, v, (self.solid_mix * 255.0).round().max(1.0) as u8);
                if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, w as f32, h as f32) {
                    pm.fill_rect(rect, &paint, Transform::identity(), None);
                }
            }
        }
        let mut content = Pixmap::new(w, h).unwrap();
        for (i, s) in self.slots.iter().enumerate() {
            let lit = if self.open == Some(i) { 0x52 } else { 0 };
            if lit > 0 {
                if let Some(p) =
                    gfx::rrect(s.x as f32 * dpi, 2.0 * dpi, s.w as f32 * dpi, (H as f32 - 4.0) * dpi, 13.0 * dpi)
                {
                    let mut paint = Paint::default();
                    if text_dark {
                        paint.set_color_rgba8(0, 0, 0, lit / 2);
                    } else {
                        paint.set_color_rgba8(255, 255, 255, lit);
                    }
                    paint.anti_alias = true;
                    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
            let cx = (s.x + PAD_X) as f32 * dpi; // content left
            let mid = H as f32 / 2.0 * dpi;
            match s.item {
                Item::Logo => {
                    draw_logo(&mut content, cx, mid, dpi);
                }
                Item::App => self.draw_text(&mut content, self.display_app_name(), self.font(600), cx, mid),
                Item::Menu(m) => self.draw_text(&mut content, bar_caption(m), self.font(500), cx, mid),
                Item::Chevron => {
                    if let Some(path) = gfx::rrect(cx + 0.8 * dpi, mid - 5.2 * dpi, 16.4 * dpi, 10.4 * dpi, 5.2 * dpi) {
                        content.stroke_path(
                            &path,
                            &white(245),
                            &Stroke { width: 1.45 * dpi, ..Default::default() },
                            Transform::identity(),
                            None,
                        );
                    }
                    for dx in [5.2, 9., 12.8] {
                        if let Some(dot) = PathBuilder::from_circle(cx + dx * dpi, mid, 1.05 * dpi) {
                            content.fill_path(&dot, &white(255), FillRule::Winding, Transform::identity(), None);
                        }
                    }
                }
                Item::Ai => draw_activity(&mut content, cx, mid, dpi, self.ai_pct, self.ai_active),
                Item::Battery => {
                    let t = self.battery_text();
                    self.draw_text(&mut content, &t, self.font(400), cx, mid);
                    let gx = cx + if t.is_empty() { 0. } else { (self.text_w(&t, self.font(400)) as f32 + 6.) * dpi };
                    if let Some((pct, ac, charging)) = self.battery {
                        draw_battery(
                            &mut content.as_mut(),
                            gx,
                            mid - 6.25 * dpi,
                            26.0 * dpi,
                            12.5 * dpi,
                            pct,
                            ac,
                            charging,
                        );
                    }
                }
                Item::Net => match self.net {
                    Net::Wired => draw_wired(&mut content, cx, mid, dpi),
                    Net::Wifi(b) => {
                        draw_wifi(&mut content.as_mut(), cx, mid - 6.25 * dpi, 17.0 * dpi, 12.5 * dpi, b, false)
                    }
                    Net::WifiLimited => {
                        draw_wifi(&mut content.as_mut(), cx, mid - 6.25 * dpi, 17.0 * dpi, 12.5 * dpi, 0, true);
                        draw_bang(
                            &mut content,
                            cx + (17.0 + NET_BANG as f32 * 0.55) * dpi,
                            mid - 6.25 * dpi,
                            12.5 * dpi,
                        );
                    }
                    Net::WiredLimited => {
                        draw_wired(&mut content, cx, mid, dpi);
                        draw_bang(
                            &mut content,
                            cx + (17.0 + NET_BANG as f32 * 0.55) * dpi,
                            mid - 6.25 * dpi,
                            12.5 * dpi,
                        );
                    }
                    Net::Off => draw_wifi_slashed(&mut content, cx, mid - 6.25 * dpi, 17.0 * dpi, 12.5 * dpi),
                },
                Item::Search => {
                    let stroke = Stroke { width: 1.65 * dpi, line_cap: LineCap::Round, ..Default::default() };
                    if let Some(p) = PathBuilder::from_circle(cx + 6. * dpi, mid - 1.2 * dpi, 4.95 * dpi) {
                        content.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
                    }
                    let mut handle = PathBuilder::new();
                    handle.move_to(cx + 9.7 * dpi, mid + 2.5 * dpi);
                    handle.line_to(cx + 13.4 * dpi, mid + 6.2 * dpi);
                    if let Some(p) = handle.finish() {
                        content.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
                    }
                }
                Item::Apps => {
                    for i in 0..9 {
                        if let Some(p) = gfx::rrect(
                            cx + (0.5 + (i % 3) as f32 * 5.5) * dpi,
                            mid + ((i / 3) as f32 * 5.5 - 7.5) * dpi,
                            4. * dpi,
                            4. * dpi,
                            1.3 * dpi,
                        ) {
                            content.fill_path(&p, &white(255), FillRule::Winding, Transform::identity(), None);
                        }
                    }
                }
                Item::Cc => draw_cc(&mut content, cx, mid, dpi),
                Item::Notices => draw_bell(&mut content, cx, mid, dpi),
                Item::Clock => self.draw_text(&mut content, &self.clock, self.font(500), cx, mid),
            }
        }
        if text_dark {
            // bright wallpaper: the white glyphs turn black (coloured ones, like a charging battery, stay)
            for px in content.pixels_mut() {
                let (r, g, b) = (px.red(), px.green(), px.blue());
                if r.max(g).max(b) - r.min(g).min(b) < 24 {
                    *px = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 0, px.alpha()).unwrap();
                }
            }
        } else {
            // dark wallpaper: white content with a soft shadow, like macOS
            let mut shadow = content.clone();
            for px in shadow.pixels_mut() {
                *px =
                    tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 0, (px.alpha() as u16 * 110 / 255) as u8).unwrap();
            }
            gfx::blur(&mut shadow, 2.0 * dpi);
            pm.draw_pixmap(
                0,
                (0.5 * dpi).round() as i32,
                shadow.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        pm.draw_pixmap(0, 0, content.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        if self.open.is_none() && self.light_slot(self.hover).is_some() && self.surface.is_some() {
            self.light.base = Some(pm);
            self.paint_light();
            return;
        }
        if let Some(sf) = self.surface.as_mut() {
            // replace, not blend: the surface still holds the last frame
            let copy = PixmapPaint { blend_mode: tiny_skia::BlendMode::Source, ..Default::default() };
            sf.pixmap().draw_pixmap(0, 0, pm.as_ref(), &copy, Transform::identity(), None);
            sf.present(self.hwnd, 0, 0);
        }
    }

    /// Look at the wallpaper's top strip: bright means black content, as macOS does.
    pub(super) fn load_frost(&mut self) {
        let fw = 128u32;
        let fh = (fw as f64 * self.screen_h / self.screen_w).round().max(1.0) as u32;
        self.frost = None;
        if let Some(fr) = gfx::wallpaper(fw, fh) {
            let rows = ((fh as f64 * H / self.screen_h).ceil() as u32 + 1).min(fh);
            let d = fr.data();
            let n = (rows * fw) as usize;
            let sum: f64 = (0..n)
                .map(|p| p * 4)
                .map(|i| 0.0722 * d[i] as f64 + 0.7152 * d[i + 1] as f64 + 0.2126 * d[i + 2] as f64)
                .sum();
            self.dark_text = n > 0 && sum / n as f64 / 255.0 > 0.62;
            self.frost = tiny_skia::IntRect::from_xywh(0, 0, fw, rows).and_then(|rect| fr.clone_rect(rect));
        }
        self.dirty = true;
    }

    pub(super) fn draw_text(&self, pm: &mut Pixmap, s: &str, f: Font, x: f32, mid: f32) {
        if let Some(t) = gfx::smooth_text(s, f) {
            let y = (mid - t.height() as f32 / 2.0).round() as i32;
            pm.draw_pixmap(x.round() as i32, y, t.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }
}
