//! Independent desktop widgets. Each tile owns one layered window and a small cached surface.
//! Shared UI thread, timer, wallpaper and data workers. Grid packing seeds undragged tiles.
//! The tiles are glass over the wallpaper in one of four styles (built once, rebuilt when the wallpaper, the
//! display or the layout changes); only the contents redraw, every 5 s and only when something shown changed,
//! or at once when a worker (widget_data.rs) brings news. Nothing is read for a kind that is not on the desktop,
//! and nothing at all while a game is fullscreen.
//! Left-click opens the matching app (or ticks a task, or works the media buttons), left-drag moves the
//! selected card. Right-click to snap, resize, remove, or open the editor.

use std::cell::RefCell;
use std::f32::consts::PI;
use std::sync::Arc;

use tiny_skia::{BlendMode, Color, FillRule, FilterQuality, GradientStop, LineCap, LinearGradient, Paint, PathBuilder, Pattern, Pixmap, PixmapPaint, Point, RadialGradient, SpreadMode, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM, LRESULT, POINT, RECT, SYSTEMTIME, WPARAM};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};
use crate::i18n::t as tr;
use crate::menu::Entry;
use crate::widget_cfg::{Size, WidgetCfg};
use crate::widget_data::{self, Media, Weather, WM_WIDGET_DATA};

const TILE: f32 = 164.0; // DIPs at scale 1
const GAP: f32 = 14.0;
const RADIUS: f32 = 29.0;
const MARGIN: f32 = 22.0; // shadow room
const TIMER_TICK: usize = 1;
const TIMER_LAYOUT: usize = 3;
const TIMER_SKY: usize = 4;

// A work-area broadcast can arrive even when every monitor is unchanged.
// Rebuilding all refractive layers on the UI thread costs several frames.
type Geometry = Vec<(crate::display::Display, RECT)>;
thread_local! {
    static LAST_GEOMETRY: RefCell<Geometry> = const { RefCell::new(Vec::new()) };
    static WINDOW_MOTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn window_motion(active: bool) { WINDOW_MOTION.with(|v| v.set(active)); }

fn geometry() -> Geometry {
    let mut screens: Geometry = std::iter::once(crate::display::Display::primary())
        .chain(crate::display::secondary())
        .map(|d| {
            let p = POINT { x:d.rect.left, y:d.rect.top };
            (d, crate::display::work_at(p).0)
        }).collect();
    screens.sort_by_key(|(d,_)| (d.rect.left,d.rect.top,d.id.0 as usize));
    screens
}

fn layout_changed() -> bool {
    let current = geometry();
    LAST_GEOMETRY.with(|prev| *prev.borrow() != current)
}
const TIMER_TRANSITION: usize = 5;
pub fn check_weather_animation() {
    each(|w| w.check_sky());
}

// One short burst per wallpaper change. Explorer may still be crossfading
// during the first sample. No periodic timer on a stationary desktop.
const TIMER_WALLPAPER: usize = 2;
const WALL_DELAYS: [u32;3] = [140, 760, 1900];

pub fn work_area_settled() {
    if STARTED.with(|s|s.get()) {
        let mut moving = false;
        each(|w| moving |= w.dragging);
        if moving { return; }
        if layout_changed() { reload(); }
        else { refresh_cards(); }
    }
}

fn refresh_wallpaper() {
    gfx::forget_desktop();
    gfx::wallpaper_probe(refresh_cards);
}

fn refresh_cards() {
    each(|w| {
        if w.paused || w.dragging {
            // Resume/drop will rebuild at the final position.
            w.glass=None;
            w.shown.clear();
        } else if w.update_glass(true) {
            w.shown.clear();
            w.render();
        }
    });
}

const TICK_MS: u32 = 5000;

type Rgb = (u8, u8, u8);
const WHITE: Rgb = (255, 255, 255);
const RED: Rgb = (0xFF, 0x45, 0x3A);
const GREEN: Rgb = (0x30, 0xD1, 0x58);
const YELLOW: Rgb = (0xFF, 0xD6, 0x0A);
const BLUE: Rgb = (0x0A, 0x84, 0xFF);
const PURPLE: Rgb = (0xBF, 0x5A, 0xF2);
const ORANGE: Rgb = (0xFF, 0x9F, 0x0A);

const DAYS: [&str; 7] = ["SUNDAY", "MONDAY", "TUESDAY", "WEDNESDAY", "THURSDAY", "FRIDAY", "SATURDAY"];
const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];

thread_local! {
    static STATE: RefCell<Vec<Widgets>> = const { RefCell::new(Vec::new()) };
    static STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PAUSE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// show desktop is on: the desktop window sits in the topmost band, so we must too to stay visible
    static RAISED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn with<R>(h: HWND, f: impl FnOnce(&mut Widgets) -> R) -> Option<R> {
    STATE.with(|st| st.try_borrow_mut().ok()?.iter_mut().find(|w| w.hwnd == h).map(f))
}

fn each(f: impl FnMut(&mut Widgets)) {
    STATE.with(|st| {
        if let Ok(mut list) = st.try_borrow_mut() { list.iter_mut().for_each(f); }
    });
}

/// Follow the desktop up while show desktop is on, back to the bottom when it ends.
pub fn set_raised(on: bool) {
    if RAISED.with(|r| r.replace(on)) == on {
        return;
    }
    each(|w| unsafe {
        let after = if on { HWND_TOPMOST } else { HWND_BOTTOM };
        let _ = SetWindowPos(w.hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    });
}

/// Read the layout again from config.json (Edit Widgets changed it) and redraw.
pub fn preserve_positions(cfg: &mut WidgetCfg) {
    each(|w| {
        if let Some(t) = cfg.tiles.get_mut(w.index) {
            if t.origin.is_none() && w.cfg.tiles.first().is_some_and(|current| current.kind == t.kind) {
                t.origin = Some(w.pos);
            }
        }
    });
}

// A layered card also lets the sharp desktop show through. Keep enough of
// the filtered image, especially on dark wallpapers. Leave Clear unchanged.
pub(crate) const FROST_RADIUS: f32 = 26.;
fn glass_opacity(luma: u32, frost: bool) -> u32 {
    let (floor, ceiling) = if frost { (203, 249) } else { (112, 204) };
    floor + (luma.saturating_sub(46) * 2).min(ceiling - floor)
}

#[test]
fn frosted_filters_more_detail_without_dimming_the_card() {
    for luma in 0u32..=255 {
        let clear = 112 + (luma.saturating_sub(46) * 2).min(92);
        assert_eq!(glass_opacity(luma, false), clear);
        assert!(glass_opacity(luma, true) > clear && glass_opacity(luma, true) < 255);
    }
    let contrast = |radius| {
        let mut tile = Pixmap::new(360, 144).unwrap();
        for (i, p) in tile.data_mut().chunks_exact_mut(4).enumerate() {
            let v = if (i % 360) / 24 % 2 == 0 { 42 } else { 221 };
            p.copy_from_slice(&[v, v, v, 255]);
        }
        gfx::blur(&mut tile, radius);
        let scan = &tile.data()[4 * (72 * 360 + 60)..4 * (72 * 360 + 300)];
        let pixels = scan.chunks_exact(4).map(|p| p[0]);
        let mean = pixels.clone().map(u32::from).sum::<u32>() / 240;
        assert!((116..=139).contains(&mean), "mean {mean}");
        pixels.clone().max().unwrap() - pixels.min().unwrap()
    };
    let before = contrast(8.);
    let after = contrast(FROST_RADIUS);
    assert!(after < before, "contrast {before} -> {after}");
}

pub fn reload() {
    if !STARTED.with(|s| s.get()) { return; }
    let cfg = WidgetCfg::load();
    let groups = cfg.groups();
    let mut visible = cfg.clone();
    visible.tiles = groups.iter().map(|g| cfg.tiles[g[0]].clone()).collect();
    let paused = PAUSE.with(|p| p.get());
    let _ = widget_data::media(cfg.tiles.iter().any(|t| t.kind == "now_playing"));
    STATE.with(|st| {
        let Ok(mut list) = st.try_borrow_mut() else { return };
        unsafe {
            while list.len() > groups.len() {
                if let Some(w) = list.pop() { let _ = DestroyWindow(w.hwnd); }
            }
            let mut occupied = Vec::with_capacity(groups.len());
            for (i, group) in groups.iter().enumerate() {
                if i == list.len() {
                    let Some(w) = make_window(i, paused) else { break };
                    list.push(w);
                }
                let w = &mut list[i];
                if i == 0 {
                    widget_data::set_notify(w.hwnd);
                    if !paused { SetTimer(w.hwnd, TIMER_TICK, TICK_MS, None); }
                }
                let selected = group.iter().position(|&j| j == w.index &&
                    w.cfg.tiles.first().is_some_and(|t| t.kind == cfg.tiles[j].kind)).unwrap_or(0);
                w.index = i;
                w.configure(&visible, &occupied);
                occupied.push(w.card());
                w.deck = group.iter().map(|&j| (j,cfg.tiles[j].clone())).collect();
                w.select_card(selected);
                w.last_priority=None;
                w.rotate_at=std::time::Instant::now()+std::time::Duration::from_secs(90);
                w.render();
                let _ = ShowWindow(w.hwnd, SW_SHOWNOACTIVATE);
            }
            if list.is_empty() { widget_data::set_notify(HWND::default()); }
            LAST_GEOMETRY.with(|prev| *prev.borrow_mut() = geometry());
        }
    });
}

/// A game is fullscreen: no ticks, no reads, until it ends.
pub fn pause(on: bool) {
    widget_data::set_paused(on);
    PAUSE.with(|p| p.set(on));
    each(|w| {
        if w.paused == on {
            return;
        }
        if on { w.finish_light(); }
        w.paused = on;
        if on { w.transition(true); }
        if on && w.sky.is_some() { unsafe { let _ = KillTimer(w.hwnd,TIMER_SKY); } }
        if w.primary { unsafe {
            if on {
                let _ = KillTimer(w.hwnd, TIMER_TICK);
            } else {
                SetTimer(w.hwnd, TIMER_TICK, TICK_MS, None);
            }
        }}
        if !on {
            w.shown.clear();
            w.render();
        }
    });
}

#[derive(Clone, Copy, Debug)]
enum Hit {
    Task(usize),
    Media(u8),
}

struct Spot {
    tile: usize,
    hit: Hit,
    r: (f32, f32, f32, f32),
}

/// Everything the tiles show, read once per render.
struct Data {
    t: SYSTEMTIME,
    power: Option<(u8, bool, bool)>,
    cpu: f32,
    mem: f32,
    dsk: f32,
    media: Option<Media>,
    ai: Option<Arc<crate::ai_usage::Summary>>,
    notes: Arc<String>,
    tasks: Vec<(bool, String)>,
    /// per tile, for weather tiles
    weather: Vec<Option<Result<Weather, String>>>,
}

thread_local! {
    static REDUCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EDITING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // WindowFromPoint synchronously asks our own WM_NCHITTEST. During a
    // render STATE is already mutably borrowed, so expose just the card
    // bounds to that nested query, never a second reference to Widgets.
    static PROBE_CARD: std::cell::Cell<Option<(HWND,RECT)>> = const {std::cell::Cell::new(None)};
    static SNAP: RefCell<Vec<RECT>> = const { RefCell::new(Vec::new()) };
}

pub fn reduce_motion(on: bool) {
    if REDUCED.with(|e| e.replace(on)) != on {
        each(|w| {
            if on { w.finish_light(); w.transition(true); }
            if w.sky.is_none() && !w.cfg.tiles.first().is_some_and(|t| t.kind=="weather") { return; }
            w.shown.clear();
            w.render();
        });
    }
}

pub fn editing(on: bool) {
    if EDITING.with(|e| e.replace(on)) == on { return; }
    each(|w| { w.stop_light(); w.shown.clear(); w.render(); });
}

// A small magnetic well, with no sudden jump at its outer edge.
fn magnet(offset:i32, radius:i32, dropping:bool) -> i32 {
    if dropping || radius<=0 { return offset; }
    let t=(2.-2.*offset.abs() as f32/radius as f32).clamp(0.,1.);
    (offset as f32*t*t*(3.-2.*t)).round() as i32
}

#[test]
fn magnet_has_soft_entry_and_exact_drop() {
    for d in -12..=12 {
        assert_eq!(magnet(d,12,true),d);
        assert_eq!(magnet(-d,12,false),-magnet(d,12,false));
    }
    assert_eq!(magnet(12,12,false),0);
    assert_eq!(magnet(5,12,false),5);
}

// Only when reflowing, place the visible card, not its transparent margins.
// Keep the user's saved origin so freeing the strip restores their layout.
fn avoid_overlap(card: RECT, area: RECT, occupied: &[RECT], gap: i32) -> (i32, i32) {
    let w = card.right - card.left;
    let h = card.bottom - card.top;
    let free = |x: i32, y: i32| occupied.iter().all(|r|
        x + w <= r.left || x >= r.right || y + h <= r.top || y >= r.bottom);
    if free(card.left, card.top) || w > area.right-area.left || h > area.bottom-area.top {
        return (0,0);
    }
    let mut xs = vec![card.left, area.left, area.right - w];
    let mut ys = vec![card.top, area.top, area.bottom - h];
    for pad in [gap, 0] {
        xs.truncate(3);
        ys.truncate(3);
        for r in occupied {
            xs.extend([r.left - w - pad, r.right + pad]);
            ys.extend([r.top - h - pad, r.bottom + pad]);
        }
        let mut best = None;
        for &x in &xs {
            if x < area.left || x + w > area.right { continue; }
            for &y in &ys {
                if y < area.top || y + h > area.bottom || !free(x,y) { continue; }
                let dx = x-card.left;
                let dy = y-card.top;
                let score = i64::from(dx).pow(2) + i64::from(dy).pow(2);
                if best.is_none_or(|(s,_,_)| score < s) { best = Some((score,dx,dy)); }
            }
        }
        if let Some((_,dx,dy)) = best { return (dx,dy); }
    }
    (0,0)
}

#[test]
fn side_strip_reflows_without_moving_an_unaffected_card() {
    for scale in [1,2,3] {
        let rect = |x,y,w,h| RECT{left:x*scale,top:y*scale,right:(x+w)*scale,bottom:(y+h)*scale};
        let area=rect(-960,30,900,640);
        let a=rect(-960,50,164,164);
        let b=rect(-824,50,164,164);
        assert_eq!(avoid_overlap(b,area,&[a],14*scale),(42*scale,0));
        assert_eq!(avoid_overlap(b,area,&[rect(-1002,50,164,164)],14*scale),(0,0));
        assert_eq!(avoid_overlap(rect(-350,50,164,164),area,&[rect(-224,50,164,164)],14*scale),(-52*scale,0));
        assert_eq!(avoid_overlap(a,rect(-960,50,164,328),&[a],14*scale),(0,164*scale));
    }
}

fn snap_rect(r: RECT, neighbours: &[RECT], unit: f32) -> (i32, i32) {
    let threshold = (9. * unit).round() as i32;
    let gap = (GAP * unit).round() as i32;
    let nearest = |a: i32, b: i32| if b.abs() < a.abs() { b } else { a };
    let (mut dx, mut dy) = (threshold + 1, threshold + 1);
    for n in neighbours {
        let reach = gap + threshold;
        if r.bottom + reach < n.top || r.top > n.bottom + reach ||
            r.right + reach < n.left || r.left > n.right + reach { continue; }
        for d in [n.left-r.left, n.right-r.right, n.right+gap-r.left, n.left-gap-r.right] { dx = nearest(dx,d); }
        for d in [n.top-r.top, n.bottom-r.bottom, n.bottom+gap-r.top, n.top-gap-r.bottom] { dy = nearest(dy,d); }
    }
    (if dx.abs() <= threshold { dx } else { 0 }, if dy.abs() <= threshold { dy } else { 0 })
}

#[test]
fn magnetic_edges_release_outside_threshold() {
    let a = RECT { left:-400, right:-236, top:100, bottom:264 };
    let b = RECT { left:-218, right:-54, top:105, bottom:269 };
    assert_eq!(snap_rect(b, &[a], 1.), (-4,-5));
    assert_eq!(snap_rect(RECT { left:-150, right:14, ..b }, &[a], 1.), (0,0));
}

// Gallery previews are generated once per editor, with local samples and no data workers.
pub fn preview(kind: &str) -> Option<Pixmap> {
    let mut tile = crate::widget_cfg::Tile::new(kind);
    tile.size = Size::Small;
    let zh = crate::i18n::lang() == crate::i18n::Lang::ZhCn;
    if kind == "weather" { tile.text = if zh { "杭州" } else { "Hangzhou" }.into(); }
    let weather = Weather { dusk: 0.,  place: tile.text.clone(), temp: 21., code: 1, day: true, hi: 25., lo: 15., precip: 0., wind_x: 0., rain_at: None };
    let mut w = Widgets::blank(0, HWND::default(), false);
    w.cfg.tiles = vec![tile];
    w.rate = Some([2_710_000,340_000]);
    w.disks = vec![('C',52<<30,256<<30),('D',311<<30,512<<30)];
    w.cfg.scale = 1.;
    w.s = 1.;
    w.rects = vec![(0.,0.,TILE,TILE)];
    let mut base = Pixmap::new(164,164)?;
    let hue = w.cfg.tiles[0].color();
    w.scene_card(&mut base, w.rects[0], (42+hue.0/5, 49+hue.1/5, 65+hue.2/5), (21,26,40))?;
    w.glass = Some(base);
    let t = unsafe { GetLocalTime() };
    let tasks = if zh { ["晨跑", "整理照片", "去书店"] } else { ["Run", "Photos", "Bookshop"] };
    let data = Data { t, power: Some((76,false,false)), cpu:0.22, mem:0.58, dsk:0.4,
        media: Some(Media { buttons:7, liked:None, source:String::new(), title:"Blue Hour".into(), artist:"Piano".into(), playing:true, art:None }),
        ai:None, notes:Arc::new(if zh { "周末计划\n骑行 · 拍照\n沿湖散步" } else { "Weekend\nCycling and photos" }.into()),
        tasks:tasks.iter().enumerate().map(|(i,s)| (i==0, s.to_string())).collect(),
        weather:vec![Some(Ok(weather))] };
    w.draw_all(&data)
}

const TIMER_LIGHT: usize = 6;
const WM_LEAVE_CARD: u32 = 0x02A3;

// Rounded dielectric edge. The slope falls smoothly to zero at the
// inside of the bevel. Store distance in DIPs and reflected energy.
fn edge_optics(depth: f32) -> (f32,f32) {
    if depth>=12. {return (0.,0.);}
    static TABLE: std::sync::OnceLock<[(f32,f32);97]> = std::sync::OnceLock::new();
    let lut=TABLE.get_or_init(|| std::array::from_fn(|i| {
        let slope = (1.-i as f32/96.).powi(2);
        let sin_i = 0.962*slope;
        let cos_i = (1.-sin_i*sin_i).sqrt();
        let sin_t = sin_i/1.46;
        let cos_t = (1.-sin_t*sin_t).sqrt();
        let tangent = (sin_i*cos_t-cos_i*sin_t)/(cos_i*cos_t+sin_i*sin_t);
        let reflection = 0.035+0.965*(1.-cos_i).powi(5);
        (13.*tangent,reflection*slope)
    }));
    let p=depth.max(0.)*8.;
    let i=(p as usize).min(95);
    let t=p-i as f32;
    let (a,b)=lut[i];
    let (c,d)=lut[i+1];
    (a+(c-a)*t,b+(d-b)*t)
}

#[test]
fn curved_bevel_joins_the_flat_glass() {
    let mut prev=20.;
    for i in 0..=1200 {
        let (distance,reflection)=edge_optics(i as f32/100.);
        assert!(distance<=prev && distance>=0.);
        assert!((0.0..0.3).contains(&reflection));
        prev=distance;
    }
    assert_eq!(edge_optics(12.),(0.,0.));
}

struct Light {
    point: (f32,f32),
    target: (f32,f32),
    power: f32,
    leaving: bool,
    ticking: bool,
    last: std::time::Instant,
    foreground: Option<Pixmap>,
}

impl Light {
    fn new(point:(f32,f32)) -> Self {
        Self { point, target:point, power:0., leaving:false, ticking:false,
            last:std::time::Instant::now(), foreground:None }
    }

    // Integrate in wall time. Reversals start at the current highlight.
    fn advance(&mut self, dt:f32) -> bool {
        let k = 1.-(-dt*31.).exp();
        let goal=if self.leaving {0.} else {1.};
        self.power+=(goal-self.power)*k;
        self.point.0+=(self.target.0-self.point.0)*k;
        self.point.1+=(self.target.1-self.point.1)*k;
        if (self.power-goal).abs()<0.008 && (self.leaving ||
            (self.target.0-self.point.0).abs()+(self.target.1-self.point.1).abs()<0.35) {
            self.point=self.target;
            self.power=goal;
            return false;
        }
        true
    }

    // Only the cached plate is refracted. The card's contents are composited
    // afterwards, so even single-pixel glyphs stay fixed under the pointer.
    fn paint(&self, dst:&mut [u8], plate:&Pixmap, rect:(f32,f32,f32,f32), u:f32) {
        let (x,y,w,h)=rect;
        let (cx,cy)=self.point;
        let src=plate.data();
        let stride=plate.width() as usize;
        let rows=plate.height() as usize;
        if dst.len()!=src.len() {return;}
        dst.copy_from_slice(src);
        let strength=gfx::material()[4] as f32/50.;
        if self.power>0. && strength>0. {
            let radius=104.*u;
            let inv=1./(radius*radius);
            let r=RADIUS*u;
            let start=(cx-radius).max(x).floor().max(0.) as usize;
            let end=((cx+radius).min(x+w).ceil() as usize).min(stride);
            for j in (cy-radius).max(y).floor().max(0.) as usize..((cy+radius).min(y+h).ceil() as usize).min(rows) {
                let py=j as f32+0.5;
                let dy=py-cy;
                let qy=py-py.clamp(y+r,y+h-r);
                for i in start..end {
                    let px=i as f32+0.5;
                    let dx=px-cx;
                    let fall=1.-(dx*dx+dy*dy)*inv;
                    if fall<=0. {continue;}
                    let qx=px-px.clamp(x+r,x+w-r);
                    let len=(qx*qx+qy*qy).sqrt();
                    if len>r {continue;}
                    let offset=(j*stride+i)*4;
                    let depth=(r-len)/u;
                    let bevel=(1.-depth/13.).max(0.);
                    let t=(fall*fall*self.power*strength).min(1.);
                    let (nx,ny)=(qx/len.max(1.),qy/len.max(1.));
                    // Light entering the curved edge bends further than light
                    // through the flat centre. Fade the displacement at the lip.
                    let (travel,fresnel)=edge_optics(depth);
                    // Anchor the lip so the pointer cannot drag the card silhouette.
                    let bend=t*travel*u*0.87*(depth/2.8).min(1.);
                    let shift=t*0.105*(depth/9.).min(1.);
                    let sx=(i as f32-dx*shift-nx*bend).clamp(0.,(stride-1) as f32);
                    let sy=(j as f32-dy*shift-ny*bend).clamp(0.,(rows-1) as f32);
                    let (xi,yi)=(sx as usize,sy as usize);
                    let (fx,fy)=(sx-xi as f32,sy-yi as f32);
                    let a=(yi*stride+xi)*4;
                    let b=a+if xi+1<stride {4} else {0};
                    let step=if yi+1<rows {stride*4} else {0};
                    let glint=(1.-(depth-1.1).abs()/2.4).max(0.);
                    let align=((nx*dx+ny*dy)/(44.*u)).clamp(0.,1.);
                    let shine=t*(0.044+glint*glint*(0.18+0.33*align)+0.062*bevel+fresnel*align);
                    let focus=(1.-(depth-2.1).abs()/1.9).max(0.).powi(2)*align*t;
                    // Warp coverage and colour together so a transparent rim
                    // never picks up a dark fringe from a neighbouring sample.
                    for c in 0..4 {
                        let top=src[a+c] as f32*(1.-fx)+src[b+c] as f32*fx;
                        let bot=src[a+step+c] as f32*(1.-fx)+src[b+step+c] as f32*fx;
                        let v=top+(bot-top)*fy;
                        let v=src[offset+c] as f32*0.32+v*0.68;
                        let glint=shine+focus*[0.12,0.082,0.052,0.12][c];
                        dst[offset+c]=(v+(255.-v)*glint.min(1.)).round() as u8;
                    }
                }
            }
        }
        if let Some(fg)=&self.foreground { gfx::over_sparse(dst,fg.data()); }
    }
}

// A drop's cycle is evaluated from elapsed time, never from a frame count.
// No particle pool, catch-up after sleep, or allocation on the animation path.
fn rain_noise(mut v:u32)->f32 {
    v ^= v>>16;
    v=v.wrapping_mul(0x7feb352d);
    v ^= v>>15;
    v=v.wrapping_mul(0x846ca68b);
    ((v^(v>>16))>>8) as f32 / 16777216.
}

fn rain_strength(code:u32,mm:f64)->f32 {
    let baseline:f32=match code {
        51..=57=>0.08,61|66|80=>0.25,63|81=>0.55,65|82=>0.87,95..=99=>0.7,_=>0.22
    };
    baseline.max((mm.max(0.) as f32/5.).sqrt().min(1.))
}

fn sky_period(pic:u8,visible:bool)->u32 {
    if !visible {300} else {match pic {4|5|6=>22,_=>160}}
}

// All coordinates in this pass are local to the card, in DIPs.
fn card_rain(pm:&mut tiny_skia::PixmapMut,rect:(f32,f32,f32,f32),u:f32,
             seconds:f64,wind:f32,strength:f32) {
    let (left,top,pw,ph)=rect;
    let (w,h)=(pw/u,ph/u);
    let stride=pm.width() as usize;
    let rows=pm.height() as usize;
    let pixels=pm.data_mut();
    let breeze=wind*0.21 + (seconds*0.93).sin() as f32*0.019 + (seconds*2.13).sin() as f32*0.009;
    // A tapered exposure with a soft luminous head. Far droplets are
    // defocused and dimmer. The existing glyph coverage protects white type.
    let mut streak=|x:f32,y:f32,slant:f32,length:f32,radius:f32,opacity:f32,lip:f32| {
        let cy=top+y*u;
        let cx=left+x*u;
        let len=(length*u).max(0.5);
        let rad=radius*u+0.5;
        let bottom=(top+lip*u).min(cy+rad);
        let start=(cy-len-rad).max(top) as usize;
        for j in start..(bottom.ceil() as usize).min(rows) {
            let py=j as f32+0.5;
            let dy=cy-py;
            let tail=(dy/len).clamp(0.,1.);
            let mid=cx-dy*slant;
            let local_y=(py-top)/u;
            let edge=(RADIUS-local_y.min(h-local_y)).max(0.);
            let inset=if edge>0. {RADIUS-(RADIUS*RADIUS-edge*edge).max(0.).sqrt()} else {0.};
            let fade=((local_y-1.)/13.).clamp(0.,1.);
            let power=opacity*fade*(1.-tail).powi(2);
            if power<0.8 {continue;}
            for i in (mid-rad).max(left+inset*u) as usize..((mid+rad).min(left+pw-inset*u).ceil() as usize).min(stride) {
                let dx=(i as f32+0.5-mid)/rad;
                let coverage=(1.-dx*dx-(dy.min(0.)/rad).powi(2)).max(0.);
                let off=(j*stride+i)*4;
                let p=&mut pixels[off..off+4];
                let a=power*coverage*coverage*(1.-p[1] as f32/255.);
                if a<1. {continue;}
                for (v,light) in p.iter_mut().zip([255.,239.,214.,255.]) {
                    *v=(*v as f32+(light-*v as f32)*(a/255.)).round() as u8;
                }
            }
        }
    };
    let count=((w/164.)*(h/164.).sqrt()*(20.+strength*34.)).round().min(136.) as u32;
    for lane in 0..count {
        let seed=(lane+1).wrapping_mul(0x9e3779b9);
        let z=rain_noise(seed).powi(2);
        let speed=(142.+258.*z)*(0.94+0.24*strength);
        let flight=(h+20.)/speed;
        let period=flight+0.18+rain_noise(seed^31)*0.41;
        let clock=seconds/period as f64+rain_noise(seed^17) as f64;
        let key=seed^(clock.floor() as u32).wrapping_mul(0x85ebca6b);
        let age=clock.fract() as f32*period;
        let impact_x=7.+(w-14.)*rain_noise(key^83);
        let corner=(RADIUS-impact_x.min(w-impact_x)).max(0.);
        let lip=h-3.-(RADIUS-(RADIUS*RADIUS-corner*corner).sqrt());
        let slope=breeze*(0.82+0.35*z)+(rain_noise(key^44)-0.5)*0.022;
        let dt=age-(lip+10.)/speed;
        let alpha=(32.+117.*z)*(0.72+0.28*rain_noise(key^76));
        if dt<0. {
            let y=lip+speed*dt;
            let x=impact_x+slope*(y-lip);
            let length=speed*(0.035+0.022*z);
            streak(x,y,slope,length,0.42+0.29*z+0.48*(1.-z).powi(4),alpha,lip);
            if z>0.65 {streak(x,y,slope,length*0.85,1.35,alpha*0.13,lip);}
        } else if dt<0.19 && z>0.36 {
            // The impact shares its exact position and clock with the streak.
            // Secondary droplets rise, decelerate and fall back onto the bevel.
            let t=dt/0.19;
            streak(impact_x,lip-0.4,0.,1.3,1.4+t,alpha*(1.-t).powi(3),lip);
            for side in [-1.,1.] {
                let k=key^if side<0. {24} else {109};
                let impulse=0.54+0.46*rain_noise(k);
                let phase=(t/impulse).min(1.);
                let rise=4.*phase*(1.-phase)*(1.4+3.3*z)*impulse*impulse;
                let dx=phase*(2.+7.*rain_noise(k^61)+side*slope*4.);
                streak(impact_x+side*dx,lip-rise,0.,1.2,0.57,alpha*(1.-phase),lip);
            }
        }
    }
    // A few drops adhere to the outer glass. A pinned bead grows first,
    // then slips down and leaves a tapering wet trace. Keep the text clear.
    let beads=(4.+strength*5.) as u32;
    for n in 0..beads {
        let seed=(n+31).wrapping_mul(1566083941);
        let clock=seconds/(3.4+2.6*rain_noise(seed) as f64)+rain_noise(seed^8) as f64;
        let p=clock.fract() as f32;
        if p>0.85 { continue; }
        let key=seed^(clock as u32).wrapping_mul(3571);
        let fade=(p*7.).min(1.)*((0.85-p)*7.).min(1.);
        let run=((p-0.36)/0.49).max(0.);
        // Capillary pinning followed by two slips as the bead gains mass.
        let slip=|a:f32| {let t=a.clamp(0.,1.); t*t*(3.-2.*t)};
        let join=slip((run-0.29)/0.16);
        let slide=crate::snow::bead_travel(run)*(17.+35.*rain_noise(key^72));
        let side=6.+rain_noise(key^48)*8.;
        let x=if n%2==0 {side} else {w-side};
        let y=25.+(h-105.)*rain_noise(key^80)+slide;
        let rad=(0.7+1.12*rain_noise(key^12))*(0.6+0.4*fade)*(1.+0.18*join);
        let tail=(run*(10.+12.*strength)).min(slide);
        let cy=top+y*u;
        let range=rad*u+0.6;
        for j in (cy-range-tail*u) as usize..((cy+range*1.25).ceil() as usize).min(rows) {
            let dy=(j as f32+0.5-cy)/u;
            // Anchor the trail to the path already taken instead of moving it with the head.
            let cx=left+u*(x+0.64*(0.14*(slide+dy.min(0.))+side).sin());
            for i in (cx-range) as usize..((cx+range).ceil() as usize).min(stride) {
                let dx=(i as f32+0.5-cx)/u;
                let (a,b)=(dx/rad,dy/(rad*1.16));
                let d=(a*a+b*b).sqrt();
                let body=((1.-d)*rad*u+0.5).clamp(0.,1.);
                let trail=if dy<0. && tail>0. {(1.+dy/tail).max(0.)*(1.-a.abs()*1.7).max(0.)} else {0.};
                let spec=(1.-((a+0.28).powi(2)+(b+0.42).powi(2))*4.).max(0.);
                let glow=body*(0.66*spec+0.46*(b-0.15).max(0.))+trail*0.12;
                let dark=body*0.31*d;
                let off=(j*stride+i)*4;
                let pixel=&mut pixels[off..off+4];
                let alpha=pixel[3] as f32;
                for v in &mut pixel[..3] {
                    let col=*v as f32;
                    *v=(col+fade*((alpha-col)*glow-col*dark)).clamp(0.,alpha) as u8;
                }
            }
        }
    }
}

struct Widgets {
    sky: Option<(Pixmap, u8, std::time::Instant, bool)>,
    sky_check: std::time::Instant,
    sky_probe: usize,
    wind: f32,
    rain: f32,
    snowfall: f32,
    ambient: f32,
    minus_down: bool,
    hwnd: HWND,
    index: usize,
    primary: bool,
    deck: Vec<(usize, crate::widget_cfg::Tile)>,
    rotate_at: std::time::Instant,
    last_priority: Option<usize>,
    light: Option<Light>,
    wheel: i32,
    rate: Option<[u64;2]>,
    disks: Vec<(char,u64,u64)>,
    wall_step: usize,
    wall_hash: u64,
    blend: Option<(std::time::Instant,Vec<u8>,Pixmap)>,
    s: f32,          // device px per DIP
    cfg: WidgetCfg,
    /// each tile's rect in client px
    rects: Vec<(f32, f32, f32, f32)>,
    pos: (i32, i32), // window top-left, screen px
    size: (u32, u32),
    glass: Option<Pixmap>, // shadows + glass tiles, no content
    faces: Vec<(u32, Pixmap)>, // clock dials by diameter, without hands
    surface: Option<Surface>,
    cpu_prev: Option<(u64, u64)>, // (idle, total) 100 ns units
    cpu: f32,
    shown: String, // what the last frame displayed; same again = no repaint
    spots: Vec<Spot>,
    festive: bool,
    paused: bool,
    dragging: bool,   // left button went down on a tile
    drag_moved: bool, // ... and the mouse has since moved past the click slop, so it is a drag
    drag_start: (i32, i32),
    initial_pos: (i32, i32),
}

// Keep the wallpaper's hue in the shadows. The shoulder is monotonic,
// so a brighter patch of wallpaper never produces a darker card.
fn transmitted(bgr:[u8;3],frost:bool)->[u8;3] {
    let l=(bgr[0] as f32+6.*bgr[1] as f32+3.*bgr[2] as f32)*0.1;
    let (base,limit,sat) = if frost {(14.,121.,1.25)} else {(6.,145.,1.12)};
    let gain=limit/(limit+l);
    bgr.map(|v| (base+(l+(v as f32-l)*sat)*gain).clamp(0.,255.) as u8)
}

#[test]
fn transmitted_light_keeps_color_and_text_contrast() {
    for frost in [true,false] {
        let mut prev=0;
        for n in 0..=255 {
            let c=transmitted([n;3],frost);
            assert!(c[0]>=prev && c[0]<=100);
            assert_eq!(c,[c[0];3]);
            prev=c[0];
        }
        let [b,g,r]=transmitted([135,89,45],frost);
        assert!(b>g && g>r);
    }
}

fn col(c: Rgb, a: u8) -> Color {
    // surfaces are BGRA
    Color::from_rgba8(c.2, c.1, c.0, a)
}

fn paint(c: Rgb, a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(col(c, a));
    p.anti_alias = true;
    p
}

fn fill_rr(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb, a: u8) {
    if let Some(p) = gfx::rrect(x, y, w.max(0.5), h.max(0.5), r.min(w / 2.0).min(h / 2.0)) {
        pm.fill_path(&p, &paint(c, a), FillRule::Winding, Transform::identity(), None);
    }
}

fn dot(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, c: Rgb, a: u8) {
    if let Some(p) = PathBuilder::from_circle(cx, cy, r.max(0.1)) {
        pm.fill_path(&p, &paint(c, a), FillRule::Winding, Transform::identity(), None);
    }
}

fn ring(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, width: f32, c: Rgb, a: u8) {
    if let Some(p) = PathBuilder::from_circle(cx, cy, r.max(0.1)) {
        pm.stroke_path(&p, &paint(c, a), &Stroke { width, ..Default::default() }, Transform::identity(), None);
    }
}

fn line(pm: &mut Pixmap, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Rgb, a: u8) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &paint(c, a), &Stroke { width, line_cap: LineCap::Round, ..Default::default() }, Transform::identity(), None);
    }
}

fn ft(t: FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
}

fn next_card(current:usize,len:usize,priority:Option<usize>,last:Option<usize>)->usize{
    priority.filter(|&i|i<len && i!=current && Some(i)!=last).unwrap_or((current+1)%len.max(1))
}
#[test]
fn stack_prioritizes_new_conditions_without_starving_other_tiles(){
    assert_eq!(next_card(0,4,Some(2),None),2);
    assert_eq!(next_card(2,4,Some(2),Some(2)),3);
    assert_eq!(next_card(3,4,Some(2),Some(2)),0);
    assert_eq!(next_card(0,4,Some(2),Some(2)),1);
    assert_eq!(next_card(1,2,Some(9),None),0);
}
/// (percent, plugged in, charging); None without a battery.
fn power() -> Option<(u8, bool, bool)> {
    let mut ps = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut ps).ok()? };
    if ps.BatteryFlag == 128 || ps.BatteryLifePercent > 100 {
        return None;
    }
    let ac = ps.ACLineStatus == 1;
    Some((ps.BatteryLifePercent, ac, ac && ps.BatteryFlag & 8 != 0))
}

fn memory() -> f32 {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe {
        if GlobalMemoryStatusEx(&mut m).is_ok() {
            return m.dwMemoryLoad as f32 / 100.0;
        }
    }
    0.0
}

fn disk() -> f32 {
    let (mut free, mut total) = (0u64, 0u64);
    unsafe {
        if GetDiskFreeSpaceExW(w!("C:\\"), None, Some(&mut total), Some(&mut free)).is_ok() && total > 0 {
            return 1.0 - free as f32 / total as f32;
        }
    }
    0.0
}

/// Work area (screen px): the menu bar and dock reserve their strips.
fn work_area() -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    r
}

// ------------------------------------------------------------------ dates

/// Days since 1970-01-01 (Howard Hinnant's days_from_civil).
pub fn civil(y: i32, m: i32, d: i32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn weekday(y: i32, m: i32, d: i32) -> usize {
    (civil(y, m, d) + 4).rem_euclid(7) as usize // 1970-01-01 was a Thursday
}

fn days_in(y: i32, m: i32) -> i32 {
    (civil(if m == 12 { y + 1 } else { y }, if m == 12 { 1 } else { m + 1 }, 1) - civil(y, m, 1)) as i32
}

/// A countdown's target from its date setting: "YYYY-MM-DD" once, "MM-DD" every year (the next one), and
/// Christmas when empty. Returns (y, m, d) or None if it doesn't parse.
pub fn countdown_target(date: &str, today: (i32, i32, i32)) -> Option<(i32, i32, i32)> {
    let date = date.trim();
    let p: Vec<i32> = if date.is_empty() {
        Vec::new()
    } else {
        match date.split(['-', '/', '.']).map(|x| x.trim().parse()).collect::<Result<_, _>>() {
            Ok(p) => p,
            Err(_) => return None,
        }
    };
    let (y, m, d) = match p.as_slice() {
        [] => (None, 12, 25),
        [m, d] => (None, *m, *d),
        [y, m, d] if *y > 31 => (Some(*y), *m, *d),
        [d, m, y] if *y > 31 => (Some(*y), *m, *d),
        _ => return None,
    };
    if !(1..=12).contains(&m) || d < 1 || d > days_in(y.unwrap_or(2000), m) {
        return None;
    }
    Some(match y {
        Some(y) => (y, m, d),
        None if civil(today.0, m, d) >= civil(today.0, today.1, today.2) => (today.0, m, d),
        None => (today.0 + 1, m, d),
    })
}

impl Widgets {
    fn u(&self) -> f32 {
        self.s * self.cfg.scale
    }

    fn select_card(&mut self, n: usize) {
        let Some((idx,tile)) = self.deck.get(n) else { return };
        self.index = *idx;
        self.cfg.tiles[0] = tile.clone();
        self.shown.clear();
        self.spots.clear();
        self.cpu_prev = None;
    }

    fn stop_light(&mut self) {
        if self.light.take().is_none() { return; }
        unsafe { let _=KillTimer(self.hwnd,TIMER_LIGHT); }
        if self.sky.is_none() && self.deck.len()<2 { self.surface=None; }
    }

    fn pointer_light(&mut self, point:Option<(f32,f32)>) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent,TME_LEAVE,TRACKMOUSEEVENT};
        if self.paused || self.dragging || self.blend.is_some() || self.rects.is_empty()
            || REDUCED.with(|v|v.get()) || EDITING.with(|v|v.get()) || self.cfg.glass=="vivid" { return; }
        let point=point.filter(|&(x,y)| self.tile_at(x,y).is_some());
        if self.light.as_ref().is_some_and(|l| !l.leaving && point==Some(l.target)) {return;}
        if self.light.is_none() || (point.is_some() && self.light.as_ref().is_some_and(|l|l.leaving)) {
            let Some(p)=point else {return};
            let mut event=TRACKMOUSEEVENT {cbSize:size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags:TME_LEAVE,hwndTrack:self.hwnd,dwHoverTime:0};
            if unsafe { TrackMouseEvent(&mut event) }.is_err() {return;}
            if self.light.is_none() {
                self.light=Some(Light::new(p));
                self.shown.clear();
                self.render();
                if self.surface.is_none() || self.light.as_ref().is_none_or(|l|l.foreground.is_none()) {
                    self.stop_light();
                    return;
                }
            }
        }
        let Some(light)=self.light.as_mut() else {return};
        if let Some(p)=point {light.target=p;}
        light.leaving=point.is_none();
        if !light.ticking {
            light.last=std::time::Instant::now();
            light.ticking=unsafe {SetTimer(self.hwnd,TIMER_LIGHT,16,None)!=0};
            if !light.ticking {self.finish_light();}
        }
    }

    fn finish_light(&mut self) {
        if let Some(light)=self.light.as_mut() {light.power=0.;} else {return;}
        self.paint_light();
        self.stop_light();
    }

    fn paint_light(&mut self) {
        if self.sky.is_some() {self.animate_sky(true);return;}
        if self.surface.is_none() {self.surface=Surface::new(self.size.0,self.size.1);}
        let u=self.u();
        let (Some(light),Some(sf),Some(plate),Some(&rect))=
            (&self.light,&mut self.surface,&self.glass,self.rects.first()) else {return};
        if light.foreground.is_none() {return;}
        light.paint(sf.bytes(),plate,rect,u);
        sf.present(self.hwnd,self.pos.0,self.pos.1);
    }

    fn light_tick(&mut self) {
        let Some(light)=self.light.as_mut().filter(|l|l.ticking) else {return};
        let now=std::time::Instant::now();
        let dt=now.duration_since(light.last).as_secs_f32();
        light.last=now;
        light.ticking=light.advance(dt);
        let finished=!light.ticking && light.leaving;
        if !light.ticking {unsafe {let _=KillTimer(self.hwnd,TIMER_LIGHT);}}
        self.paint_light();
        if finished {self.stop_light();}
    }

    fn schedule(&mut self) {
        if self.blend.is_none() {
            unsafe { let _ = KillTimer(self.hwnd,TIMER_TRANSITION); }
        } else if self.paused || REDUCED.with(|v|v.get()) || unsafe { SetTimer(self.hwnd,TIMER_TRANSITION,16,None)==0 } {
            self.transition(true);
        }
    }

    fn transition(&mut self, finish: bool) {
        let progress = |t:std::time::Instant| if finish {1.} else {gfx::reveal(t.elapsed().as_secs_f32()/0.21)};
        if let Some((start,old,new)) = &self.blend {
            let k = (progress(*start)*256.).round() as u16;
            if let Some(sf) = self.surface.as_mut() {
                for ((out,&a),&b) in sf.bytes().iter_mut().zip(old).zip(new.data()) {
                    *out = ((a as u16*(256-k)+b as u16*k+128)>>8) as u8;
                }
                sf.present(self.hwnd,self.pos.0,self.pos.1);
            }
            if k==256 { self.blend=None; }
        }
        if self.blend.is_none() {
            unsafe { let _ = KillTimer(self.hwnd,TIMER_TRANSITION); }
        }
    }

    // Piggyback on the data tick. Never wake an obscured stack or advance it
    // while it is being read, dragged or edited.
    fn rotate_stack(&mut self)->bool {
        let now=std::time::Instant::now();
        if self.deck.len()<2 || now<self.rotate_at || self.paused || self.dragging ||
            self.blend.is_some() || EDITING.with(|v|v.get()) || REDUCED.with(|v|v.get()) {return false;}
        let mut point=POINT::default();
        if unsafe {GetCursorPos(&mut point)}.is_err() || self.window_at(point)==self.hwnd || !self.sky_visible() {
            self.rotate_at=now+std::time::Duration::from_secs(15);
            return false;
        }
        let current=self.deck.iter().position(|t|t.0==self.index).unwrap_or(0);
        let priority=self.deck.iter().enumerate().filter_map(|(i,(_,tile))|{
            let score=match tile.kind.as_str(){
                "battery" if power().is_some_and(|(level,ac,_)|!ac && level<=20)=>3,
                "weather" => match widget_data::weather(&tile.text).0.and_then(Result::ok).map(|w|widget_data::describe(w.code).1) {
                    Some(6)=>2, Some(4|5)=>1, _=>0
                },
                _=>0
            };
            (score>0).then_some((score,i))
        }).max().map(|(_,i)|i);
        let next=next_card(current,self.deck.len(),priority,self.last_priority);
        self.last_priority=priority;
        self.rotate_at=now+std::time::Duration::from_secs(90);
        self.wheel=0;
        self.show_stack(next);
        true
    }

    fn scroll_stack(&mut self, delta: i32) -> bool {
        if self.deck.len() < 2 || self.dragging || self.paused { return false; }
        self.rotate_at=std::time::Instant::now()+std::time::Duration::from_secs(300);
        self.wheel += delta;
        let steps = self.wheel / 120;
        self.wheel %= 120;
        if steps != 0 {
            let current = self.deck.iter().position(|t| t.0 == self.index).unwrap_or(0);
            let next = (current as i32 - steps).rem_euclid(self.deck.len() as i32);
            if next as usize != current { self.show_stack(next as usize); }
        }
        true
    }
    fn show_stack(&mut self, next:usize) {
            self.stop_light();
            // Rapid reversals start with the intermediate frame on screen.
            let old = if !REDUCED.with(|v|v.get()) && !EDITING.with(|v|v.get()) {
                self.surface.as_mut().filter(|sf|sf.w as u64 * sf.h as u64 <= 800_000)
                    .map(|sf| sf.bytes().to_vec())
            } else { None };
            self.select_card(next);
            if self.cfg.glass == "tinted" { self.glass = None; }
            self.render_from(old);
    }

    fn configure(&mut self, cfg: &WidgetCfg, occupied: &[RECT]) {
        self.cfg = cfg.clone();
        // Use the old grid as the default placement, but allocate only this card's surface.
        self.layout(true, &[]);
        let Some(&(x, y, _, _)) = self.rects.get(self.index) else { return };
        let m = MARGIN * self.u();
        let fallback = (self.pos.0 + (x - m).round() as i32, self.pos.1 + (y - m).round() as i32);
        let tile = cfg.tiles[self.index].clone();
        self.cfg.position = "custom".into();
        self.cfg.offset = Some(tile.origin.unwrap_or(fallback));
        self.cfg.tiles = vec![tile];
        self.layout(false, occupied);
    }

    fn place(&mut self) { self.layout(false, &[]); }

    fn layout(&mut self, grid: bool, occupied: &[RECT]) {
        self.stop_light();
        let origin = self.cfg.offset.filter(|_| self.cfg.position == "custom");
        let (wa, scale) = origin.map(|(x,y)| crate::display::work_at(POINT { x: x.saturating_add(48), y: y.saturating_add(48) }))
            .unwrap_or_else(|| (work_area(), unsafe { GetDpiForSystem() } as f64 / 96.));
        self.s = scale as f32;
        let u = self.u();
        let (cells, cols, rows) = self.cfg.pack();
        let (tl, g, m) = (TILE * u, GAP * u, MARGIN * u);
        self.rects = cells
            .iter()
            .map(|&(c, r, w, h)| (m + c as f32 * (tl + g), m + r as f32 * (tl + g), w as f32 * tl + (w - 1) as f32 * g, h as f32 * tl + (h - 1) as f32 * g))
            .collect();
        let span = |n: usize| (2.0 * m + n as f32 * tl + (n.max(1) - 1) as f32 * g).ceil() as u32;
        self.size = if self.cfg.tiles.is_empty() { (1, 1) } else { (span(cols), span(rows)) };
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        // Window origins include transparent shadow margins.
        let side = ((20.0 - MARGIN) * self.s) as i32 - (m - MARGIN * self.s) as i32;
        let top = ((16.0 - MARGIN) * self.s) as i32 - (m - MARGIN * self.s) as i32;
        let corner = |p: &str| match p {
            "top-left" => (wa.left + side, wa.top + top),
            "bottom-right" => (wa.right - side - w, wa.bottom - side - h),
            "bottom-left" => (wa.left + side, wa.bottom - side - h),
            _ => (wa.right - side - w, wa.top + top),
        };
        self.pos = match (self.cfg.position.as_str(), self.cfg.offset) {
            ("custom", Some(off)) => {
                // clamped so the widgets come back after a monitor or DPI change
                let max_x = (wa.right - w).max(wa.left);
                let max_y = (wa.bottom - h).max(wa.top);
                (off.0.clamp(wa.left, max_x), off.1.clamp(wa.top, max_y))
            }
            (p, _) => corner(p),
        };
        if grid { return; }
        if !occupied.is_empty() && !self.rects.is_empty() {
            let (dx,dy) = avoid_overlap(self.card(), wa, occupied, g.round() as i32);
            self.pos.0 += dx;
            self.pos.1 += dy;
        }
        unsafe {
            let after = if RAISED.with(|r| r.get()) { HWND_TOPMOST } else { HWND_BOTTOM };
            let _ = SetWindowPos(self.hwnd, after, self.pos.0, self.pos.1, w, h, SWP_NOACTIVATE);
        }
        self.festive = crate::config::Config::load().festive();
        self.glass = None;
        self.faces.clear(); // the dial is drawn at the scale of the moment
        self.shown.clear();
    }

    /// Build the shadow and glass tile backings once.
    fn build_glass(&mut self) { self.update_glass(false); }

    fn update_glass(&mut self, wallpaper_only:bool) -> bool {
        use std::hash::{Hasher, DefaultHasher};
        let (n,m)=self.size;
        let Some(mut under)=gfx::widget_wallpaper(self.pos,n,m) else {return false};
        let mut hash=DefaultHasher::new();
        hash.write(under.data());
        let fingerprint=hash.finish();
        if wallpaper_only && self.glass.is_some() && self.wall_hash==fingerprint {return false;}
        let Some(mut pm)=Pixmap::new(n,m) else {return false};
        let u=self.u();
        let style=self.cfg.glass.as_str();

        // Tint the transmitted light before refraction. Applying the veil
        // after the lens also darkens the specular reflection.
        let frost = style == "frosted";
        gfx::blur(&mut under, gfx::frost(match style { "clear"=>4., "frosted"=>FROST_RADIUS, _=>17. } * u));
        if frost || style == "clear" {
            for p in under.data_mut().chunks_exact_mut(4) {
                // Re-normalize transparent samples at the blur boundary.
                if frost && p[3]!=255 {
                    let a=p[3].max(1) as u32;
                    for ch in &mut p[..3] { *ch=(*ch as u32*255/a).min(255) as u8; }
                }
                let rgb = transmitted([p[0],p[1],p[2]],frost);
                p.copy_from_slice(&[rgb[0],rgb[1],rgb[2],255]);
            }
        }
        let r = RADIUS * u;
        for (i, &(x,y,w,h)) in self.rects.iter().enumerate() {
            if let Some(path) = gfx::rrect(x,y+4.*u,w,h,r) {
                if let Some((shadow,ox,oy)) = gfx::shadow(&path,16.*u,(0,0,0,if style=="clear" {50} else {75})) {
                    pm.draw_pixmap(ox as i32,oy as i32,shadow.as_ref(),&PixmapPaint::default(),Transform::identity(),None);
                }
            }
            let Some((mut g,gx,gy)) = gfx::dock_glass(&under,x,y,w,h,r,8.*u,(0.,0.),(0.,0.)) else {return false};
            if !frost && style!="clear" {
                let (vc,va) = if style=="tinted" { (Self::shade(self.cfg.tiles[i].color(),-0.53),172u32) }
                    else { ((21,22,28),210u32) };
                let tint = [vc.2,vc.1,vc.0];
                for p in g.data_mut().chunks_exact_mut(4) {
                    for c in 0..3 {
                        p[c]=((p[c] as u32*(255-va)+tint[c] as u32*va*p[3] as u32/255)/255) as u8;
                    }
                }
            }
            if frost || style=="clear" {
                gfx::finish_dock(&mut g,y-gy as f32,h);
                // A narrow transmitted reflection of the wallpaper just outside
                // the card. Only walk the perimeter, once per wallpaper/layout.
                let stride=under.width() as usize;
                let src=under.data();
                let gw=g.width() as usize;
                let gh=g.height() as usize;
                let dest=g.data_mut();
                let band=12.*u;
                let cut=(r+1.).ceil() as usize;
                for j in 0..gh {
                    let span=if j<cut || j+cut>=gh {gw} else {cut.min(gw/2)};
                    for a in 0..if span==gw {gw} else {2*span} {
                        let b=if a<span {a} else {gw-1-(a-span)};
                        let px=gx as f32+b as f32+0.5;
                        let py=gy as f32+j as f32+0.5;
                        let dx=px-px.clamp(x+r,x+w-r);
                        let dy=py-py.clamp(y+r,y+h-r);
                        let len=(dx*dx+dy*dy).sqrt();
                        let depth=r-len;
                        if depth<0. || depth>band || len<=0. {continue;}
                        let (nx,ny)=(dx/len,dy/len);
                        let (travel,fresnel)=edge_optics(depth/u);
                        let sx=(px-0.5+nx*travel*u).clamp(0.,(stride-1) as f32);
                        let sy=(py-0.5+ny*travel*u).clamp(0.,(under.height()-1) as f32);
                        let (ix,iy)=(sx as usize,sy as usize);
                        let (fx,fy)=(sx-ix as f32,sy-iy as f32);
                        let left=(iy*stride+ix)*4;
                        let right=left+if ix+1<stride {4} else {0};
                        let row=if iy+1<under.height() as usize {stride*4} else {0};
                        let o=(j*gw+b)*4;
                        let rim=(1.-depth/band).powi(2);
                        let glint=(nx*0.58+ny*0.815).abs().powi(6);
                        let focus=(1.-(depth/u-2.2).abs()/2.1).max(0.).powi(2);
                        let shine=fresnel*(0.22+glint*0.78)+focus*glint*0.13;
                        let alpha=dest[o+3] as f32;
                        for c in 0..3 {
                            let top=src[left+c] as f32*(1.-fx)+src[right+c] as f32*fx;
                            let bot=src[left+row+c] as f32*(1.-fx)+src[right+row+c] as f32*fx;
                            let ray=(top+(bot-top)*fy)*alpha/255.;
                            let v=dest[o+c] as f32;
                            let body=v+(ray-v)*0.70*rim;
                            dest[o+c]=(body+(alpha-body)*shine).round().min(alpha) as u8;
                        }
                    }
                }
            }
            if frost || style=="clear" {
                // Leave room for the actual desktop in the layered window.
                // Remove the shadow under the glass first, keeping its outside falloff.
                if let Some(shape)=gfx::rrect(x,y,w,h,r) {
                    let cut=Paint {blend_mode:BlendMode::Clear,anti_alias:true,..Default::default()};
                    pm.fill_path(&shape,&cut,FillRule::Winding,Transform::identity(),None);
                }
                for p in g.data_mut().chunks_exact_mut(4) {
                    let l=(p[0] as u32+6*p[1] as u32+3*p[2] as u32)/10;
                    let opacity = glass_opacity(l, frost);
                    for v in p { *v=((*v as u32*opacity+127)/255) as u8; }
                }
            }
            pm.draw_pixmap(gx,gy,g.as_ref(),&PixmapPaint::default(),Transform::identity(),None);
            if let Some(body)=gfx::rrect(x,y,w,h,r) {
                // A soft sky reflection, with two opposing glints on the bevel.
                let mut wash = paint(WHITE,0);
                if let Some(shader)=LinearGradient::new(Point::from_xy(x,y),Point::from_xy(x+w*0.20,y+h),
                    vec![GradientStop::new(0.,col(WHITE,if frost {24} else {16})),
                        GradientStop::new(0.48,col(WHITE,3)),
                        GradientStop::new(1.,col((9,14,25),24))],
                    SpreadMode::Pad,Transform::identity()) {
                    wash.shader=shader;
                    pm.fill_path(&body,&wash,FillRule::Winding,Transform::identity(),None);
                }
                if frost || style=="clear" {
                    // Same grazing reflections as the Dock, cached with the
                    // wallpaper so weather and hover never rebuild the path.
                    gfx::dock_edge(&mut pm.as_mut(),Transform::identity(),(x,y,w,h),r,1.);
                    continue;
                }
                let mut rim = paint(WHITE,32);
                if let Some(shader)=LinearGradient::new(Point::from_xy(x,y),Point::from_xy(x+w,y+h),
                    vec![GradientStop::new(0.,col(WHITE,164)),GradientStop::new(0.30,col(WHITE,23)),
                        GradientStop::new(0.53,col(WHITE,5)),GradientStop::new(0.78,col(WHITE,26)),
                        GradientStop::new(1.,col((224,239,255),138))],
                    SpreadMode::Pad,Transform::identity()) {rim.shader=shader;}
                pm.stroke_path(&body,&rim,&Stroke {width:(0.86*u).max(1.),..Default::default()},Transform::identity(),None);
            }
        }
        self.glass = Some(pm);
        self.wall_hash=fingerprint;
        true
    }

    fn font(&self, dip: f32, weight: i32) -> Font {
        let size=if (10.5..=14.).contains(&dip) {dip+1.} else {dip};
        Font { face: gfx::ui_face(), px: (size * self.u()).round().max(1.0) as i32, weight }
    }

    fn text_w(&self, s: &str, dip: f32, weight: i32) -> f32 {
        gfx::widget_width(s, self.font(dip, weight))
    }

    /// Text at its top-left (anchor 0), top-centre (1) or top-right (2); returns its width in px.
    #[allow(clippy::too_many_arguments)]
    fn text(&self, pm: &mut Pixmap, s: &str, dip: f32, weight: i32, c: Rgb, a: u8, x: f32, y: f32, anchor: u8) -> f32 {
        let Some(t) = gfx::widget_text(s, self.font(dip, weight), c) else { return 0.0 };
        let w = t.width() as f32;
        let x = match anchor {
            1 => x - w / 2.0,
            2 => x - w,
            _ => x,
        };
        // A short contact shadow uses the existing glyph mask. No extra
        // rasterization or shadow texture is needed when the glass moves.
        if a>=150 && (c==WHITE || dip>=11.) && self.cfg.glass!="vivid" {
            let dx=x.round() as i32;
            let dy=y.round() as i32+self.u().round().max(1.) as i32;
            let stride=pm.width() as i32;
            let height=pm.height() as i32;
            let data=pm.data_mut();
            let weight=if dip>=22. {46u32} else {68};
            for (j,row) in t.data().chunks_exact(t.width() as usize*4).enumerate() {
                let py=dy+j as i32;
                if !(0..height).contains(&py) {continue;}
                for (i,pixel) in row.chunks_exact(4).enumerate() {
                    let px=dx+i as i32;
                    if pixel[3]==0 || !(0..stride).contains(&px) {continue;}
                    let off=((py*stride+px)*4) as usize;
                    let shade=weight*pixel[3] as u32*a as u32/65025;
                    for v in &mut data[off..off+3] { *v=((*v as u32*(255-shade)+127)/255) as u8; }
                    data[off+3]=(shade+(255-shade)*data[off+3] as u32/255) as u8;
                }
            }
        }
        let alpha=if c==WHITE && a>=160 {a.saturating_add(24)} else {a};
        let p = PixmapPaint { opacity: alpha as f32 / 255.0, ..Default::default() };
        pm.draw_pixmap(x.round() as i32, y.round() as i32, t.as_ref(), &p, Transform::identity(), None);
        w
    }

    /// The same, cut with an ellipsis to fit max_w px.
    #[allow(clippy::too_many_arguments)]
    fn text_fit(&self, pm: &mut Pixmap, s: &str, dip: f32, weight: i32, c: Rgb, a: u8, x: f32, y: f32, anchor: u8, max_w: f32) -> f32 {
        let s = self.fit(s, dip, weight, max_w);
        self.text(pm, &s, dip, weight, c, a, x, y, anchor)
    }

    fn fit(&self, s: &str, dip: f32, weight: i32, max_w: f32) -> String {
        if self.text_w(s, dip, weight) <= max_w {
            return s.to_string();
        }
        let chars: Vec<char> = s.chars().collect();
        let (mut lo, mut hi) = (0, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let t: String = chars[..mid].iter().collect::<String>() + "…";
            if self.text_w(&t, dip, weight) <= max_w {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        chars[..lo].iter().collect::<String>().trim_end().to_string() + "…"
    }

    /// Word-wrapped lines of at most max_w px, at most max lines (the last cut with an ellipsis).
    fn wrap(&self, s: &str, dip: f32, weight: i32, max_w: f32, max: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        'all: for para in s.lines() {
            let mut cur = String::new();
            for word in para.split_whitespace() {
                let next = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
                if self.text_w(&next, dip, weight) <= max_w {
                    cur = next;
                    continue;
                }
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    if out.len() > max {
                        break 'all;
                    }
                }
                cur = word.to_string();
                while self.text_w(&cur, dip, weight) > max_w && cur.chars().count() > 1 {
                    // a word wider than the line: break it
                    let cut = self.fit(&cur, dip, weight, max_w);
                    let keep = cut.trim_end_matches('…').chars().count().max(1);
                    out.push(cur.chars().take(keep).collect());
                    cur = cur.chars().skip(keep).collect();
                    if out.len() > max {
                        break 'all;
                    }
                }
            }
            out.push(cur);
            if out.len() > max {
                break;
            }
        }
        while out.last().is_some_and(|l| l.is_empty()) {
            out.pop();
        }
        if out.len() > max {
            out.truncate(max);
            if let Some(l) = out.last_mut() {
                *l = self.fit(&format!("{l} …"), dip, weight, max_w);
            }
        }
        out
    }

    fn glyph(&self, pm: &mut Pixmap, g: char, dip: f32, c: Rgb, a: u8, cx: f32, cy: f32) {
        let f = Font { face: gfx::ICONS, px: (dip * self.u()).round() as i32, weight: 400 };
        let Some(t) = gfx::text_ex(&g.to_string(), f, c) else { return };
        let p = PixmapPaint { opacity: a as f32 / 255.0, ..Default::default() };
        let (x, y) = (cx - t.width() as f32 / 2.0, cy - t.height() as f32 / 2.0);
        pm.draw_pixmap(x.round() as i32, y.round() as i32, t.as_ref(), &p, Transform::identity(), None);
    }

    /// The text's cell height in px, to centre it on a line.
    fn line_h(&self, dip: f32, weight: i32) -> f32 {
        gfx::widget_height(self.font(dip,weight))
    }

    // ------------------------------------------------------------------ clock

    /// The white dial with its 12 numbers at a diameter, cached (hands are drawn per tick).
    fn face(&mut self, d: u32) -> Option<usize> {
        if let Some(i) = self.faces.iter().position(|f| f.0 == d) {
            return Some(i);
        }
        let mut pm = Pixmap::new(d, d)?;
        let c = d as f32 / 2.0;
        let k = d as f32 / (140.0 * self.u());
        let dial = PathBuilder::from_circle(c, c, c)?;
        pm.fill_path(&dial, &paint((0xF5, 0xF5, 0xF7), 0xFF), FillRule::Winding, Transform::identity(), None);
        for n in 0..60 {
            let a = n as f32 * PI / 30.;
            let outer = c - 2.5 * self.u() * k;
            let inner = outer - self.u() * k * if n%5==0 {4.} else {1.8};
            line(&mut pm,c+a.sin()*outer,c-a.cos()*outer,c+a.sin()*inner,c-a.cos()*inner,
                self.u()*k*if n%5==0 {1.35} else {0.75}, (25,27,32), if n%5==0 {200} else {105});
        }
        let fh = self.line_h(13.0 * k, 600);
        for h in 1..=12 {
            let a = h as f32 / 12.0 * 2.0 * PI;
            let rr = c - 16.5 * self.u() * k;
            let (x, y) = (c + a.sin() * rr, c - a.cos() * rr);
            self.text(&mut pm, &h.to_string(), 13.0 * k, 600, (0x1C, 0x1C, 0x1E), 0xFF, x, y - fh / 2.0, 1);
        }
        if self.faces.len() >= 3 {
            self.faces.remove(0);
        }
        self.faces.push((d, pm));
        Some(self.faces.len() - 1)
    }

    fn hand(pm: &mut Pixmap, c: (f32, f32), angle: f32, len: f32, width: f32, color: Rgb) {
        let (dx, dy) = (angle.sin(), -angle.cos());
        line(pm, c.0, c.1, c.0 + dx * len, c.1 + dy * len, width, color, 0xFF);
    }

    fn arc(pm: &mut Pixmap, c: (f32, f32), r: f32, from: f32, to: f32, width: f32, p: &Paint) {
        let steps = (((to - from).abs() / (2.0 * PI)) * 96.0).ceil().max(2.0) as i32;
        let mut pb = PathBuilder::new();
        for i in 0..=steps {
            let a = from + (to - from) * i as f32 / steps as f32;
            let (x, y) = (c.0 + a.sin() * r, c.1 - a.cos() * r);
            if i == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        if let Some(path) = pb.finish() {
            pm.stroke_path(&path, p, &Stroke { width, line_cap: LineCap::Round, ..Default::default() }, Transform::identity(), None);
        }
    }

    /// A ring gauge: a faint track and an arc for fraction v.
    fn gauge(pm: &mut Pixmap, c: (f32, f32), r: f32, width: f32, v: f32, colr: Rgb) {
        Self::arc(pm, c, r, 0.0, 2.0 * PI, width, &paint(WHITE, 0x2C));
        if v > 0.0 {
            Self::arc(pm, c, r, 0.0, v.clamp(0.0, 1.0) * 2.0 * PI, width, &paint(colr, 0xFF));
        }
    }

    fn sample_cpu(&mut self) {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
            return;
        }
        let (i, t) = (ft(idle), ft(kernel) + ft(user)); // kernel time includes idle
        if let Some((pi, pt)) = self.cpu_prev {
            let dt = t.saturating_sub(pt);
            if dt > 0 {
                self.cpu = 1.0 - i.saturating_sub(pi) as f32 / dt as f32;
            }
        }
        self.cpu_prev = Some((i, t));
    }

    fn render(&mut self) { self.render_from(None); }

    fn render_from(&mut self, old: Option<Vec<u8>>) {
        if self.paused || self.cfg.tiles.is_empty() {
            return;
        }
        if self.glass.is_none() {
            self.build_glass();
        }
        // one snapshot of everything the tiles show; the frame is redrawn only when it changes
        let need = |k: &str| self.cfg.tiles.iter().any(|t| t.kind == k);
        let (traffic,storage) = (need("traffic"), need("storage"));
        let (n_bat, n_sys, n_media, n_ai, n_notes, n_tasks) =
            (need("battery"), need("system"), need("now_playing"), need("ai_usage"), need("notes"), need("tasks"));
        let t = unsafe { GetLocalTime() };
        let mut key = format!("{}",self.glass.is_some());
        if need("clock") || need("digital_clock") {
            key+=&format!(" {}:{}",t.wHour,t.wMinute);
        }
        let calendar=need("month") || need("date");
        if calendar || need("countdown") || need("digital_clock") {
            key+=&format!(" day={}-{}-{}",t.wYear,t.wMonth,t.wDay);
        }
        key += &format!(" {:?} {}", crate::i18n::lang(), gfx::ui_face());
        let power = if n_bat { power() } else { None };
        key += &format!(" {power:?}");
        let (mut mem, mut dsk) = (0.0, 0.0);
        if n_sys {
            self.sample_cpu();
            (mem, dsk) = (memory(), disk());
            key += &format!(" {:.0} {:.0} {:.0}", self.cpu * 100.0, mem * 100.0, dsk * 100.0);
        }
        let (media, mgen) = if n_media { widget_data::media(true) } else { (None, 0) };
        key += &format!(" m{mgen}");
        let ai = if n_ai { crate::ai_usage::summary() } else { None };
        if n_ai {
            key += &format!(" a{}", crate::ai_usage::generation());
        }
        let (notes, nstamp) = if n_notes { widget_data::notes() } else { (Arc::new(String::new()), 0) };
        let (tasks, tstamp) = if n_tasks { widget_data::tasks() } else { (Vec::new(), 0) };
        key += &format!(" n{nstamp} t{tstamp}");
        let mut weather = Vec::with_capacity(self.cfg.tiles.len());
        for tile in &self.cfg.tiles {
            if tile.kind == "weather" {
                let (w, g) = widget_data::weather(&tile.text);
                key += &format!(" w{g}");
                weather.push(w);
            } else {
                weather.push(None);
            }
        }
        if traffic {
            self.rate = widget_data::readout(true).0;
            key += &format!(" {:?}",self.rate);
        }
        if storage {
            self.disks = widget_data::readout(false).1;
            for &(id,free,total) in &self.disks { key += &format!(" {id} {} {total}",free>>24); }
        }
        if key == self.shown {
            return;
        }
        if calendar &&
            self.shown.split_whitespace().find(|s|s.starts_with("day=")) != key.split_whitespace().find(|s|s.starts_with("day=")) {
            self.festive = crate::config::Config::load().festive(); // a new day
        }
        self.shown = key;
        let d = Data { t, power, cpu: self.cpu, mem, dsk, media, ai, notes, tasks, weather };
        let Some(mut pm) = self.draw_all(&d) else { self.shown.clear(); return };
        if self.deck.len() > 1 {
            let (x,y,w,h) = self.rects[0];
            let u = self.u();
            let spacing = (7.*u).min((h-48.*u)/self.deck.len() as f32);
            for (i,(idx,_)) in self.deck.iter().enumerate() {
                let cy = y+h*0.5+(i as f32-(self.deck.len()-1) as f32*0.5)*spacing;
                dot(&mut pm,x+w-6.*u,cy,2.3*u,(0,0,0),60);
                dot(&mut pm,x+w-6.*u,cy,1.8*u,WHITE,if *idx==self.index {245} else {85});
            }
        }
        let sky = d.weather.first().and_then(Option::as_ref).and_then(|v| v.as_ref().ok())
            .map(|wx| {self.wind=wx.wind_x;
                        self.snowfall=crate::snow::snow_density(wx.code,wx.precip);
                        self.ambient=crate::snow::ambient(wx.day,wx.dusk);
                        self.rain=rain_strength(wx.code,wx.precip); widget_data::describe(wx.code).1})
            .filter(|p| matches!(p, 1..=6) && !REDUCED.with(|e| e.get()) && !EDITING.with(|e| e.get()));
        if EDITING.with(|e| e.get()) {
            let (x,y,w,h) = self.rects[0];
            let u = self.u();
            if let Some(border) = gfx::rrect(x,y,w,h,RADIUS*u) {
                pm.stroke_path(&border, &paint(WHITE,175), &Stroke { width:1.5*u, ..Default::default() }, Transform::identity(), None);
            }
            let (cx,cy) = (x+10.*u, y+10.*u);
            dot(&mut pm,cx,cy,11.*u,(236,239,245),250);
            line(&mut pm,cx-5.*u,cy,cx+5.*u,cy,2.*u,(33,36,42),255);
        }

        if let (Some(light),Some(glass),Some(&rect))=(&mut self.light,&self.glass,self.rects.first()) {
            light.foreground=Some(pm);
            pm=glass.clone();
            light.paint(pm.data_mut(),glass,rect,self.s*self.cfg.scale);
        }
        if self.surface.as_ref().is_none_or(|sf| (sf.w, sf.h) != self.size) {
            self.surface = Surface::new(self.size.0, self.size.1);
        }
        if let Some(sf) = self.surface.as_mut() {
            self.blend = old.filter(|v| v.len()==pm.data().len())
                .map(|from| (std::time::Instant::now(),from,pm.clone()));
            if self.blend.is_none() {
                sf.bytes().copy_from_slice(pm.data());
                sf.present(self.hwnd,self.pos.0,self.pos.1);
            }
            self.schedule();
        } else { self.shown.clear(); }
        unsafe {
            // UpdateLayeredWindow owns the presented content. Static tiles can
            // release the staging DIB until the next actual content change.
            if self.light.is_none() && sky.is_none() && self.deck.len()<2 { self.surface=None; }
            let previous = self.sky.take();
            if previous.is_some() { let _ = KillTimer(self.hwnd, TIMER_SKY); }
            if let Some(pic) = sky {
                let start = previous.filter(|p| p.1==pic).map_or_else(std::time::Instant::now,|p| p.2);
                self.sky_check=std::time::Instant::now();
                self.sky = Some((pm, pic, start, true));
                SetTimer(self.hwnd, TIMER_SKY, sky_period(pic,true), None);
            }
            let after = if RAISED.with(|r| r.get()) { HWND_TOPMOST } else { HWND_BOTTOM };
            let _ = SetWindowPos(self.hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    fn window_at(&self, point:POINT) -> HWND {
        PROBE_CARD.with(|slot| {
            let prev=slot.replace(Some((self.hwnd,self.card())));
            let found=unsafe { WindowFromPoint(point) };
            slot.set(prev);
            found
        })
    }

    fn sky_visible(&mut self) -> bool {
        let r=self.card();
        let (cx,cy)=((r.left+r.right)/2,(r.top+r.bottom)/2);
        let edge=(3.*self.u()).ceil() as i32;
        let corner=(12.*self.u()).ceil() as i32;
        // The centre can be behind a narrow window. Try the last visible
        // point first so steady partial exposure costs one hit test per frame.
        let points=[
            (cx,cy),(r.left+edge,cy),(r.right-edge,cy),
            (cx,r.top+edge),(cx,r.bottom-edge),
            (r.left+corner,r.top+corner),(r.right-corner,r.top+corner),
            (r.left+corner,r.bottom-corner),(r.right-corner,r.bottom-corner)
        ];
        for n in 0..points.len() {
            let i=(n+self.sky_probe)%points.len();
            let (x,y)=points[i];
            if self.window_at(POINT{x,y})==self.hwnd {
                self.sky_probe=i;
                return true;
            }
        }
        false
    }

    // Called from the existing Dock refresh, independently of the card timer.
    fn check_sky(&mut self) {
        if self.paused || self.sky.is_none() || self.sky_check.elapsed().as_millis()<1200 {return;}
        if self.dragging {
            if unsafe {windows::Win32::UI::Input::KeyboardAndMouse::GetCapture()}==self.hwnd {return;}
            self.end_drag();
        }
        if self.blend.is_some() { self.transition(true); }
        if self.light.as_ref().is_some_and(|l|l.ticking) { self.finish_light(); }
        // Hidden cards intentionally shed their staging surface. Avoid a
        // full text/glass render when a delayed timer wakes that state.
        if self.surface.as_ref().is_some_and(|s|(s.w,s.h)!=self.size) {
            self.shown.clear();
            self.render();
            return;
        }
        self.animate_sky(false);
        if let Some((_,pic,_,visible))=&self.sky {
            let period=sky_period(*pic,*visible);
            unsafe { SetTimer(self.hwnd,TIMER_SKY,period,None); }
        }
    }

    // Reuse the rendered card, including text and shadows. No network, font or blur work per frame.
    fn animate_sky(&mut self, pointer_frame:bool) {
        if self.paused || self.blend.is_some() || self.sky.is_none() || self.dragging { return; }
        self.sky_check=std::time::Instant::now();
        let visible = pointer_frame || self.sky_visible();
        if let Some((_,pic,_,was_visible)) = &mut self.sky {
            if visible != *was_visible {
                unsafe { SetTimer(self.hwnd, TIMER_SKY, sky_period(*pic,visible), None); }
                *was_visible = visible;
            }
        }
        if !visible {
            // Keep the composited image and the original sky clock. The DIB is
            // only a staging copy, except when a stack needs a transition source.
            if self.deck.len() < 2 && self.light.is_none() { self.surface = None; }
            return;
        }
        if self.surface.is_none() { self.surface = Surface::new(self.size.0,self.size.1); }
        let u = self.u();
        let (x,y,w,h) = self.rects[0];
        let Some((image,pic,start,_)) = &self.sky else { return };
        let Some(sf) = self.surface.as_mut() else { return };
        if sf.bytes().len() != image.data().len() { return; }
        if let (Some(light),Some(plate))=(&self.light,&self.glass) {
            light.paint(sf.bytes(),plate,(x,y,w,h),u);
        } else {sf.bytes().copy_from_slice(image.data());}
        let mut pm = sf.pixmap();
        let snow = *pic == 5;
        let seconds = start.elapsed().as_secs_f64();
        let time = seconds as f32;

        // Drift soft banks through the sky. Only four small gradients, no per-frame blur.
        if *pic!=5 {
            for i in 0..4 {
                let phase = i as f32*1.9 + time*(0.08+0.04*i as f32)*(0.55+self.wind.abs());
                let dx = phase.sin()*0.14 * if self.wind<0. {-1.} else {1.};
                let cx = x+w*(0.5 + 0.16*(i as f32-1.5) + dx);
                let cy = y+h*(if *pic==3 {0.56} else {0.29}) + h*0.06*phase.cos();
                let rx = w*0.26;
                let ry = h*0.105;
                let stride=pm.width() as usize;
                let height=pm.height() as usize;
                let data=pm.data_mut();
                let a=self.ambient*(if *pic==3 {0.095} else {0.048})
                    + if *pic==6 && i==1 {0.19*crate::snow::lightning()} else {0.};
                for j in (cy-ry) as usize..((cy+ry) as usize).min(height) {
                    let row=1.-((j as f32-cy)/ry).powi(2);
                    for k in ((cx-rx).max(x+8.*u) as usize)..((cx+rx).min(x+w-8.*u) as usize).min(stride) {
                        let f=(row-((k as f32-cx)/rx).powi(2)).max(0.).powi(2)*a;
                        let offset=(j*stride+k)*4;
                        let alpha=data[offset+3] as f32;
                        for c in &mut data[offset..offset+3] { *c+=((alpha-*c as f32)*f) as u8; }
                    }
                }
            }
        }
        if snow { for i in 0..((w/u/8.*self.snowfall).round() as u32).min(80) {
            let key = (i+1).wrapping_mul(1566083941);
            let depth = rain_noise(key).powi(2);
            let clock = seconds*(0.095 + depth as f64*0.14) + rain_noise(key^17) as f64;
            let cycle = key^(clock.floor() as u32).wrapping_mul(3571);
            let t = clock.fract() as f32;
            let phase = rain_noise(cycle^9)*2.*PI + t*(4.+rain_noise(key^33)*6.);
            // Nearby flakes share slow gusts, but settle at different speeds.
            let gust=(seconds*0.86+rain_noise(cycle^43) as f64*1.4).sin() as f32;
            let drift = phase.sin()*(2.+3.*depth) + (t-0.5)*self.wind*20.
                + gust*(1.4+2.7*depth)*(t*PI).sin();
            let xx = x + 24.*u + (w-48.*u)*rain_noise(cycle^43) + drift*u;
            let yy = y + 12.*u + (h-24.*u)*t;
            let opacity = self.ambient*(t*PI).sin() * (0.30 + depth*0.51);
            crate::snow::snow_crystal(&mut pm, (xx,yy), (0.76+depth*1.26)*u, opacity, phase);
        }} else if matches!(*pic,4|6) {
            card_rain(&mut pm,(x,y,w,h),u,seconds,self.wind,self.rain);
        }
        sf.present(self.hwnd,self.pos.0,self.pos.1);
    }

    /// The glass with every tile drawn on it, and the click spots noted.
    fn draw_all(&mut self, d: &Data) -> Option<Pixmap> {
        let mut pm = if self.light.is_some() { Pixmap::new(self.size.0,self.size.1)? }
            else { self.glass.clone()? };
        self.spots.clear();
        let vivid = self.cfg.glass == "vivid";
        for i in 0..self.cfg.tiles.len() {
            let r = self.rects[i];
            if vivid && self.cfg.tiles[i].kind != "weather" {
                // Vivid: every tile is a card of its own colour (weather picks the sky's)
                let (c0, c1) = Self::vivid_ends(self.cfg.tiles[i].color());
                let _ = self.scene_card(&mut pm, r, c0, c1);
            }
            match self.cfg.tiles[i].kind.as_str() {
                "clock" => self.draw_clock(&mut pm, i, r, d),
                "digital_clock" => self.draw_digital(&mut pm, i, r, d),
                "date" => self.draw_date(&mut pm, i, r, d),
                "month" => {
                    let pad = 14.0 * self.u();
                    self.month_grid(&mut pm, i, (r.0 + pad, r.1 + pad, r.2 - 2.0 * pad, r.3 - 2.0 * pad), d, true);
                }
                "battery" => self.draw_battery(&mut pm, i, r, d),
                "system" => self.draw_system(&mut pm, i, r, d),
                "storage" | "traffic" => self.draw_readout(&mut pm,i,r),
                "countdown" => self.draw_countdown(&mut pm, i, r, d),
                "now_playing" => self.draw_media(&mut pm, i, r, d),
                "ai_usage" => self.draw_ai(&mut pm, i, r, d),
                "notes" => self.draw_notes(&mut pm, i, r, d),
                "tasks" => self.draw_tasks(&mut pm, i, r, d),
                "weather" => self.draw_weather(&mut pm, i, r, d),
                _ => {}
            }
        }

        Some(pm)
    }

    /// How much bigger than a small tile this one is (2.1 for a large tile; wide tiles keep 1).
    fn k(&self, r: (f32, f32, f32, f32)) -> f32 {
        r.2.min(r.3) / (TILE * self.u())
    }

    fn wide(r: (f32, f32, f32, f32)) -> bool {
        r.2 > r.3 * 1.5
    }

    /// The tile's accent for text and marks; white on a Vivid card, which is that colour already.
    fn accent(&self, i: usize) -> Rgb {
        if self.cfg.glass == "vivid" {
            WHITE
        } else {
            self.cfg.tiles[i].color()
        }
    }

    /// A Vivid card's two gradient ends for a tile colour, darker for light colours so white type reads.
    fn vivid_ends(c: Rgb) -> (Rgb, Rgb) {
        let lum = (0.2126 * c.0 as f32 + 0.7152 * c.1 as f32 + 0.0722 * c.2 as f32) / 255.0;
        let k = if lum > 0.55 { -0.3 } else { 0.0 };
        (Self::shade(c, if k < 0.0 { k * 0.5 } else { 0.16 }), Self::shade(c, -0.45 + k * 0.5))
    }

    fn draw_clock(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let side = w.min(h);
        let dia = side * 146.0 / 164.0;
        let c = if Self::wide(r) { (x + h / 2.0, y + h / 2.0) } else { (x + w / 2.0, y + h / 2.0) };
        if let Some(fi) = self.face(dia.round() as u32) {
            let face = &self.faces[fi].1;
            pm.draw_pixmap((c.0 - dia / 2.0).round() as i32, (c.1 - dia / 2.0).round() as i32, face.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
        let rr = dia / 2.0;
        let k = dia / (140.0 * u);
        let t = d.t;
        let mins = t.wMinute as f32 + t.wSecond as f32 / 60.0;
        let hours = (t.wHour % 12) as f32 + mins / 60.0;
        let dark = (0x1C, 0x1C, 0x1E);
        Self::hand(pm, c, hours / 12.0 * 2.0 * PI, rr * 0.5, 4.5 * u * k, dark);
        Self::hand(pm, c, mins / 60.0 * 2.0 * PI, rr * 0.70, 3.1 * u * k, dark);
        ring(pm,c.0,c.1,rr-1.5*u,1.2*u,(255,255,255),210);
        dot(pm, c.0, c.1, 3.6 * u * k, (255,128,23), 0xFF);
        dot(pm,c.0,c.1,1.6*u*k,WHITE,255);
        if Self::wide(r) {
            // beside the dial: the day, the time and the date
            let tx = x + h + 4.0 * u;
            let tw = w - h - 20.0 * u;
            self.text(pm, tr(DAYS[t.wDayOfWeek as usize % 7]), 12.0, 700, self.accent(i), 0xFF, tx, y + 34.0 * u, 0);
            self.text_fit(pm, &crate::i18n::hm(t.wHour, t.wMinute), 44.0, 300, WHITE, 0xFF, tx - 2.0 * u, y + 52.0 * u, 0, tw);
            let date = if crate::i18n::lang() == crate::i18n::Lang::ZhCn { format!("{}月{}日", t.wMonth, t.wDay) } else { format!("{} {}", t.wDay, tr(MONTHS[(t.wMonth as usize + 11) % 12])) };
            self.text_fit(pm, &date, 13.0, 600, WHITE, 0xB0, tx, y + h - 48.0 * u, 0, tw);
        }
    }

    fn draw_digital(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let k = self.k(r);
        let pad = 16.0 * u * k.sqrt();
        let t = d.t;
        let big = if Self::wide(r) { 64.0 } else { 46.0 * k };
        self.text(pm, tr(DAYS[t.wDayOfWeek as usize % 7]), 12.0 * k.sqrt(), 700, self.accent(i), 0xFF, x + pad, y + pad, 0);
        let time = crate::i18n::hm(t.wHour, t.wMinute);
        // Scale a wide time such as 22:58 to fit instead of ellipsizing digits.
        let room=w-2.*pad;
        let mut big=big;
        while big>20. && self.text_w(&time,big,300)>room { big-=0.5; }
        let ty = if Self::wide(r) { y + (h - self.line_h(big, 300)) / 2.0 } else { y + pad + 24.0 * u * k };
        self.text(pm, &time, big, 300, WHITE, 0xFF, x + pad - 2.0 * u, ty, 0);
        let date = if crate::i18n::lang() == crate::i18n::Lang::ZhCn { format!("{}月{}日", t.wMonth, t.wDay) } else { format!("{} {}", t.wDay, tr(MONTHS[(t.wMonth as usize + 11) % 12])) };
        self.text(pm, &date, 13.0 * k.sqrt(), 600, WHITE, 0xB0, x + pad, y + h - pad - 18.0 * u * k.sqrt(), 0);
    }

    fn draw_date(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let pad = 16.0 * u;
        let t = d.t;
        let acc = self.accent(i);
        let month = if crate::i18n::lang() == crate::i18n::Lang::ZhCn { format!("{}年{}月", t.wYear, t.wMonth) } else { format!("{} {}", tr(MONTHS[(t.wMonth as usize + 11) % 12]), t.wYear) };
        if Self::wide(r) || self.k(r) > 1.5 {
            // the day on the left (or on top), the month beside (or under) it
            let wide = Self::wide(r);
            let (lw, lh) = if wide { (h, h) } else { (w, h * 0.34) };
            self.text(pm, tr(DAYS[t.wDayOfWeek as usize % 7]), 12.0, 700, acc, 0xFF, x + pad, y + pad, 0);
            self.text(pm, &t.wDay.to_string(), 58.0, 300, WHITE, 0xFF, x + pad - 3.0 * u, y + pad + 12.0 * u, 0);
            if wide {
                self.text_fit(pm, &month, 13.0, 600, WHITE, 0xB0, x + pad, y + lh - pad - 18.0 * u, 0, lw - 2.0 * pad);
                self.month_grid(pm, i, (x + lw - 4.0 * u, y + 12.0 * u, w - lw - 8.0 * u, h - 24.0 * u), d, false);
            } else {
                self.text(pm, &month, 13.0, 600, WHITE, 0xB0, x + w - pad, y + pad + 2.0 * u, 2);
                self.month_grid(pm, i, (x + pad, y + lh, w - 2.0 * pad, h - lh - pad), d, false);
            }
            return;
        }
        let mid=x+w*0.5;
        self.text_fit(pm,tr(DAYS[t.wDayOfWeek as usize%7]),15.,700,(255,102,91),255,mid,y+pad-2.*u,1,w-2.*pad);
        self.text(pm,&t.wDay.to_string(),76.,400,WHITE,255,mid,y+30.*u,1);
        self.text_fit(pm,&month,13.,500,WHITE,213,mid,y+h-pad-18.*u,1,w-2.*pad);
    }

    /// This month as a grid in a rect (px), today ringed in the accent; with a title row when asked.
    fn month_grid(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data, title: bool) {
        let (x, mut y, w, mut h) = r;
        let u = self.u();
        let (yy, mm, dd) = (d.t.wYear as i32, d.t.wMonth as i32, d.t.wDay as i32);
        let acc = self.accent(i);
        let cw = w / 7.0;
        let rows = 7.0; // weekday heads + up to 6 weeks
        let rh = (h - if title { 20.0 * u } else { 0.0 }) / rows;
        let fs = ((rh.min(cw) * 0.52) / u).clamp(7.5, 20.0);
        if title {
            self.text(pm, &tr(MONTHS[(mm - 1) as usize]).to_uppercase(), (fs * 1.05).max(11.0), 700, acc, 0xFF, x + 2.0 * u, y, 0);
            y += 20.0 * u;
            h -= 20.0 * u;
        }
        let _ = h;
        let fh = self.line_h(fs, 600);
        let heads = if crate::i18n::lang() == crate::i18n::Lang::ZhCn { ["日", "一", "二", "三", "四", "五", "六"] } else { ["S", "M", "T", "W", "T", "F", "S"] };
        for (c, l) in heads.iter().enumerate() {
            self.text(pm, l, fs * 0.9, 600, WHITE, 0x70, x + cw * (c as f32 + 0.5), y + (rh - fh) / 2.0, 1);
        }
        let first = weekday(yy, mm, 1);
        let n = days_in(yy, mm);
        for day in 1..=n {
            let cell = first + day as usize - 1;
            let (c, row) = (cell % 7, cell / 7 + 1);
            let (cx, cy) = (x + cw * (c as f32 + 0.5), y + rh * (row as f32 + 0.5));
            let today = day == dd;
            let xmas = self.festive && mm == 12 && day == 25;
            if today {
                dot(pm, cx, cy, rh.min(cw) * 0.46, acc, 0xFF);
            } else if xmas {
                ring(pm, cx, cy, rh.min(cw) * 0.44, 1.5 * u, RED, 0xFF);
            }
            let a = if today { 0xFF } else if c == 0 || c == 6 { 0x98 } else { 0xE6 };
            self.text(pm, &day.to_string(), fs, if today { 700 } else { 500 }, WHITE, a, cx, cy - fh / 2.0, 1);
        }
    }

    fn draw_battery(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let k = self.k(r);
        let pad = 16.0 * u;
        let (label, pct, v, colr) = match d.power {
            Some((p, ac, charging)) => {
                let colr = if charging || ac { self.accent(i) } else if p <= 20 { RED } else if p <= 40 { YELLOW } else { self.accent(i) };
                (if charging { "Charging" } else if ac { "Plugged In" } else { "Battery" }, format!("{p}%"), p as f32 / 100.0, colr)
            }
            None => ("AC Power", "—".to_string(), 0.0, GREEN),
        };
        if Self::wide(r) {
            let c = (x + h / 2.0, y + h / 2.0);
            Self::gauge(pm, c, 48.0 * u, 10.0 * u, v, colr);
            dot(pm, c.0, c.1, 4.0 * u, colr, if d.power.is_some_and(|p| p.1) { 0xFF } else { 0 });
            let tx = x + h + 4.0 * u;
            self.text(pm, &pct, 40.0, 300, WHITE, 0xFF, tx, y + 40.0 * u, 0);
            self.text_fit(pm, tr(label), 14.0, 600, WHITE, 0xB8, tx, y + 96.0 * u, 0, w - h - pad);
            return;
        }
        let c = (x + w / 2.0, y + h / 2.0 - 10.0 * u * k);
        Self::gauge(pm, c, 44.0 * u * k, 9.0 * u * k, v, colr);
        let fh = self.line_h(24.0 * k, 600);
        self.text(pm, &pct, 24.0 * k, 600, WHITE, 0xFF, c.0, c.1 - fh / 2.0, 1);
        self.text(pm, tr(label), 12.5 * k.sqrt(), 600, WHITE, 0xB0, c.0, y + h - pad * k.sqrt() - 16.0 * u * k.sqrt(), 1);
    }

    fn draw_readout(&self, pm:&mut Pixmap, i:usize, r:(f32,f32,f32,f32)) {
        let (x,y,w,h) = r;
        let u = self.u();
        let k = self.k(r).sqrt();
        let p = 15.*u*k;
        let bw = w-2.*p;
        let net = self.cfg.tiles[i].kind == "traffic";
        self.text(pm,tr(if net {"Network Speed"} else {"Volumes"}),13.*k,700,WHITE,245,x+p,y+p,0);
        if net {
            let across = Self::wide(r);
            let cell = if across {bw/2.} else {bw};
            for (n,(title,color)) in [("Incoming",BLUE),("Outgoing",PURPLE)].into_iter().enumerate() {
                let left = x+p+if across {cell*n as f32} else {0.};
                let top = y+p+if across {45.*u} else {26.*k*u+n as f32*(h-2.*p-26.*u*k)*0.5};
                let value = self.rate.map(|v| {
                    let mut speed = v[n] as f64;
                    let mut unit = "B/s";
                    for suffix in ["KB/s","MB/s","GB/s"] {
                        if speed<1000. {break;}
                        speed/=1000.;
                        unit=suffix;
                    }
                    if speed>=100. {format!("{speed:.0} {unit}")} else {format!("{speed:.1} {unit}")}
                }).unwrap_or_else(||"—".into());
                dot(pm,left+4.*u*k,top+8.*u*k,3.5*u*k,color,255);
                self.text(pm,tr(title),11.5*k,600,WHITE,195,left+13.*u*k,top,0);
                self.text_fit(pm,&value,20.*k,600,WHITE,255,left,top+17.*u*k,0,cell-4.*u);
            }
        } else {
            let limit = if h>250.*u {5} else {3};
            let count = self.disks.len().min(limit);
            if count==0 { self.text(pm,"—",20.,600,WHITE,180,x+w/2.,y+h/2.,1); return; }
            let step = (h-2.*p-24.*u*k)/count as f32;
            if self.disks.len()>limit {
                self.text(pm,&format!("+{}",self.disks.len()-limit),12.*k,600,WHITE,200,x+w-p,y+p,2);
            }
            for (j,&(drive,free,total)) in self.disks.iter().take(count).enumerate() {
                let top = y+p+24.*u*k+step*j as f32+(step-32.*u*k).max(0.)*0.5;
                let used = total.saturating_sub(free);
                let ratio = used as f32/total as f32;
                let label = if bw>200.*u {format!("{:.1} / {:.0} GB",used as f64/1e9,total as f64/1e9)}
                    else {format!("{:.0}%",100.*ratio)};
                self.text(pm,&format!("{drive}:"),12.*k,700,WHITE,245,x+p,top,0);
                self.text(pm,&label,11.5*k,500,WHITE,220,x+w-p,top,2);
                let by=top+19.*u*k;
                let bh=6.*u*k;
                fill_rr(pm,x+p,by,bw,bh,bh/2.,WHITE,46);
                if used>0 { fill_rr(pm,x+p,by,(bw*ratio).max(bh),bh,bh/2.,
                    if ratio>0.9 {ORANGE} else {self.accent(i)},255); }
            }
        }
    }

    fn draw_system(&mut self, pm: &mut Pixmap, _i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let pad = 16.0 * u;
        let rows = [("CPU", d.cpu, BLUE), ("Memory", d.mem, PURPLE), ("Disk C:", d.dsk, ORANGE)];
        if Self::wide(r) {
            // three rings side by side
            let cw = (w - 2.0 * pad) / 3.0;
            let rr = ((h - 64.0 * u) / 2.0).min(cw / 2.0 - 8.0 * u);
            for (n, (name, v, colr)) in rows.iter().enumerate() {
                let c = (x + pad + cw * (n as f32 + 0.5), y + pad + 8.0 * u + rr);
                Self::gauge(pm, c, rr, 8.0 * u, *v, *colr);
                let fh = self.line_h(17.0, 600);
                self.text(pm, &format!("{:.0}%", v.clamp(0.0, 1.0) * 100.0), 17.0, 600, WHITE, 0xFF, c.0, c.1 - fh / 2.0, 1);
                self.text(pm, tr(name), 12.0, 600, WHITE, 0xB8, c.0, y + h - pad - 16.0 * u, 1);
            }
            return;
        }
        let k = self.k(r).sqrt();
        self.text(pm, tr("System"), 13.0 * k, 700, WHITE, 0xF0, x + pad, y + pad - 2.0 * u, 0);
        let bw = w - 2.0 * pad;
        let step = (h - 2.0 * pad - 26.0 * u * k) / 3.0;
        let mut ry = y + pad + 26.0 * u * k;
        for (name, v, colr) in rows {
            let v = v.clamp(0.0, 1.0);
            self.text(pm, tr(name), 11.5 * k, 600, WHITE, 0xC0, x + pad, ry, 0);
            self.text(pm, &format!("{:.0}%", v * 100.0), 11.5 * k, 600, WHITE, 0xF0, x + w - pad, ry, 2);
            let by = ry + 18.0 * u * k;
            let bh = 5.0 * u * k;
            fill_rr(pm, x + pad, by, bw, bh, bh / 2.0, WHITE, 0x34);
            if v>0. {
                fill_rr(pm,x+pad,by,bw*v,bh,(bw*v).min(bh)*0.5,colr,0xFF);
            }
            ry += step;
        }
    }

    fn draw_countdown(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let k = self.k(r);
        let pad = 16.0 * u * k.sqrt();
        let tile = &self.cfg.tiles[i];
        let today = (d.t.wYear as i32, d.t.wMonth as i32, d.t.wDay as i32);
        let label = if tile.text.trim().is_empty() {
            if tile.date.trim().is_empty() { tr("Christmas").to_string() } else { tr("Countdown").to_string() }
        } else {
            tile.text.trim().to_string()
        };
        let acc = self.accent(i);
        let Some((ty, tm, td)) = countdown_target(&tile.date, today) else {
            self.text_fit(pm, &label.to_uppercase(), 12.0, 700, acc, 0xFF, x + pad, y + pad, 0, w - 2.0 * pad);
            for (n, l) in self.wrap(tr("Set a date in Edit Widgets"), 13.0, 500, w - 2.0 * pad, 3).iter().enumerate() {
                self.text(pm, l, 13.0, 500, WHITE, 0xC0, x + pad, y + pad + (26.0 + 18.0 * n as f32) * u, 0);
            }
            return;
        };
        let days = civil(ty, tm, td) - civil(today.0, today.1, today.2);
        let (num, unit) = match days {
            0 => (tr("Today").to_string(), String::new()),
            1 => ("1".into(), tr("day to go").to_string()),
            -1 => ("1".into(), tr("day ago").to_string()),
            n if n > 0 => (n.to_string(), tr("days to go").to_string()),
            n => ((-n).to_string(), tr("days ago").to_string()),
        };
        let when = if crate::i18n::lang() == crate::i18n::Lang::ZhCn { format!("{ty}年{tm}月{td}日") } else { format!("{td} {} {ty}", tr(MONTHS[(tm - 1) as usize])) };
        if Self::wide(r) {
            let nw = self.text(pm, &num, 64.0, 300, WHITE, 0xFF, x + pad - 2.0 * u, y + (h - self.line_h(64.0, 300)) / 2.0 - 6.0 * u, 0);
            let tx = x + pad + nw + 16.0 * u;
            let tw = w - (tx - x) - pad;
            self.text_fit(pm, &label.to_uppercase(), 12.0, 700, acc, 0xFF, tx, y + 44.0 * u, 0, tw);
            self.text_fit(pm, &unit, 15.0, 600, WHITE, 0xF0, tx, y + 64.0 * u, 0, tw);
            self.text_fit(pm, &when, 12.5, 500, WHITE, 0xA0, tx, y + 88.0 * u, 0, tw);
            return;
        }
        self.text_fit(pm, &label.to_uppercase(), 12.0 * k.sqrt(), 700, acc, 0xFF, x + pad, y + pad, 0, w - 2.0 * pad);
        let big = if days == 0 { 34.0 } else { 58.0 } * k;
        self.text_fit(pm, &num, big, 300, WHITE, 0xFF, x + pad - 3.0 * u, y + pad + 12.0 * u * k, 0, w - 2.0 * pad);
        let fk = k.sqrt();
        self.text_fit(pm, &unit, 13.0 * fk, 600, WHITE, 0xD8, x + pad, y + h - pad - 36.0 * u * fk, 0, w - 2.0 * pad);
        self.text_fit(pm, &when, 12.0 * fk, 500, WHITE, 0x90, x + pad, y + h - pad - 17.0 * u * fk, 0, w - 2.0 * pad);
    }

    /// An image filling a square, cropped to cover it, with round corners.
    fn art(pm: &mut Pixmap, img: &Pixmap, x: f32, y: f32, side: f32, r: f32) {
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let sc = side / iw.min(ih);
        let (ox, oy) = (x - (iw * sc - side) / 2.0, y - (ih * sc - side) / 2.0);
        let tf = Transform::from_row(sc, 0.0, 0.0, sc, ox, oy);
        let shader = Pattern::new(img.as_ref(), SpreadMode::Pad, FilterQuality::Bicubic, 1.0, tf);
        let p = Paint { shader, anti_alias: true, ..Default::default() };
        if let Some(path) = gfx::rrect(x, y, side, side, r) {
            pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
        }
    }

    fn media_button(&mut self, pm: &mut Pixmap, i: usize, which: u8, cx: f32, cy: f32, dip: f32, playing: bool) {
        let g = match which {
            0 => '\u{E892}',
            2 => '\u{E893}',
            _ if playing => '\u{E769}',
            _ => '\u{E768}',
        };
        self.glyph(pm, g, dip, WHITE, 0xF0, cx, cy);
        let hs = 18.0 * self.u();
        self.spots.push(Spot { tile: i, hit: Hit::Media(which), r: (cx - hs, cy - hs, 2.0 * hs, 2.0 * hs) });
    }

    fn draw_media(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let pad = 16.0 * u;
        let acc = self.accent(i);
        let Some(m) = &d.media else {
            self.text(pm, &tr("Now Playing").to_uppercase(), 12.0, 700, acc, 0xFF, x + pad, y + pad, 0);
            self.glyph(pm, '\u{E8D6}', 34.0 * self.k(r).sqrt(), WHITE, 0x60, x + w / 2.0, y + h / 2.0 + 4.0 * u);
            self.text(pm, tr("Not Playing"), 13.0, 600, WHITE, 0x90, x + w / 2.0, y + h - pad - 18.0 * u, 1);
            return;
        };
        let art_or_note = |me: &Self, pm: &mut Pixmap, ax: f32, ay: f32, side: f32| {
            match &m.art {
                Some(img) => Self::art(pm, img, ax, ay, side, side * 0.14),
                None => {
                    fill_rr(pm, ax, ay, side, side, side * 0.14, acc, 0xD0);
                    me.glyph(pm, '\u{E8D6}', side / u * 0.42, WHITE, 0xF0, ax + side / 2.0, ay + side / 2.0);
                }
            }
        };
        if Self::wide(r) {
            let side = h - 2.0 * pad;
            art_or_note(self, pm, x + pad, y + pad, side);
            let tx = x + pad + side + 14.0 * u;
            let tw = x + w - pad - tx;
            self.text_fit(pm, &m.title, 15.0, 700, WHITE, 0xFF, tx, y + pad + 6.0 * u, 0, tw);
            self.text_fit(pm, &m.artist, 13.0, 500, WHITE, 0xB0, tx, y + pad + 28.0 * u, 0, tw);
            let cy = y + h - pad - 20.0 * u;
            if m.can(0){ self.media_button(pm, i, 0, tx + 16.0 * u, cy, 17.0, m.playing); }
            if m.can(1){ self.media_button(pm, i, 1, tx + 60.0 * u, cy, 22.0, m.playing); }
            if m.can(2){ self.media_button(pm, i, 2, tx + 104.0 * u, cy, 17.0, m.playing); }
            return;
        }
        if self.k(r) > 1.5 {
            let side = (w - 2.0 * pad).min(h - 2.0 * pad - 96.0 * u);
            art_or_note(self, pm, x + (w - side) / 2.0, y + pad, side);
            let ty = y + pad + side + 12.0 * u;
            self.text_fit(pm, &m.title, 16.0, 700, WHITE, 0xFF, x + w / 2.0, ty, 1, w - 2.0 * pad);
            self.text_fit(pm, &m.artist, 13.0, 500, WHITE, 0xB0, x + w / 2.0, ty + 22.0 * u, 1, w - 2.0 * pad);
            let cy = y + h - pad - 18.0 * u;
            if m.can(0){ self.media_button(pm, i, 0, x + w / 2.0 - 56.0 * u, cy, 18.0, m.playing); }
            if m.can(1){ self.media_button(pm, i, 1, x + w / 2.0, cy, 24.0, m.playing); }
            if m.can(2){ self.media_button(pm, i, 2, x + w / 2.0 + 56.0 * u, cy, 18.0, m.playing); }
            return;
        }
        let side = 58.0 * u;
        art_or_note(self, pm, x + pad, y + pad, side);
        let (bx, by) = (x + w - pad - 18.0 * u, y + pad + 18.0 * u);
        dot(pm, bx, by, 18.0 * u, WHITE, 0x24);
        if m.can(1){ self.media_button(pm, i, 1, bx, by, 15.0, m.playing); }
        self.text_fit(pm, &m.title, 13.0, 700, WHITE, 0xFF, x + pad, y + h - pad - 38.0 * u, 0, w - 2.0 * pad);
        self.text_fit(pm, &m.artist, 12.0, 500, WHITE, 0xB0, x + pad, y + h - pad - 19.0 * u, 0, w - 2.0 * pad);
    }

    fn draw_ai(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let pad = 16.0 * u;
        let acc = self.accent(i);
        self.text(pm, &tr("AI Usage").to_uppercase(), 12.0, 700, acc, 0xFF, x + pad, y + pad, 0);
        let Some(s) = &d.ai else {
            let msg = tr("Turn on AI usage in the menu bar settings");
            for (n, l) in self.wrap(msg, 13.0, 500, w - 2.0 * pad, 4).iter().enumerate() {
                self.text(pm, l, 13.0, 500, WHITE, 0xC0, x + pad, y + pad + (26.0 + 18.0 * n as f32) * u, 0);
            }
            return;
        };
        // every known limit, the fullest first
        let mut limits: Vec<(String, f64)> = s
            .providers()
            .flat_map(|p| p.limits.iter().map(move |l| (format!("{} {}", p.name, tr(&l.label)), l.used)))
            .collect();
        limits.sort_by(|a, b| b.1.total_cmp(&a.1));
        let level = |v: f64| if v >= 90.0 { RED } else if v >= 70.0 { YELLOW } else { acc };
        let today: u64 = s.providers().map(|p| p.today).sum();
        let ring_at = |me: &mut Self, pm: &mut Pixmap, c: (f32, f32), rr: f32| {
            match limits.first() {
                Some((_, v)) => {
                    Self::gauge(pm, c, rr, 9.0 * u, (*v / 100.0) as f32, level(*v));
                    let fh = me.line_h(22.0, 600);
                    me.text(pm, &format!("{v:.0}%"), 22.0, 600, WHITE, 0xFF, c.0, c.1 - fh / 2.0, 1);
                }
                None => {
                    Self::gauge(pm, c, rr, 9.0 * u, 0.0, acc);
                    let fh = me.line_h(18.0, 600);
                    me.text(pm, &crate::ai_usage::compact(today as f64), 18.0, 600, WHITE, 0xFF, c.0, c.1 - fh / 2.0, 1);
                }
            }
        };
        if Self::wide(r) || self.k(r) > 1.5 {
            let wide = Self::wide(r);
            let rr = 40.0 * u;
            let c = if wide { (x + pad + rr + 4.0 * u, y + h / 2.0 + 8.0 * u) } else { (x + w / 2.0, y + pad + 30.0 * u + rr) };
            ring_at(self, pm, c, rr);
            let (lx, mut ly, lw) = if wide { (c.0 + rr + 22.0 * u, y + pad + 26.0 * u, x + w - pad - (c.0 + rr + 22.0 * u)) } else { (x + pad, c.1 + rr + 24.0 * u, w - 2.0 * pad) };
            let max = ((y + h - pad - ly) / (30.0 * u)).floor().max(0.0) as usize;
            if limits.is_empty() {
                self.text_fit(pm, &crate::i18n::fmt!("{0} {1}", "{1}：{0}", crate::ai_usage::compact(today as f64), tr("tokens today")), 13.0, 600, WHITE, 0xD0, lx, ly, 0, lw);
            }
            for (name, v) in limits.iter().take(max) {
                self.text_fit(pm, name, 11.5, 600, WHITE, 0xC0, lx, ly, 0, lw - 40.0 * u);
                self.text(pm, &format!("{v:.0}%"), 11.5, 600, WHITE, 0xF0, lx + lw, ly, 2);
                let bh = 5.0 * u;
                fill_rr(pm, lx, ly + 18.0 * u, lw, bh, bh / 2.0, WHITE, 0x2C);
                fill_rr(pm, lx, ly + 18.0 * u, (lw * (*v / 100.0).clamp(0.0, 1.0) as f32).max(bh), bh, bh / 2.0, level(*v), 0xFF);
                ly += 30.0 * u;
            }
            return;
        }
        let c = (x + w / 2.0, y + h / 2.0 + 2.0 * u);
        ring_at(self, pm, c, 38.0 * u);
        let label = match limits.first() {
            Some((n, _)) => n.clone(),
            None => tr("tokens today").to_string(),
        };
        self.text_fit(pm, &label, 12.0, 600, WHITE, 0xB0, x + w / 2.0, y + h - pad - 15.0 * u, 1, w - 2.0 * pad);
    }

    fn draw_notes(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let pad = 16.0 * u;
        self.text(pm, tr("Notes"), 13.0, 700, self.accent(i), 0xFF, x + pad, y + pad - 2.0 * u, 0);
        let body = d.notes.trim();
        let lh = 18.5 * u;
        let top = y + pad + 24.0 * u;
        if body.is_empty() {
            self.text(pm, tr("Click to write a note"), 13.0, 500, WHITE, 0x80, x + pad, top, 0);
            return;
        }
        let max = ((y + h - pad - top) / lh).floor().max(1.0) as usize;
        for (n, l) in self.wrap(body, 13.0, 500, w - 2.0 * pad, max).iter().enumerate() {
            self.text(pm, l, 13.0, 500, WHITE, 0xE6, x + pad, top + n as f32 * lh, 0);
        }
    }

    fn draw_tasks(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let pad = 16.0 * u;
        let acc = self.accent(i);
        self.text(pm, tr("Tasks"), 13.0, 700, acc, 0xFF, x + pad, y + pad - 2.0 * u, 0);
        let done = d.tasks.iter().filter(|t| t.0).count();
        if !d.tasks.is_empty() {
            self.text(pm, &format!("{done}/{}", d.tasks.len()), 12.0, 600, WHITE, 0x90, x + w - pad, y + pad - 1.0 * u, 2);
        }
        let rh = 25.0 * u;
        let top = y + pad + 24.0 * u;
        if d.tasks.is_empty() {
            for (n, l) in self.wrap(tr("Click to add tasks"), 13.0, 500, w - 2.0 * pad, 3).iter().enumerate() {
                self.text(pm, l, 13.0, 500, WHITE, 0x80, x + pad, top + n as f32 * 18.0 * u, 0);
            }
            return;
        }
        let fit = ((y + h - pad * 0.6 - top) / rh).floor().max(1.0) as usize;
        let show = if d.tasks.len() > fit { fit - 1 } else { d.tasks.len() };
        let fh = self.line_h(13.0, 500);
        for (n, (ok, text)) in d.tasks.iter().take(show).enumerate() {
            let ry = top + n as f32 * rh;
            let (cx, cy) = (x + pad + 8.0 * u, ry + rh / 2.0 - 2.0 * u);
            if *ok {
                dot(pm, cx, cy, 8.0 * u, acc, 0xFF);
                line(pm, cx - 3.6 * u, cy + 0.2 * u, cx - 1.0 * u, cy + 2.8 * u, 1.8 * u, WHITE, 0xFF);
                line(pm, cx - 1.0 * u, cy + 2.8 * u, cx + 3.8 * u, cy - 2.6 * u, 1.8 * u, WHITE, 0xFF);
            } else {
                ring(pm, cx, cy, 7.4 * u, 1.5 * u, WHITE, 0x90);
            }
            let tx = x + pad + 24.0 * u;
            let tw = self.text_fit(pm, text, 13.0, 500, WHITE, if *ok { 0x78 } else { 0xEE }, tx, cy - fh / 2.0, 0, x + w - pad - tx);
            if *ok {
                line(pm, tx, cy + 0.5 * u, tx + tw, cy + 0.5 * u, 1.0 * u, WHITE, 0x78);
            }
            self.spots.push(Spot { tile: i, hit: Hit::Task(n), r: (x + pad * 0.5, ry, w - pad, rh) });
        }
        if show < d.tasks.len() {
            let ry = top + show as f32 * rh;
            self.text(pm, &if crate::i18n::lang() == crate::i18n::Lang::ZhCn { format!("还有 {} 项", d.tasks.len() - show) } else { format!("+{} {}", d.tasks.len() - show, tr("more")) }, 12.0, 600, WHITE, 0x90, x + pad + 24.0 * u, ry + rh / 2.0 - 2.0 * u - fh / 2.0, 0);
        }
    }

    /// A small weather picture centred at (cx, cy), about sz px across.
    // ------------------------------------------------------------------ the design kit
    // Shared by the remade widgets: a scene card (its own colour instead of glass, for widgets that are a
    // picture of something, like the sky), gloss, soft light, and art with volume rather than flat shapes.

    /// A vertical-ish gradient paint from c0 (top-left) to c1 (bottom-right) over a rect.
    fn grad(r: (f32, f32, f32, f32), c0: Rgb, c1: Rgb) -> Option<Paint<'static>> {
        let mut p = Paint { anti_alias: true, ..Default::default() };
        p.shader = LinearGradient::new(
            Point::from_xy(r.0, r.1),
            Point::from_xy(r.0 + r.2 * 0.35, r.1 + r.3),
            vec![GradientStop::new(0.0, col(c0, 0xFF)), GradientStop::new(1.0, col(c1, 0xFF))],
            SpreadMode::Pad,
            Transform::identity(),
        )?;
        Some(p)
    }

    /// Soft round light: \`c\` at \`a\` in the centre, gone at radius \`rad\`.
    fn glow(pm: &mut Pixmap, clip: &tiny_skia::Path, cx: f32, cy: f32, rad: f32, c: Rgb, a: u8) {
        let mut p = Paint { anti_alias: true, ..Default::default() };
        if let Some(sh) = RadialGradient::new(
            Point::from_xy(cx, cy),
            Point::from_xy(cx, cy),
            rad,
            vec![GradientStop::new(0.0, col(c, a)), GradientStop::new(0.45, col(c, a / 3)), GradientStop::new(1.0, col(c, 0))],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            p.shader = sh;
            pm.fill_path(clip, &p, FillRule::Winding, Transform::identity(), None);
        }
    }

    /// A scene card over the tile's glass: gradient body, light from the top, a fine top-lit rim.
    fn scene_card(&self, pm: &mut Pixmap, r: (f32, f32, f32, f32), c0: Rgb, c1: Rgb) -> Option<tiny_skia::Path> {
        let u = self.u();
        let body = gfx::rrect(r.0, r.1, r.2, r.3, RADIUS * u)?;
        pm.fill_path(&body, &Self::grad(r, c0, c1)?, FillRule::Winding, Transform::identity(), None);
        let mut gloss = Paint { anti_alias: true, ..Default::default() };
        gloss.shader = LinearGradient::new(
            Point::from_xy(0.0, r.1),
            Point::from_xy(0.0, r.1 + r.3),
            vec![
                GradientStop::new(0.0, col(WHITE, 0x2A)),
                GradientStop::new(0.38, col(WHITE, 0x00)),
                GradientStop::new(0.8, col((0, 0, 0), 0x00)),
                GradientStop::new(1.0, col((0, 0, 0), 0x22)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        )?;
        pm.fill_path(&body, &gloss, FillRule::Winding, Transform::identity(), None);
        let mut rim = Paint { anti_alias: true, ..Default::default() };
        rim.shader = LinearGradient::new(
            Point::from_xy(0.0, r.1),
            Point::from_xy(0.0, r.1 + r.3),
            vec![GradientStop::new(0.0, col(WHITE, 0x70)), GradientStop::new(0.35, col(WHITE, 0x14)), GradientStop::new(1.0, col(WHITE, 0x26))],
            SpreadMode::Pad,
            Transform::identity(),
        )?;
        pm.stroke_path(&body, &rim, &Stroke { width: (u * 0.9).max(1.0), ..Default::default() }, Transform::identity(), None);
        Some(body)
    }

    /// `c` lighter (k > 0, towards white) or darker (k < 0, towards black).
    fn shade(c: Rgb, k: f32) -> Rgb {
        let f = |v: u8| if k >= 0.0 { v as f32 + (255.0 - v as f32) * k } else { v as f32 * (1.0 + k) };
        (f(c.0).round() as u8, f(c.1).round() as u8, f(c.2).round() as u8)
    }

    /// The sky for a weather code: (top-left, bottom-right, light colour).
    fn sky(pic: u8, day: bool) -> (Rgb, Rgb, Rgb) {
        match (pic, day) {
            (0, true) => ((0x5C, 0xB4, 0xFF), (0x1F, 0x67, 0xE0), (0xFF, 0xE2, 0x8A)),
            (1, true) => ((0x6A, 0xAE, 0xF2), (0x2C, 0x6A, 0xCB), (0xFF, 0xE2, 0x8A)),
            (2, true) | (3, true) => ((0x92, 0xA6, 0xBE), (0x4E, 0x62, 0x7E), (0xE8, 0xEE, 0xF6)),
            (4, true) => ((0x6A, 0x82, 0xA2), (0x2C, 0x3D, 0x5A), (0xA8, 0xC8, 0xF0)),
            (5, true) => ((0xA9, 0xC6, 0xE6), (0x5E, 0x80, 0xB0), (0xFF, 0xFF, 0xFF)),
            (6, _) => ((0x52, 0x4A, 0x74), (0x1E, 0x1A, 0x36), (0xB8, 0x9C, 0xFF)),
            (0, false) | (1, false) => ((0x2A, 0x3A, 0x78), (0x0A, 0x10, 0x30), (0x9C, 0xB4, 0xFF)),
            _ => ((0x3A, 0x45, 0x5E), (0x12, 0x18, 0x28), (0x8C, 0xA0, 0xC8)),
        }
    }

    /// Weather art with volume: a glowing sun or moon, clouds lit from above with a soft shadow, rounded drops.
    fn weather_art(pm: &mut Pixmap, pic: u8, day: bool, cx: f32, cy: f32, sz: f32) {
        let sun = |pm: &mut Pixmap, cx: f32, cy: f32, r: f32| {
            if let Some(halo) = PathBuilder::from_circle(cx, cy, r * 2.4) {
                Self::glow(pm, &halo, cx, cy, r * 2.4, (0xFF, 0xC8, 0x3A), 0x70);
            }
            if let Some(disc) = PathBuilder::from_circle(cx, cy, r) {
                let mut p = Paint { anti_alias: true, ..Default::default() };
                if let Some(sh) = RadialGradient::new(
                    Point::from_xy(cx - r * 0.35, cy - r * 0.4),
                    Point::from_xy(cx, cy),
                    r * 1.1,
                    vec![GradientStop::new(0.0, col((0xFF, 0xF4, 0xB0), 0xFF)), GradientStop::new(0.6, col((0xFF, 0xC6, 0x2E), 0xFF)), GradientStop::new(1.0, col((0xFF, 0x9A, 0x12), 0xFF))],
                    SpreadMode::Pad,
                    Transform::identity(),
                ) {
                    p.shader = sh;
                }
                pm.fill_path(&disc, &p, FillRule::Winding, Transform::identity(), None);
            }
        };
        let moon = |pm: &mut Pixmap, cx: f32, cy: f32, r: f32| {
            if let Some(halo) = PathBuilder::from_circle(cx, cy, r * 2.2) {
                Self::glow(pm, &halo, cx, cy, r * 2.2, (0xC8, 0xD4, 0xFF), 0x50);
            }
            let n = (r * 2.0 + 4.0).ceil() as u32;
            let Some(mut m) = Pixmap::new(n, n) else { return };
            let c = n as f32 / 2.0;
            if let Some(disc) = PathBuilder::from_circle(c, c, r) {
                let mut p = Paint { anti_alias: true, ..Default::default() };
                if let Some(sh) = LinearGradient::new(Point::from_xy(c - r, c - r), Point::from_xy(c + r, c + r), vec![GradientStop::new(0.0, col((0xFF, 0xFC, 0xF0), 0xFF)), GradientStop::new(1.0, col((0xD8, 0xDC, 0xF0), 0xFF))], SpreadMode::Pad, Transform::identity()) {
                    p.shader = sh;
                }
                m.fill_path(&disc, &p, FillRule::Winding, Transform::identity(), None);
            }
            if let Some(p) = PathBuilder::from_circle(c + r * 0.55, c - r * 0.4, r * 0.85) {
                let mut cut = Paint { blend_mode: BlendMode::Clear, anti_alias: true, ..Default::default() };
                cut.set_color(Color::BLACK);
                m.fill_path(&p, &cut, FillRule::Winding, Transform::identity(), None);
            }
            pm.draw_pixmap((cx - c).round() as i32, (cy - c).round() as i32, m.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        };
        // a cloud is three puffs and a base, drawn as one shape so the light runs over it as a whole
        let cloud = |pm: &mut Pixmap, cx: f32, cy: f32, w: f32, dark: bool| {
            let mut pb = PathBuilder::new();
            pb.push_circle(cx - w * 0.2, cy + w * 0.02, w * 0.2);
            pb.push_circle(cx + w * 0.04, cy - w * 0.1, w * 0.27);
            pb.push_circle(cx + w * 0.27, cy + w * 0.05, w * 0.17);
            if let Some(rr) = tiny_skia::Rect::from_xywh(cx - w * 0.20, cy - w * 0.01, w * 0.47, w * 0.23) {
                pb.push_rect(rr);
            }
            let Some(shape) = pb.finish() else { return };
            if let Some((sh, ox, oy)) = gfx::shadow(&shape, w * 0.06, (0, 0, 0, 0x40)) {
                pm.draw_pixmap(ox as i32, (oy + w * 0.05) as i32, sh.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            }
            let (top, bottom) = if dark { ((0xC6, 0xCC, 0xD8), (0x84, 0x8C, 0xA0)) } else { ((0xFF, 0xFF, 0xFF), (0xC8, 0xD4, 0xE6)) };
            let mut p = Paint { anti_alias: true, ..Default::default() };
            if let Some(sh) = LinearGradient::new(Point::from_xy(0.0, cy - w * 0.37), Point::from_xy(0.0, cy + w * 0.22), vec![GradientStop::new(0.0, col(top, 0xFF)), GradientStop::new(1.0, col(bottom, 0xFF))], SpreadMode::Pad, Transform::identity()) {
                p.shader = sh;
            }
            pm.fill_path(&shape, &p, FillRule::Winding, Transform::identity(), None);
            Self::glow(pm,&shape,cx-w*0.04,cy-w*0.26,w*0.38,WHITE,140);
            Self::glow(pm,&shape,cx+w*0.19,cy+w*0.21,w*0.45,(62,86,129),62);
        };
        let drop = |pm: &mut Pixmap, x: f32, y: f32, len: f32, wdt: f32| {
            line(pm,x+len*0.16,y,x-len*0.16,y+len,wdt,(61,157,234),215);
            line(pm,x+len*0.16,y,x-len*0.06,y+len*0.70,wdt*0.66,(162,233,255),245);
        };
        let r = sz * 0.24;
        match pic {
            0 if day => sun(pm, cx, cy, r),
            0 => moon(pm, cx, cy, r * 1.2),
            1 => {
                if day {
                    sun(pm, cx - sz * 0.13, cy - sz * 0.13, r * 0.85);
                } else {
                    moon(pm, cx - sz * 0.13, cy - sz * 0.13, r);
                }
                cloud(pm, cx + sz * 0.06, cy + sz * 0.1, sz * 0.8, false);
            }
            3 => {
                cloud(pm, cx, cy - sz * 0.1, sz * 0.8, false);
                for k in 0..2 {
                    let ly = cy + sz * (0.2 + 0.13 * k as f32);
                    line(pm, cx - sz * 0.32, ly, cx + sz * 0.32, ly, sz * 0.055, WHITE, 0xB0);
                }
            }
            4 | 5 | 6 => {
                if pic == 4 || pic == 5 {
                    for k in 0..3 {
                        let dx = cx + sz * (-0.2 + 0.2 * k as f32);
                        let dy = cy + sz * 0.2;
                        if pic == 4 {
                            drop(pm,dx,dy,sz*if k==1 {0.18} else {0.12},sz*0.047);
                        } else {
                            dot(pm, dx, dy + sz * 0.07, sz * 0.045, WHITE, 0xFF);
                        }
                    }
                }
                cloud(pm, cx, cy - sz * 0.12, sz * 0.84, pic == 6);
                if pic == 6 {
                    let mut pb = PathBuilder::new();
                    let (bx, by) = (cx + sz * 0.02, cy + sz * 0.06);
                    pb.move_to(bx + sz * 0.06, by);
                    pb.line_to(bx - sz * 0.1, by + sz * 0.2);
                    pb.line_to(bx, by + sz * 0.2);
                    pb.line_to(bx - sz * 0.06, by + sz * 0.38);
                    pb.line_to(bx + sz * 0.12, by + sz * 0.14);
                    pb.line_to(bx + sz * 0.02, by + sz * 0.14);
                    pb.close();
                    if let Some(p) = pb.finish() {
                        pm.fill_path(&p, &paint(YELLOW, 0xFF), FillRule::Winding, Transform::identity(), None);
                    }
                }
            }
            _ => cloud(pm, cx, cy, sz * 0.92, false),
        }
    }

    fn draw_weather(&mut self, pm: &mut Pixmap, i: usize, r: (f32, f32, f32, f32), d: &Data) {
        let (x, y, w, h) = r;
        let u = self.u();
        let k = self.k(r);
        let pad = 16.0 * u * k.sqrt();
        let city = self.cfg.tiles[i].text.trim().to_string();
        let say = |me: &Self, pm: &mut Pixmap, head: &str, msg: &str| {
            me.text_fit(pm, head, 13.0, 700, WHITE, 0xF0, x + pad, y + pad - 2.0 * u, 0, w - 2.0 * pad);
            for (n, l) in me.wrap(msg, 13.0, 500, w - 2.0 * pad, 4).iter().enumerate() {
                me.text(pm, l, 13.0, 500, WHITE, 0xB0, x + pad, y + pad + (24.0 + 18.0 * n as f32) * u, 0);
            }
        };
        if city.is_empty() {
            return say(self, pm, tr("Weather"), tr("Set a city in Edit Widgets"));
        }
        let wx = match &d.weather[i] {
            None => return say(self, pm, &city, tr("Loading…")),
            Some(Err(e)) => return say(self, pm, &city, &format!("{} ({})", tr("Can't get the weather"), tr(e))),
            Some(Ok(wx)) => wx.clone(),
        };
        let (cond, pic) = widget_data::describe(wx.code);
        let condition = if cond == "Clear" && crate::i18n::lang() == crate::i18n::Lang::ZhCn { "晴" } else { tr(cond) };
        let (c0, c1, light) = Self::sky(pic, wx.day);
        let dusk = wx.dusk * match pic { 0 | 1 => 1., 2 | 3 => 0.52, _ => 0.16 };
        let tint = |a: Rgb, b: Rgb| {
            let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32)*dusk).round() as u8;
            (mix(a.0,b.0), mix(a.1,b.1), mix(a.2,b.2))
        };
        let c0 = tint(c0, (74, 83, 151));
        let c1 = tint(c1, (205, 110, 93));
        let light = tint(light, (255, 185, 122));
        let body = match self.cfg.glass.as_str() {
            "vivid" => self.scene_card(pm, r, Self::shade(c0,-0.10), Self::shade(c1,-0.08)),
            "frosted" => {
                let card=gfx::rrect(x,y,w,h,RADIUS*u);
                if let Some(path)=&card {
                    let mut sky=paint(c1,48);
                    if let Some(shader)=LinearGradient::new(Point::from_xy(x,y),Point::from_xy(x,y+h),
                        vec![GradientStop::new(0.,col(c0,155)),GradientStop::new(1.,col(c1,87))],
                        SpreadMode::Pad,Transform::identity()) { sky.shader=shader; }
                    pm.fill_path(path,&sky,FillRule::Winding,Transform::identity(),None);
                }
                card
            }
            _ => gfx::rrect(x, y, w, h, RADIUS * u),
        };
        let Some(body) = body else { return };
        let deg = |v: f64| if v.is_nan() { "–".to_string() } else { format!("{:.0}°", v) };
        let range=|pm:&mut Pixmap,start:f32,span:f32,cy:f32| {
            if !(wx.temp.is_finite() && wx.lo.is_finite() && wx.hi.is_finite() && wx.hi>wx.lo) {return;}
            let ratio=((wx.temp-wx.lo)/(wx.hi-wx.lo)).clamp(0.,1.) as f32;
            if let Some(track)=gfx::rrect(start,cy-2.*u,span,4.*u,2.*u) {
                let mut bar=paint(WHITE,110);
                if let Some(shader)=LinearGradient::new(Point::from_xy(start,y),Point::from_xy(start+span,y),
                    vec![GradientStop::new(0.,col((87,192,255),228)),GradientStop::new(1.,col((255,211,109),238))],
                    SpreadMode::Pad,Transform::identity()){bar.shader=shader;}
                pm.fill_path(&track,&bar,FillRule::Winding,Transform::identity(),None);
                dot(pm,start+ratio*span,cy,4.6*u,(21,36,58),210);
                dot(pm,start+ratio*span,cy,3.3*u,WHITE,255);
            }
        };
        let hl = crate::i18n::fmt!("H:{}  L:{}", "高 {}  低 {}", deg(wx.hi), deg(wx.lo));
        // what comes next, so a drizzle icon at 32° explains itself: "Rain likely at 17:00"
        let next = match wx.rain_at {
            Some((hr, _)) if crate::i18n::lang() == crate::i18n::Lang::ZhCn => format!("预计 {hr:02}:00 有雨"),
            Some((hr, _)) => format!("{} {hr:02}:00", tr("Rain likely at")),

            None => hl.clone(),
        };
        if Self::wide(r) {
            // like a weather status card: the words on the left, the temperature and the sky on the right
            let ax=x+w-pad-34.*u;
            Self::glow(pm,&body,ax,y+h*0.28,h*1.1,light,0x78);
            Self::weather_art(pm,pic,wx.day,ax,y+45.*u,72.*u);
            let left=x+pad;
            self.text_fit(pm,&wx.place,17.,600,WHITE,255,left,y+pad-3.*u,0,w-2.*pad-98.*u);
            self.text_fit(pm,&deg(wx.temp),62.,300,WHITE,255,left-3.*u,y+32.*u,0,w*0.54);
            self.text_fit(pm,condition,16.,600,WHITE,255,left,y+h-pad-38.*u,0,w*0.46);
            self.text_fit(pm,&hl,13.,500,WHITE,228,left,y+h-pad-15.*u,0,w*0.49);
            if next!=hl {
                self.text_fit(pm,&next,12.,500,WHITE,224,x+w-pad,y+h-pad-15.*u,2,w*0.40);
            }
            // Daily range with the current temperature marked on it.
            let start=x+w*0.60;
            let span=w-pad-(start-x);
            range(pm,start,span,y+h-pad-29.*u);
            return;
        }
        let fk = k.sqrt();
        let art = 49.0 * u * k;
        let (ax, ay) = (x + w - pad - art * 0.42, y + pad + art * 0.42);
        Self::glow(pm, &body, ax, ay, art * 1.5, light, 0x48);
        Self::weather_art(pm, pic, wx.day, ax, ay, art);
        self.text_fit(pm, &wx.place, 13.0 * fk, 700, WHITE, 0xF4, x + pad, y + pad - 2.0 * u, 0, w - 2.0 * pad - art * 0.9);
        let temp = deg(wx.temp);
        let big = if temp.chars().count() > 3 { 37. } else { 48. };
        self.text_fit(pm,&temp,big*k,300,WHITE,255,x+pad-2.*u,y+pad+20.*u*k,0,w-2.*pad);
        self.text_fit(pm,condition,13.*fk,600,WHITE,250,x+pad,y+h-pad-38.*u*fk,0,w-2.*pad);
        self.text_fit(pm,&next,11.5*fk,500,WHITE,228,x+pad,y+h-pad-20.*u*fk,0,w-2.*pad);
        range(pm,x+pad,w-2.*pad,y+h-pad+2.*u);
    }

    // ------------------------------------------------------------------ input

    /// Which tile is under a client point (device px).
    fn card(&self) -> RECT {
        let (x,y,w,h) = self.rects[0];
        let left = self.pos.0 + x.round() as i32;
        let top = self.pos.1 + y.round() as i32;
        RECT { left, top, right:left+w.round() as i32, bottom:top+h.round() as i32 }
    }

    fn minus(&self, x:f32, y:f32) -> bool {
        let u = self.u();
        EDITING.with(|e| e.get()) && self.rects.first().is_some_and(|r|
            (x-r.0-10.*u).hypot(y-r.1-10.*u) <= 11.*u)
    }

    fn tile_at(&self, px: f32, py: f32) -> Option<usize> {
        if self.minus(px,py) { return Some(0); }
        self.rects.iter().position(|&(x, y, w, h)| px >= x && px < x + w && py >= y && py < y + h)
    }

    fn spot_at(&self, px: f32, py: f32) -> Option<(usize, Hit)> {
        self.spots.iter().find(|s| px >= s.r.0 && px < s.r.0 + s.r.2 && py >= s.r.1 && py < s.r.1 + s.r.3).map(|s| (s.tile, s.hit))
    }

    /// A click (not a drag) at a client point.
    fn click(&mut self, px: f32, py: f32) {
        if let Some((_, hit)) = self.spot_at(px, py) {
            match hit {
                Hit::Task(n) => {
                    widget_data::toggle_task(n);
                    self.render();
                }
                Hit::Media(b) => widget_data::media_cmd(b),
            }
            return;
        }
        let Some(i) = self.tile_at(px, py) else { return };
        let tile = &self.cfg.tiles[i];
        match tile.kind.as_str() {
            "clock" | "digital_clock" => crate::shell::launch("ms-clock:"),
            "date" | "month" => crate::shell::launch("outlookcal:"),
            "battery" => crate::shell::launch("ms-settings:batterysaver"),
            "system" => crate::shell::launch("taskmgr.exe"),
            "storage" => crate::shell::launch("shell:MyComputerFolder"),
            "traffic" => crate::shell::launch("ms-settings:network-status"),
            "notes" => crate::notes::open(),
            "tasks" => widget_data::edit_file(&widget_data::tasks_path(), widget_data::tasks_header()),
            "weather" if !tile.text.trim().is_empty() => crate::shell::launch("bingweather:"),
            "weather" | "countdown" => crate::push(crate::Ev::Settings(crate::fly_settings::Change::EditWidgets(self.index))),
            _ => {}
        }
    }

    /// Follow the cursor once it has moved past a 4 px click slop (a click with a shaky hand stays a click).
    fn drag_to_cursor(&mut self) {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        let (dx, dy) = (p.x - self.drag_start.0, p.y - self.drag_start.1);
        if !self.drag_moved && dx.abs() <= 4 && dy.abs() <= 4 {
            return;
        }
        self.drag_moved = true;
        self.pos = (self.initial_pos.0 + dx, self.initial_pos.1 + dy);
        let free=unsafe{windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x12)<0};
        let (sx,sy) = if free {(0,0)} else {SNAP.with(|n| snap_rect(self.card(), &n.borrow(), self.u()))};
        let radius=(9.*self.u()).round() as i32;
        let drop=!self.dragging || REDUCED.with(|v|v.get());
        self.pos.0 += magnet(sx,radius,drop);
        self.pos.1 += magnet(sy,radius,drop);
        if !free {
            let r=self.card();
            let (work,_)=crate::display::work_at(p);
            let pad=(12.*self.u()).round() as i32;
            let near=|a:i32,b:i32|[a,b].into_iter().find(|d|d.abs()<=pad).map_or(0,|d|magnet(d,pad,drop));
            if sx==0 {self.pos.0+=near(work.left+pad-r.left,work.right-pad-r.right);}
            if sy==0 {self.pos.1+=near(work.top+pad-r.top,work.bottom-pad-r.bottom);}
        }
        unsafe {
            let after = if RAISED.with(|r| r.get()) { HWND_TOPMOST } else { HWND_BOTTOM };
            let _ = SetWindowPos(self.hwnd, after, self.pos.0, self.pos.1, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
        // SetWindowPos reuses the already composited surface.
    }

    /// End a press: None if none was in progress, else whether it was a drag (then placed and saved).
    fn end_drag(&mut self) -> Option<bool> {
        if !self.dragging {
            return None;
        }
        self.dragging = false;
        self.drag_to_cursor(); // the drop point is where the button came up, not the last move
        unsafe {
            let _ = ReleaseCapture();
        }
        let moved = std::mem::take(&mut self.drag_moved);
        if moved {
            self.snap_or_save_drag();
        } else if self.glass.is_none() {
            // A wallpaper change during a stationary press also needs a redraw.
            self.render();
        }
        Some(moved)
    }

    fn snap_or_save_drag(&mut self) {
        self.cfg.position = "custom".into();
        self.cfg.offset = Some(self.pos);
        self.place();
        self.cfg.offset = Some(self.pos);
        let mut disk = WidgetCfg::load();
        if let Some(tile) = disk.tiles.get_mut(self.index) {
            if tile.kind == self.cfg.tiles[0].kind {
                disk.move_group(self.index,self.pos);
                self.cfg.tiles[0].origin = Some(self.pos);
                disk.save();
            }
        }
        self.render();
    }

    fn build_context_menu(cfg: &WidgetCfg, i: usize, page: WidgetMenu) -> (Vec<Entry>, Vec<Option<Act>>) {
        let mut entries = Vec::new();
        let mut acts = Vec::new();
        let mut add = |e: Entry, a: Option<Act>| {
            entries.push(e);
            acts.push(a);
        };
        let n = cfg.tiles.len();
        if let Some(tile) = cfg.tiles.get(i) {
            let zh=crate::i18n::lang()==crate::i18n::Lang::ZhCn;
            let label=|cn:&str,en:&str| Entry::named(if zh {cn}else{en});
            if matches!(page,WidgetMenu::Root) {
                if tile.kind=="notes" {
                    add(Entry::item("Edit Note").symbol("\u{E70F}"),Some(Act::EditNote));
                    add(Entry::item("Copy All").symbol("\u{E8C8}"),Some(Act::CopyNote));
                    add(Entry::item("Clear Note…").symbol("\u{E75C}"),Some(Act::ClearNote));
                    add(Entry::Sep,None);
                }
                add(label("编辑小组件","Edit Widget").symbol("\u{E70F}"),Some(Act::Edit(i)));
                add(label("调整大小","Resize").symbol("\u{E740}").gesture("›"),Some(Act::Page(WidgetMenu::Size)));
                add(label("更多选项","More Options").symbol("\u{E712}").gesture("›"),Some(Act::Page(WidgetMenu::More)));
                add(Entry::Sep,None);
                add(label("删除小组件","Delete Widget").delete_button(),Some(Act::Remove(i)));
                return (entries,acts);
            }
            add(label("返回","Back").gesture("‹"),Some(Act::Page(WidgetMenu::Root)));
            add(Entry::Sep,None);
            if matches!(page,WidgetMenu::Size) {
                for sz in Size::ALL {
                    add(Entry::item(sz.name()).checked(tile.size==sz),Some(Act::Size(i,sz)));
                }
                return (entries,acts);
            }
            if tile.stack != 0 {
                add(Entry::item("移出叠放"), Some(Act::Detach(i)));
            } else {
                for group in cfg.groups() {
                    let j = group[0];
                    if j != i && cfg.tiles[j].size == tile.size {
                        let label = crate::widget_cfg::kind_name(&cfg.tiles[j].kind);
                        add(Entry::item(format!("叠放到 {} · {}",crate::i18n::t(label),j+1)), Some(Act::Stack(i,j)));
                    }
                }
            }
            add(Entry::item("Move Earlier").enabled(i > 0), (i > 0).then_some(Act::Move(i, -1)));
            add(Entry::item("Move Later").enabled(i + 1 < n), (i + 1 < n).then_some(Act::Move(i, 1)));
        } else {
            return (entries,acts);
        }
        add(Entry::Sep,None);

        for (p, name) in crate::widget_cfg::POSITIONS.iter().zip(["Snap: Top Left", "Snap: Top Right", "Snap: Bottom Left", "Snap: Bottom Right"]) {
            add(Entry::item(name), Some(Act::SetPos(i, p)));
        }
        add(Entry::Sep, None);
        add(Entry::item("Reset Widgets Layout"), Some(Act::Reset));
        add(Entry::item("Dock Settings…"), Some(Act::OpenSettings));
        (entries, acts)
    }

    fn apply_act(mut cfg: WidgetCfg, act: Act) {
        if matches!(act, Act::SetPos(i, _) | Act::Remove(i) | Act::Size(i, _) if i >= cfg.tiles.len()) { return; }
        match act {
            Act::EditNote => return crate::notes::open(),
            Act::CopyNote => return, // handled by the menu with its clipboard owner
            Act::ClearNote => return crate::notes::clear(),
            Act::Page(_) => return,
            Act::Size(i, sz) => cfg.resize_group(i, sz),
            Act::Stack(i,j) => {
                if i>=cfg.tiles.len() || j>=cfg.tiles.len() || i==j || cfg.tiles[i].size!=cfg.tiles[j].size { return; }
                preserve_positions(&mut cfg);
                let id = if cfg.tiles[j].stack != 0 { cfg.tiles[j].stack }
                    else { (1..=u32::MAX).find(|&n| cfg.tiles.iter().all(|t| t.stack!=n)).unwrap_or(1) };
                cfg.tiles[j].stack = id;
                cfg.tiles[i].stack = id;
                cfg.tiles[i].origin = cfg.tiles[j].origin;
                cfg.move_group(j,cfg.tiles[j].origin.unwrap_or_default());
            }
            Act::Detach(i) => {
                if i>=cfg.tiles.len() { return; }
                cfg.tiles[i].stack = 0;
                cfg.tiles[i].origin = cfg.tiles[i].origin.map(|(x,y)| (x.saturating_add(40),y.saturating_add(40)));
            }
            Act::Move(i, by) => {
                let j = (i as isize + by) as usize;
                cfg.tiles.swap(i, j);
            }
            Act::Remove(i) => {
                preserve_positions(&mut cfg);
                cfg.tiles.remove(i);
            }
            Act::SetPos(i, p) => {
                each(|w| if w.index == i {
                    w.cfg.position = p.into();
                    w.cfg.offset = None;
                    w.place();
                    cfg.move_group(i,w.pos);
                });
            }
            Act::Reset => {
                cfg.offset = None;
                cfg.position = "top-left".into();
                for t in &mut cfg.tiles { t.origin = None; t.stack = 0; }
            }
            Act::Edit(i) => return crate::push(crate::Ev::Settings(crate::fly_settings::Change::EditWidgets(i))),
            Act::OpenSettings => return crate::push(crate::Ev::Settings(crate::fly_settings::Change::Open)),
        }
        cfg.save();
        reload();
        if cfg.tiles.is_empty() {
            // nothing left to right-click: show the editor so one can be added back
            crate::push(crate::Ev::Settings(crate::fly_settings::Change::EditWidgets(usize::MAX)));
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum WidgetMenu {Root,Size,More}

#[derive(Clone, Copy, Debug)]
enum Act {
    EditNote,
    CopyNote,
    ClearNote,
    Page(WidgetMenu),
    Stack(usize,usize),
    Detach(usize),
    Size(usize, Size),
    Move(usize, isize),
    Remove(usize),
    Edit(usize),
    SetPos(usize, &'static str),
    Reset,
    OpenSettings,
}

fn client_xy(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32)
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wp.0 == TIMER_LIGHT => {
            with(h, |w| w.light_tick());
            return LRESULT(0);
        }
        WM_LEAVE_CARD => {
            with(h, |w| w.pointer_light(None));
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == TIMER_TRANSITION => {
            with(h, |w| w.transition(false));
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == TIMER_SKY => {
            with(h, |w| if !w.light.as_ref().is_some_and(|l| l.ticking) {w.animate_sky(false);});
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == TIMER_TICK => {
            each(|w| {
                if !w.rotate_stack() { w.render(); }
                if w.light.as_ref().is_some_and(|l| !l.ticking && l.last.elapsed().as_secs()>=5) {
                    // Recover even if a popup or monitor change swallowed WM_MOUSELEAVE.
                    let mut p=POINT::default();
                    if GetCursorPos(&mut p).is_ok() && w.window_at(p)!=w.hwnd {
                        w.finish_light();
                    } else if w.sky.is_none() && w.deck.len()<2 {
                        w.surface=None;
                    }
                }
            });
            return LRESULT(0);
        }
        WM_WIDGET_DATA => {
            each(|w| w.render());
            return LRESULT(0);
        }
        WM_TIMER if matches!(wp.0, TIMER_WALLPAPER | TIMER_LAYOUT)
            && WINDOW_MOTION.with(|v| v.get()) => {
            // Keep the pending timer, including the final wallpaper refresh.
            // Do not suspend weather, pointer lighting or card transitions.
            SetTimer(h, wp.0, 220, None);
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == TIMER_WALLPAPER => {
            let _ = KillTimer(h, TIMER_WALLPAPER);
            let refresh=with(h,|w| {
                if w.wall_step>=WALL_DELAYS.len() {return false;}
                w.wall_step+=1;
                if let Some(&delay)=WALL_DELAYS.get(w.wall_step) {
                    SetTimer(h,TIMER_WALLPAPER,delay,None);
                }
                true
            });
            if refresh==Some(true) {refresh_wallpaper();}
            else if refresh.is_none() {SetTimer(h,TIMER_WALLPAPER,120,None);}
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == TIMER_LAYOUT => {
            let _ = KillTimer(h, TIMER_LAYOUT);
            if layout_changed() { reload(); }
            return LRESULT(0);
        }
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            if msg == WM_SETTINGCHANGE && with(h, |w| w.primary) == Some(true) && wp.0 == 0x14 /* SPI_SETDESKWALLPAPER */ {
                // Coalesce duplicate notifications without starving the first sample.
                with(h,|w| {
                    if w.wall_step!=0 {
                        w.wall_step=0;
                        if SetTimer(h,TIMER_WALLPAPER,WALL_DELAYS[0],None)==0 {
                            w.wall_step=WALL_DELAYS.len();
                        }
                    }
                });
            }
            if (msg != WM_SETTINGCHANGE || wp.0 == SPI_SETWORKAREA.0 as usize)
                && with(h, |w| w.primary && !w.dragging) == Some(true) {
                SetTimer(h, TIMER_LAYOUT, 350, None);
            }
            return LRESULT(0);
        }
        WM_WINDOWPOSCHANGING => {
            // stay on the desktop: never above another window (with show desktop on, above the desktop window)
            let p = &mut *(lp.0 as *mut WINDOWPOS);
            p.hwndInsertAfter = if RAISED.with(|r| r.get()) { HWND_TOPMOST } else { HWND_BOTTOM };
            p.flags &= !SWP_NOZORDER;
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEWHEEL => {
            let delta = (wp.0 >> 16) as i16 as i32;
            if with(h, |w| w.scroll_stack(delta)) == Some(true) { return LRESULT(0); }
        }
        WM_LBUTTONDOWN => {
            let (x, y) = client_xy(lp);
            let hit = with(h, |w| w.tile_at(x, y)).flatten().is_some();
            if hit {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                SNAP.with(|n| {
                    let mut neighbours = n.borrow_mut();
                    neighbours.clear();
                    each(|w| if w.hwnd != h && !w.rects.is_empty() { neighbours.push(w.card()); });
                });
                let _ = SetCapture(h);
                with(h, |w| {
                    w.minus_down = w.minus(x,y);
                    w.transition(true);
                    w.finish_light();
                    w.dragging = true;
                    w.drag_moved = false;
                    w.drag_start = (p.x, p.y);
                    w.initial_pos = w.pos;
                });
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            with(h, |w| {
                if w.dragging {
                    // the button came up where we never heard of it: end the drag here
                    if wp.0 & 0x0001 == 0 {
                        w.end_drag();
                    } else {
                        w.drag_to_cursor();
                    }
                } else { w.pointer_light(Some(client_xy(lp))); }
            });
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            // a menu or Alt+Tab took the mouse mid-drag: drop the widget where it is
            with(h, |w| w.end_drag());
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if with(h, |w| w.end_drag()).flatten() == Some(false) {
                let (x, y) = client_xy(lp);
                if EDITING.with(|e| e.get()) {
                    if let Some(i) = with(h, |w| (w.minus_down && w.minus(x,y)).then_some(w.index)).flatten() {
                        Widgets::apply_act(WidgetCfg::load(), Act::Remove(i));
                    }
                } else { with(h, |w| w.click(x, y)); }
            }
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let version = crate::widget_cfg::saves();
            let cfg = WidgetCfg::load();
            if let Some((hwnd,dpi,index))=with(h,|w|(w.hwnd,w.s as f64,w.index)) {
                let mut page=WidgetMenu::Root;
                while crate::widget_cfg::saves()==version {
                    let (entries,acts)=Widgets::build_context_menu(&cfg,index,page);
                    let chosen=crate::menu::popup(hwnd,&entries,crate::menu::Anchor::Point(p.x,p.y),dpi);
                    if crate::widget_cfg::saves()!=version || with(h,|w|w.index)!=Some(index) {break;}
                    match chosen.and_then(|n|acts.get(n).copied()).flatten() {
                        Some(Act::Page(next))=>page=next,
                        Some(Act::CopyNote)=>{crate::notes::copy_all(hwnd);break;}
                        Some(act)=>{Widgets::apply_act(cfg,act);break;}
                        None=>break,
                    }
                }
            }
            return LRESULT(0);
        }
        WM_NCHITTEST => {
            // tiles take clicks; the margins and gaps fall through to the desktop
            let (sx, sy) = client_xy(lp);
            if let Some((_,r))=PROBE_CARD.with(|slot|slot.get()).filter(|(hwnd,_)| *hwnd==h) {
                let inside=(r.left..r.right).contains(&(sx as i32)) && (r.top..r.bottom).contains(&(sy as i32));
                return LRESULT(if inside {HTCLIENT as isize} else {HTTRANSPARENT as isize});
            }
            let hit = with(h, |w| w.tile_at(sx - w.pos.0 as f32, sy - w.pos.1 as f32)).flatten();
            return LRESULT(if hit.is_some() { HTCLIENT as isize } else { HTTRANSPARENT as isize });
        }
        _ => {}
    }
    DefWindowProcW(h, msg, wp, lp)
}

/// Create the widget window and start its 5 s tick.
pub fn start() {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("MacDockWidgets"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        STARTED.with(|s| s.set(true));
        reload();
    }
}

fn make_window(index: usize, paused: bool) -> Option<Widgets> {
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("MacDockWidgets"), w!("MacDock Widgets"), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None,
        ) else {
            return None;
        };
        Some(Widgets::blank(index, hwnd, paused))
    }
}

impl Widgets {
    fn blank(index: usize, hwnd: HWND, paused: bool) -> Self {
        Self {
            sky: None,
            sky_check: std::time::Instant::now(),
            sky_probe: 0,
            wind: 0., rain: 0., snowfall: 1., ambient: 1.,
            minus_down: false,
            index,
            primary: index == 0,
            deck: Vec::new(),
            rotate_at: std::time::Instant::now()+std::time::Duration::from_secs(90),
            last_priority: None,
            light: None,
            wheel: 0,
            rate: None, disks: vec![],
            wall_step: WALL_DELAYS.len(), wall_hash: 0, blend: None,
            hwnd,
            s: 1.0,
            cfg: WidgetCfg::default(),
            rects: Vec::new(),
            pos: (0, 0),
            size: (1, 1),
            glass: None,
            faces: Vec::new(),
            surface: None,
            cpu_prev: None,
            cpu: 0.0,
            shown: String::new(),
            spots: Vec::new(),
            festive: false,
            paused,
            dragging: false,
            drag_moved: false,
            drag_start: (0, 0),
            initial_pos: (0, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn compact_widget_menu_keeps_delete_scoped_to_selected_tile() {
        let cfg=WidgetCfg{tiles:vec![crate::widget_cfg::Tile::new("clock"),crate::widget_cfg::Tile::new("notes")],..Default::default()};
        let (entries,acts)=Widgets::build_context_menu(&cfg,1,WidgetMenu::Root);
        let (clock,other)=Widgets::build_context_menu(&cfg,0,WidgetMenu::Root);
        assert_eq!(clock.len(),5);
        assert!(matches!(other[0],Some(Act::Edit(0))));
        assert_eq!(entries.len(),9);
        assert!(matches!(acts.as_slice(),[Some(Act::EditNote),Some(Act::CopyNote),Some(Act::ClearNote),None,Some(Act::Edit(1)),Some(Act::Page(WidgetMenu::Size)),Some(Act::Page(WidgetMenu::More)),None,Some(Act::Remove(1))]));
        assert!(matches!(entries.last(),Some(Entry::Item{danger:true,..})));
        for page in [WidgetMenu::Size,WidgetMenu::More] {
            let (_,other)=Widgets::build_context_menu(&cfg,1,page);
            assert!(matches!(other[0],Some(Act::Page(WidgetMenu::Root))));
            assert!(!other.iter().any(|a|matches!(a,Some(Act::Remove(_)))));
        }
        assert!(Widgets::build_context_menu(&cfg,2,WidgetMenu::Root).0.is_empty());
    }

    #[test]
    #[ignore]
    fn widget_menu_preview() {
        crate::i18n::set("zh-CN");
        gfx::load_fonts();
        let cfg=WidgetCfg{tiles:vec![crate::widget_cfg::Tile::new("notes")],..Default::default()};
        crate::menu::preview_widget(&Widgets::build_context_menu(&cfg,0,WidgetMenu::Root).0);
    }

    use super::*;

    #[test]
    #[ignore = "interactive rain card with a partial occluder"]
    fn rain_card_recovery_live() {
        use std::time::{Duration,Instant};
        use crate::widget_cfg::Tile;
        unsafe fn pump(ms:u64) {
            let start=Instant::now();
            while start.elapsed()<Duration::from_millis(ms) {
                let mut msg=MSG::default();
                while PeekMessageW(&mut msg,HWND::default(),0,0,PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        let mut tile=Tile::new("weather");
        tile.text="Rain probe".into();
        tile.origin=Some((350,180));
        widget_data::seed_rain();
        let mut cfg=WidgetCfg { tiles:vec![tile], ..Default::default() };
        cfg.save();
        start();
        set_raised(true);
        let h=STATE.with(|s|s.borrow()[0].hwnd);
        let pixels=|| with(h,|w|w.surface.as_mut().unwrap().bytes().to_vec()).unwrap();
        unsafe {
            pump(120);
            let initial=pixels();
            pump(150);
            assert!(initial!=pixels(),"unobstructed rain must move without hover");
            let r=with(h,|w|w.card()).unwrap();
            let (x,y)=((r.left+r.right)/2,(r.top+r.bottom)/2);
            let cover=CreateWindowExW(WS_EX_TOPMOST|WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE,w!("BUTTON"),w!(""),
                WS_POPUP, x-21,y-21,42,42,HWND::default(),HMENU::default(),None,None).unwrap();
            let _=ShowWindow(cover,SW_SHOWNOACTIVATE);
            pump(120);
            assert_eq!(WindowFromPoint(POINT{x,y}),cover);
            assert_eq!(WindowFromPoint(POINT{x:r.left+20,y}),h);
            let a=pixels();
            pump(240);
            let b=pixels();
            let changed=a.iter().zip(&b).filter(|(a,b)|a!=b).count();
            println!("partial cover changed bytes: {changed}");
            assert!(changed>100,"visible rain froze behind a small central obstruction");
            SetWindowPos(cover,HWND_TOPMOST,r.left-10,r.top-10,r.right-r.left+20,r.bottom-r.top+20,SWP_NOACTIVATE).unwrap();
            pump(160);
            let clock=with(h,|w| {
                assert!(w.surface.is_none(), "covered card should release its staging surface");
                w.sky.as_ref().unwrap().2
            }).unwrap();
            pump(300);
            assert!(with(h,|w|w.surface.is_none()).unwrap());
            DestroyWindow(cover).unwrap();
            pump(450);
            assert_eq!(clock,with(h,|w|w.sky.as_ref().unwrap().2).unwrap());
            let resumed=pixels();
            pump(150);
            assert!(resumed!=pixels(),"rain must move after the surface is recreated");
            // Simulate lost timer delivery, including while the hover light
            // would otherwise suppress the normal rain timer.
            with(h,|w| {
                let _=KillTimer(h,TIMER_SKY);
                let mut l=Light::new((20.,30.));
                l.ticking=true;
                w.light=Some(l);
                w.sky_check-=Duration::from_secs(2);
            }).unwrap();
            check_weather_animation();
            let a=pixels();
            pump(180);
            assert!(a!=pixels());
            with(h,|w|w.pointer_light(Some((50.,65.)))).unwrap();
            pump(350);
            let hovered=pixels();
            pump(120);
            assert!(hovered!=pixels());
            with(h,|w|w.pointer_light(None)).unwrap();
            pump(320);
            let after=pixels();
            pump(150);
            assert!(after!=pixels(),"rain stopped after pointer exit");
            pause(true);
            let a=pixels();
            pump(140);
            assert!(a==pixels());
            pause(false);
            pump(120);
            let a=pixels();
            pump(150);
            assert!(a!=pixels());
        }
        set_raised(false);
        cfg.tiles.clear();
        cfg.save();
        reload();
    }

    #[test]
    #[ignore = "interactive wallpaper crop and notification test"]
    fn wallpaper_burst_live() {
        use crate::widget_cfg::Tile;
        let mut cfg=WidgetCfg {tiles:vec![Tile::new("date"),Tile::new("clock")],..Default::default()};
        cfg.save();
        start();
        let h=STATE.with(|s|s.borrow()[0].hwnd);
        let original=with(h,|w|{
            assert!(!w.update_glass(true));
            let plate=w.glass.as_ref().unwrap().clone();
            // Supply a different real wallpaper crop without changing the user's desktop.
            w.pos.0+=240;
            w.build_glass();
            w.pos.0-=240;
            if w.glass.as_ref().unwrap().data()==plate.data() {
                // A solid wallpaper has identical crops.
                w.wall_hash^=1;
                w.glass.as_mut().unwrap().fill(Color::TRANSPARENT);
            }
            (plate,w.pos,w.rotate_at)
        }).unwrap();
        let begin=std::time::Instant::now();
        unsafe {
            for _ in 0..10 {SendMessageW(h,WM_SETTINGCHANGE,WPARAM(0x14),LPARAM(0));}
            let mut ticks=0;
            while begin.elapsed().as_millis()<3300 {
                let mut msg=MSG::default();
                while PeekMessageW(&mut msg,HWND::default(),0,0,PM_REMOVE).as_bool() {
                    let sample=msg.hwnd==h && msg.message==WM_TIMER && msg.wParam.0==TIMER_WALLPAPER;
                    DispatchMessageW(&msg);
                    if sample {
                        ticks+=1;
                        println!("sample {} complete at {} ms",ticks,begin.elapsed().as_millis());
                        with(h,|w|{
                            assert!(w.glass.as_ref().unwrap().data()==original.0.data());
                            assert_eq!(w.pos,original.1);
                            assert_eq!(w.rotate_at,original.2);
                        }).unwrap();
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            assert_eq!(ticks,WALL_DELAYS.len());
            with(h,|w| {
                assert!(!w.update_glass(true));
                assert_eq!(w.wall_step,WALL_DELAYS.len());
            }).unwrap();
            pause(true);
            refresh_wallpaper();
            assert!(with(h,|w|w.glass.is_none()).unwrap());
            pause(false);
            assert!(with(h,|w|w.glass.is_some()).unwrap());
        }
        cfg.tiles.clear();
        cfg.save();
        reload();
    }

    #[test]
    #[ignore = "interactive extended display"]
    fn layout_burst_live() {
        let current = geometry();
        assert!(!current.is_empty());
        LAST_GEOMETRY.with(|g| *g.borrow_mut() = current.clone());
        assert!(!layout_changed());
        LAST_GEOMETRY.with(|g| g.borrow_mut()[0].1.bottom -= 1);
        assert!(layout_changed());
        LAST_GEOMETRY.with(|g| *g.borrow_mut() = current.clone());
        LAST_GEOMETRY.with(|g| g.borrow_mut()[0].0.scale += 0.25);
        assert!(layout_changed());
        LAST_GEOMETRY.with(|g| *g.borrow_mut() = current);
        assert!(!layout_changed());
    }

    #[test]
    #[ignore = "interactive extended display"]
    fn independent_widget_windows() {
        use crate::widget_cfg::Tile;
        let second = crate::display::secondary()[0];
        let cfg = WidgetCfg { tiles: vec![Tile::new("clock"), Tile::new("date")], ..Default::default() };
        cfg.save();
        start();
        let handles = STATE.with(|s| s.borrow().iter().map(|w| w.hwnd).collect::<Vec<_>>());
        assert_eq!(handles.len(), 2);
        assert_ne!(handles[0], handles[1]);
        let other = with(handles[1], |w| w.pos).unwrap();
        let dest = (second.rect.left + 120, second.rect.top + 120);
        with(handles[0], |w| { w.pos = dest; w.snap_or_save_drag(); }).unwrap();
        reload();
        assert_eq!(with(handles[0], |w| w.pos), Some(dest));
        assert_eq!(with(handles[1], |w| w.pos), Some(other));
        let cfg = WidgetCfg::load();
        assert_eq!(cfg.tiles[0].origin, Some(dest));
        Widgets::apply_act(cfg, Act::Stack(0,1));
        assert_eq!(STATE.with(|s| s.borrow().len()),1);
        let hwnd = handles[0];
        with(hwnd,|w| {
            let (x,y,width,_)=w.rects[0];
            w.pointer_light(Some((x+width*0.5,y+12.)));
            assert!(w.light.is_some());
            w.light.as_mut().unwrap().last-=std::time::Duration::from_secs(1);
            w.light_tick();
            assert!(!w.light.as_ref().unwrap().ticking);
            let begin=std::time::Instant::now();
            for i in 0..90 {
                w.light.as_mut().unwrap().point.0=x+width*(i as f32/90.);
                w.paint_light();
            }
            println!("90 light frames including presentation {:?} {:?}",w.size,begin.elapsed());
            w.pointer_light(None);
            w.light.as_mut().unwrap().last-=std::time::Duration::from_secs(1);
            w.light_tick();
            assert!(w.light.is_none());
            for _ in 0..24 {
                w.pointer_light(Some((x+width*0.5,y+12.)));
                assert!(w.light.is_some());
                w.finish_light();
                assert!(w.light.is_none());
            }
        }).unwrap();
        let plate=with(hwnd,|w|w.glass.as_ref().unwrap().clone()).unwrap();
        for active in [false,true,false,true] {
            set_raised(active);
            with(hwnd,|w| {
                assert!(w.blend.is_none());
                assert!(w.glass.as_ref().unwrap().data()==plate.data());
            }).unwrap();
        }
        set_raised(false);
        let first = with(hwnd,|w| w.index).unwrap();
        unsafe { SendMessageW(hwnd,WM_MOUSEWHEEL, WPARAM(120<<16), LPARAM(0)); }
        let second = with(hwnd,|w| w.index).unwrap();
        assert_ne!(first,second);
        with(hwnd,|w| {
            assert!(w.blend.is_some());
            assert!(w.rotate_at.saturating_duration_since(std::time::Instant::now()).as_secs()>=295);
            assert!(!w.rotate_stack());
            w.transition(false);
            assert!(w.scroll_stack(-120));
            w.transition(true);
            assert_eq!(w.index,first);
            assert!(w.blend.is_none());
            w.scroll_stack(120);
            w.transition(true);
        }).unwrap();
        assert_eq!(with(hwnd,|w| w.pos),Some(other));
        with(hwnd,|w| { w.pos=dest; w.snap_or_save_drag(); }).unwrap();
        assert!(WidgetCfg::load().tiles.iter().all(|t| t.origin==Some(dest)));
        Widgets::apply_act(WidgetCfg::load(), Act::Size(1,Size::Wide));
        assert!(WidgetCfg::load().tiles.iter().all(|t| t.size==Size::Wide));
        Widgets::apply_act(WidgetCfg::load(), Act::Detach(0));
        assert_eq!(STATE.with(|s| s.borrow().len()),2);
        let mut cfg = WidgetCfg::load();
        assert!(cfg.tiles.iter().all(|t| t.stack==0));
        cfg.resize_group(1,Size::Small);
        cfg.tiles[1].origin = Some(other);
        Widgets::apply_act(cfg, Act::Remove(0));
        STATE.with(|s| {
            let list = s.borrow();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].cfg.tiles[0].kind, "date");
            assert_eq!(list[0].pos, other);
        });
        let mut cfg = WidgetCfg::load();
        cfg.tiles.clear();
        cfg.save();
        reload();
        assert!(handles.iter().all(|&h| !unsafe { IsWindow(h) }.as_bool()));
    }

    #[test]
    fn light_reverses_and_settles() {
        let mut l=Light::new((30.,50.));
        l.target=(95.,83.);
        for _ in 0..6 {l.advance(0.016);}
        let peak=l.power;
        l.leaving=true;
        l.advance(0.016);
        assert!(l.power>0. && l.power<peak);
        l.leaving=false;
        for _ in 0..30 {l.advance(0.016);}
        assert!(!l.advance(0.016));
        assert_eq!(l.point,l.target);
        assert_eq!(l.power,1.);
        l.leaving=true;
        assert!(!l.advance(10.));
        assert_eq!(l.power,0.);
    }

    #[test]
    fn light_preserves_foreground_and_shadow() {
        for u in [0.7,1.,1.25,1.5,2.] {
            let side=(208.*u) as u32;
            let mut plate=Pixmap::new(side,side).unwrap();
            plate.fill(Color::from_rgba8(48,68,82,255));
            let mut fg=Pixmap::new(side,side).unwrap();
            let i=((side/3*side+side/2)*4) as usize;
            fg.data_mut()[i..i+4].copy_from_slice(&[22,46,78,255]);
            let mut l=Light::new((104.*u,42.*u));
            l.power=1.;
            l.foreground=Some(fg);
            let mut out=plate.clone();
            l.paint(out.data_mut(),&plate,(22.*u,22.*u,164.*u,164.*u),u);
            assert_eq!(&out.data()[i..i+4],&[22,46,78,255]);
            assert_eq!(&out.data()[..4],&plate.data()[..4]);
            assert!(out.data().iter().zip(plate.data()).filter(|(a,b)|a!=b).count()>1000);
        }
    }

    #[test]
    fn moving_light_samples_wallpaper_not_only_a_highlight() {
        let mut p=Pixmap::new(208,208).unwrap();
        for (i,c) in p.data_mut().chunks_exact_mut(4).enumerate() {
            let v=if i%208<100 {20} else {180};
            c.copy_from_slice(&[v,v,v,255]);
        }
        let mut l=Light::new((65.,90.));
        l.power=1.;
        let mut dst=p.clone();
        let rect=(22.,22.,164.,164.);
        l.paint(dst.data_mut(),&p,rect,1.);
        assert!(dst.data()[(90*208+101)*4]<150);
        l.power=0.;
        l.paint(dst.data_mut(),&p,rect,1.);
        assert_eq!(dst.data(),p.data());
    }

    #[test]
    fn gallery_readout_cards_have_distinct_pixels() {
        let a = preview("traffic").unwrap();
        let b = preview("storage").unwrap();
        assert_eq!(a.width(),164);
        assert!(a.data().iter().zip(b.data()).filter(|(x,y)|x!=y).count()>500);
    }

    #[test]
    fn cards_keep_separate_surfaces_and_offsets() {
        let mut cfg = WidgetCfg::default();
        cfg.tiles = vec![crate::widget_cfg::Tile::new("clock"), crate::widget_cfg::Tile::new("date")];
        cfg.columns = 2;
        let mut a = fake(cfg.clone());
        let mut b = fake(cfg.clone());
        b.index = 1;
        a.configure(&cfg, &[]);
        b.configure(&cfg, &[]);
        let before = b.pos;
        assert_ne!(a.pos, before);
        assert_eq!(a.rects.len(), 1);
        assert_eq!(b.rects.len(), 1);
        cfg.tiles[0].origin = Some((320, 240));
        a.configure(&cfg, &[]);
        b.configure(&cfg, &[]);
        assert_eq!(before, b.pos);
        assert_eq!(a.cfg.tiles[0].kind, "clock");
        assert_eq!(b.cfg.tiles[0].kind, "date");
        assert_eq!(a.size, b.size);
    }

    #[test]
    fn dates() {
        assert_eq!(civil(1970, 1, 1), 0);
        assert_eq!(weekday(2026, 11, 30), 1); // a Monday
        assert_eq!(days_in(2028, 2), 29);
        assert_eq!(days_in(2026, 12), 31);
        let today = (2026, 11, 30);
        assert_eq!(countdown_target("", today), Some((2026, 12, 25)));
        assert_eq!(countdown_target("03-01", today), Some((2027, 3, 1)));
        assert_eq!(countdown_target("2027-07-14", today), Some((2027, 7, 14)));
        assert_eq!(countdown_target("14/07/2027", today), Some((2027, 7, 14)));
        assert_eq!(countdown_target("2027-02-30", today), None);
        assert_eq!(countdown_target("soon", today), None);
    }

    fn fake(cfg: WidgetCfg) -> Widgets {
        Widgets { cfg, ..Widgets::blank(0, HWND::default(), false) }
    }

    fn data(n: usize, weather: Option<Result<Weather, String>>) -> Data {
        let mut t = SYSTEMTIME::default();
        (t.wYear, t.wMonth, t.wDay, t.wDayOfWeek, t.wHour, t.wMinute) = (2026, 12, 3, 4, 10, 9);
        let tasks = vec![(true, "Stretch".to_string()), (false, "Reply to Dina about the slides".to_string()), (false, "Buy milk".to_string()), (false, "Gym".to_string()), (false, "Read".to_string())];
        let media = Some(Media { buttons:7, liked:None, source:String::new(), title: "Last Christmas".into(), artist: "Wham!".into(), playing: true, art: None });
        let notes = Arc::new("Pick up the parcel before 5.\nCall the bank about the card, and ask about the yearly fee too.".to_string());
        Data { t, power: Some((64, false, false)), cpu: 0.23, mem: 0.58, dsk: 0.71, media, ai: None, notes, tasks, weather: vec![weather; n] }
    }

    thread_local! { static WX: std::cell::RefCell<Option<Weather>> = const { std::cell::RefCell::new(None) }; }

    fn shot(name: &str, tiles: Vec<crate::widget_cfg::Tile>, cols: usize, glass: &str) {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let n = tiles.len();
        let mut w = fake(WidgetCfg { tiles, columns: cols, glass: glass.into(), ..WidgetCfg::default() });
        w.place();
        w.s = 1.5;
        w.festive = true;
        w.place();
        w.festive = true;
        w.build_glass();
        let wx = WX.with(|w| w.borrow().clone()).unwrap_or(Weather { dusk: 0.,  place: "Tangerang".into(), temp: 31.4, code: 2, day: true, hi: 33.0, lo: 25.0, precip: 0.0, wind_x: 0., rain_at: None });
        let pm = w.draw_all(&data(n, Some(Ok(wx)))).unwrap();
        let path = format!("target/widgets_{name}.png");
        assert!(gfx::save_png(&path, pm.width(), pm.height(), pm.data()));
    }

    #[test]
    #[ignore]
    fn weather_snapshot() {
        use crate::widget_cfg::{Size::*, Tile};
        let tile = |s| Tile { size: s, text: "Tangerang".into(), ..Tile::new("weather") };
        shot("weather", vec![tile(Small), tile(Wide), tile(Large)], 4, "frosted");
        for (name, code, day, rain) in [("weather_rain", 51u32, true, Some((17u32, 81u32))), ("weather_night", 0, false, None), ("weather_storm", 95, true, None)] {
            WX.with(|w| *w.borrow_mut() = Some(Weather { dusk: 0.,  place: "Tangerang".into(), temp: if day { 31.9 } else { 26.0 }, code, day, hi: 33.0, lo: 25.0, precip: 0.03, wind_x: 0., rain_at: rain }));
            shot(name, vec![tile(Small), tile(Wide)], 4, "frosted");
        }
        WX.with(|w| *w.borrow_mut() = None);
    }

    #[test]
    #[ignore]
    fn rain_motion_preview() {
        use crate::widget_cfg::Tile;
        use std::io::Write;
        crate::i18n::set("zh-CN");
        gfx::load_fonts();
        unsafe { let _=windows::Win32::System::Com::CoInitializeEx(None,windows::Win32::System::Com::COINIT_APARTMENTTHREADED); }
        let mut tile=Tile::new("weather");
        tile.text="杭州".into();
        let mut w=fake(WidgetCfg {tiles:vec![tile],glass:"frosted".into(),..WidgetCfg::default()});
        w.s=2.;
        w.size=(416,416);
        w.rects=vec![(44.,44.,328.,328.)];
        w.pos=(180,210);
        w.cfg.scale=1.;
        w.build_glass();
        let wx=Weather { dusk: 0., place:"杭州".into(),temp:6.,code:61,day:false,hi:8.,lo:4.,precip:0.5,wind_x:0.22,rain_at:Some((7,85))};
        let pm=w.draw_all(&data(1,Some(Ok(wx)))).unwrap();
        let bg=gfx::widget_wallpaper(w.pos,416,416).unwrap();
        let mut video=std::io::BufWriter::new(std::fs::File::create("target/rain.bgra").unwrap());
        let mut frame=pm.clone();
        let mut out=bg.clone();
        for index in 0..180 {
            frame.data_mut().copy_from_slice(pm.data());
            card_rain(&mut frame.as_mut(),w.rects[0],2.,index as f64/45.,0.22,rain_strength(61,0.5));
            out.data_mut().copy_from_slice(bg.data());
            gfx::over_sparse(out.data_mut(),frame.data());
            if index==48 {assert!(gfx::save_png("target/rain-still.png",416,416,out.data()));}
            video.write_all(out.data()).unwrap();
        }
    }

    #[test]
    fn rain_is_time_based_and_clipped() {
        assert!(rain_strength(61,0.2)<rain_strength(65,4.));
        for u in [0.7,1.,1.5,2.] {
            let side=(208.*u) as u32;
            let mut p=Pixmap::new(side,side).unwrap();
            let mut prev=vec![0;p.data().len()];
            for i in 0..24 {
                p.data_mut().fill(0);
                card_rain(&mut p.as_mut(),(22.*u,22.*u,164.*u,164.*u),u,86400.*3.+i as f64/45.,-1.,0.75);
                assert!(p.data()!=prev.as_slice());
                for (j,c) in p.data().chunks_exact(4).enumerate().filter(|(_,p)|p[3]>0) {
                    let x=(j%side as usize) as f32/u;
                    let y=(j/side as usize) as f32/u;
                    assert!((20.0..188.).contains(&x) && (20.0..188.).contains(&y));
                    assert!(c[..3].iter().all(|v|*v<=c[3]));
                }
                prev.copy_from_slice(p.data());
            }
        }
    }

    #[test]
    #[ignore]
    fn desktop_material_preview() {
        crate::i18n::set("zh-CN");
        gfx::load_fonts();
        use crate::widget_cfg::Tile;
        unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED); }
        let mut tiles:Vec<_> = ["date","battery","clock","system","weather","digital_clock"].into_iter().map(Tile::new).collect();
        tiles[4].text="杭州".into();
        let mut w = fake(WidgetCfg { tiles, columns:3, glass:"frosted".into(), ..WidgetCfg::default() });
        w.place();
        w.pos = (0,30);
        w.build_glass();
        let wx = Weather { dusk: 0.,  place:"杭州".into(),temp:6.,code:61,day:false,hi:8.,lo:4.,precip:0.5,wind_x:0.,rain_at:None };
        let pm = w.draw_all(&data(6,Some(Ok(wx)))).unwrap();
        let mut bg = gfx::widget_wallpaper(w.pos,pm.width(),pm.height()).unwrap();
        bg.draw_pixmap(0,0,pm.as_ref(),&PixmapPaint::default(),Transform::identity(),None);
        assert!(gfx::save_png("target/material.png",bg.width(),bg.height(),bg.data()));
        let rect=w.rects[5];
        let mut light=Light::new((rect.0+rect.2*0.8,rect.1+rect.3*0.86));
        light.power=1.;
        w.light=Some(light);
        let fg=w.draw_all(&data(6,Some(Ok(Weather { dusk: 0.,  place:"杭州".into(),temp:6.,code:61,day:false,hi:8.,lo:4.,precip:0.5,wind_x:0.,rain_at:None })))).unwrap();
        let mut light=w.light.take().unwrap();
        light.foreground=Some(fg);
        let mut frame=pm.clone();
        for (name,f) in [("left",0.1),("right",0.85)] {
            light.point=(rect.0+rect.2*f,rect.1+rect.3*0.72);
            light.paint(frame.data_mut(),w.glass.as_ref().unwrap(),rect,w.u());
            let mut bg=gfx::widget_wallpaper(w.pos,pm.width(),pm.height()).unwrap();
            bg.draw_pixmap(0,0,frame.as_ref(),&PixmapPaint::default(),Transform::identity(),None);
            assert!(gfx::save_png(&format!("target/refraction-{name}.png"),bg.width(),bg.height(),bg.data()));
        }
    }

    #[test]
    #[ignore]
    fn tahoe_sample() {
        use crate::widget_cfg::{Size::*,Tile};
        crate::i18n::set("zh-CN");
        gfx::load_fonts();
        WX.with(|w| *w.borrow_mut()=Some(Weather{dusk:0.,place:"杭州".into(),temp:6.,code:61,day:true,hi:8.,lo:4.,precip:0.12,wind_x:0.,rain_at:None}));
        shot("tahoe",vec![Tile{size:Small,..Tile::new("clock")},Tile{size:Small,..Tile::new("date")},Tile{size:Wide,text:"杭州".into(),..Tile::new("weather")}],4,"frosted");
        WX.with(|w|*w.borrow_mut()=None);
    }

    #[test]
    #[ignore]
    fn widgets_snapshot() {
        use crate::widget_cfg::{Size::*, Tile};
        let tile = |k: &str, s| Tile { size: s, text: if k == "weather" { "Tangerang".into() } else { String::new() }, ..Tile::new(k) };
        shot("small", ["clock", "digital_clock", "date", "month", "battery", "system", "countdown", "now_playing", "ai_usage", "notes", "tasks", "weather"].iter().map(|k| tile(k, Small)).collect(), 4, "frosted");
        shot("wide", ["clock", "digital_clock", "date", "battery", "system", "countdown", "now_playing", "ai_usage", "notes", "tasks", "weather", "month"].iter().map(|k| tile(k, Wide)).collect(), 4, "clear");
        shot("large", ["date", "month", "now_playing", "tasks", "notes", "ai_usage", "weather", "countdown"].iter().map(|k| tile(k, Large)).collect(), 4, "dark");
        shot("vivid", ["clock", "digital_clock", "date", "month", "battery", "system", "countdown", "now_playing", "ai_usage", "notes", "tasks", "weather"].iter().map(|k| tile(k, Small)).collect(), 4, "vivid");
        shot("tinted", vec![tile("clock", Small), tile("countdown", Wide), tile("weather", Small), tile("tasks", Large), tile("notes", Wide)], 3, "tinted");
    }
}
