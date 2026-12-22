//! Click-through precipitation in the menu strip. No fullscreen surface or per-particle windows.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Instant;

#[cfg(test)]
use tiny_skia::{Color, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::Surface;

/// DIPs: the menu bar's height, and how far under it the flakes fade out
const BAR: f32 = 30.0;
const FADE: f32 = 16.0;
const FRAME_MS: u32 = 16;
const TIMER: usize = 1;
use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
thread_local! {
    static CLOCK: std::cell::Cell<Option<HANDLE>> = const { std::cell::Cell::new(None) };
}
#[cfg(test)]
static FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn stop_clock(hwnd: HWND) {
    unsafe {
        if let Some(h) = CLOCK.with(|c| c.take()) { let _ = CloseHandle(h); }
        let _ = KillTimer(hwnd, TIMER);
    }
}

fn interval(idle_ms:u32)->u32{
    if idle_ms>=120_000 {80} else if idle_ms>=45_000 {50} else if idle_ms>=12_000 {32} else {FRAME_MS}
}
#[test]
fn precipitation_throttle_recovers(){
    assert_eq!([0,11999,12000,45000,120000,1].map(interval),[16,16,32,50,80,16]);
}
thread_local!{static PERIOD:std::cell::Cell<u32>=const{std::cell::Cell::new(FRAME_MS)};}
fn start_clock(hwnd: HWND,ms:u32) {
    PERIOD.with(|p|p.set(ms));
    unsafe {
        if let Ok(h) = CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) {
            if SetWaitableTimer(h, &(-10_000 * ms as i64), ms as i32, None, None, false).is_ok() {
                CLOCK.with(|c| c.set(Some(h)));
                return;
            }
            let _ = CloseHandle(h);
        }
        SetTimer(hwnd, TIMER, ms, None);
    }
}

const WM_SNOW_RUN: u32 = WM_APP + 1; // wparam 1 = run, 0 = pause
const WM_SNOW_QUIT: u32 = WM_APP + 2;
/// re-read the screen once the current borrow is done (a display change can arrive mid-frame)
const WM_SNOW_LAYOUT: u32 = WM_APP + 3;

static HWND_SNOW: AtomicIsize = AtomicIsize::new(0);
/// the thread is up (or on its way): a second set(true) before its window exists must not start another
static ALIVE: AtomicBool = AtomicBool::new(false);
/// what the last set() asked for, so calling it on every dock refresh costs nothing
static WANT: AtomicBool = AtomicBool::new(false);
static PAUSED: AtomicBool = AtomicBool::new(false);
static MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

static WIND: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-32);
fn wind() -> f32 { WIND.load(Ordering::Relaxed) as f32 / 100. }

static PITCH: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(24);

static DENSITY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(100);
static LIGHT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(100);
static STORM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static THAW_END: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn clock_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}
pub(crate) fn density() -> f32 { DENSITY.load(Ordering::Relaxed) as f32 / 100. }

pub(crate) fn snow_density(code: u32, mm: f64) -> f32 {
    let base = match code { 71|77|85 => 0.68, 75|86 => 1.32, _ => 0.94 };
    base + 0.18 * (mm as f32).clamp(0.,1.)
}
pub(crate) fn ambient(day: bool, dusk: f32) -> f32 {
    (if day { 1. } else { 0.76 }) + 0.09*dusk.clamp(0.,1.)
}
// A single broad pulse on the local cloud and rim. No extra timers or screen overlay.
fn pulse(seconds: f64) -> f32 {
    let t = ((seconds+7.).rem_euclid(19.) as f32 - 0.52)/0.52;
    (1.-t*t).max(0.).powi(3)
}
pub(crate) fn lightning() -> f32 { pulse(clock_ms() as f64/1000.) }

fn melt_beads(pm: &mut tiny_skia::PixmapMut, r: Rim, edge: f32, seed: u32) {
    let remaining = THAW_END.load(Ordering::Relaxed).saturating_sub(clock_ms());
    if remaining == 0 { return; }
    draw_melt(pm,r,edge,seed,9. - remaining as f32/1000.);
}

fn draw_melt(pm: &mut tiny_skia::PixmapMut, r: Rim, edge: f32, seed: u32, age: f32) {
    let s = r.scale;
    for i in 0..(r.width as f32/(34.*s)) as u32 {
        let k = seed ^ i.wrapping_mul(196613);
        let t = (age-5.8*hash(k))/3.1;
        if !(0.0..1.0).contains(&t) { continue; }
        let x = (24.+34.*i as f32+14.*hash(k^33))*s;
        if x > r.width as f32-22.*s { continue; }
        let y = edge+s*(0.6+18.*t.powi(3));
        let a = (t*std::f32::consts::PI).sin();
        particle(pm,(x,y),(0.,-4.*t*t*s),1.32*s,[77,53,35],a*92.);
        particle(pm,(x-0.35*s,y),(0.,-s*t),0.8*s,[255,242,219],a*217.);
    }
}
#[test]
fn light_and_precipitation_limits() {
    let r = Rim { left:0,top:680,width:900,height:48,scale:1.,alpha:255 };
    let mut pm = tiny_skia::Pixmap::new(900,120).unwrap();
    draw_melt(&mut pm.as_mut(),r,72.,45,3.5);
    assert!(pm.data().chunks_exact(4).any(|c| c[3]>80));
    assert!(pm.data()[92*900*4..].iter().all(|&p| p==0));
    pm.data_mut().fill(0);
    draw_melt(&mut pm.as_mut(),r,72.,45,9.);
    assert!(pm.data().iter().all(|&p| p==0));
    assert!(snow_density(71,0.) < snow_density(73,0.5));
    assert!(snow_density(73,0.5) < snow_density(75,1.));
    assert!(ambient(false,0.) < ambient(true,0.));
    assert_eq!(pulse(0.),0.);
    assert!((pulse(12.52)-1.).abs()<0.001);
    assert_eq!(pulse(13.1),0.);
}

fn rain_spacing(mm: f64) -> u8 {
    if mm < 0.15 { 31 } else if mm < 0.75 { 24 } else if mm < 2. { 20 } else { 17 }
}

pub fn snowing() -> bool { MODE.load(Ordering::Relaxed) == 2 }

fn effect(mode: &str, code: Option<u32>) -> u8 {
    match mode {
        "rain" => 1,
        "snow" => 2,
        "weather" => match code.map(crate::widget_data::describe) {
            Some((_, 4 | 6)) => 1,
            Some((_, 5)) => 2,
            _ => 0,
        },
        _ => 0,
    }
}

#[test]
fn follows_weather_or_manual_override() {
    assert_eq!([0.,0.3,1.,4.].map(rain_spacing), [31,24,20,17]);
    for c in [0, 2, 3, 45, 48] { assert_eq!(effect("weather", Some(c)), 0); }
    for c in [51, 61, 65, 80, 95] { assert_eq!(effect("weather", Some(c)), 1); }
    for c in [71, 75, 85, 86] { assert_eq!(effect("weather", Some(c)), 2); }
    assert_eq!(effect("weather", None), 0);
    assert_eq!(effect("rain", None), 1);
    assert_eq!(effect("snow", Some(65)), 2);
    assert_eq!(effect("off", Some(71)), 0);
}

pub fn sync(cfg: &crate::config::Config) -> bool {
    thread_local! {
        static CITY: std::cell::RefCell<(u32, String)> = std::cell::RefCell::new((u32::MAX, String::new()));
    }
    let reading = if cfg.precipitation == "weather" && !cfg.reduce_motion {
        CITY.with(|cache| {
            let mut slot = cache.borrow_mut();
            let generation = crate::widget_cfg::saves();
            if slot.0 != generation {
                let city = crate::widget_cfg::WidgetCfg::load().tiles.into_iter()
                    .find(|t| t.kind == "weather" && !t.text.trim().is_empty()).map(|t| t.text).unwrap_or_default();
                *slot = (generation, city);
            }
            crate::widget_data::weather(&slot.1).0.and_then(Result::ok).map(|w| (w.code,w.precip,w.wind_x,w.day,w.dusk))
        })
    } else { None };
    let code = reading.map(|r| r.0);
    WIND.store(reading.map_or(-32,|r| (r.2*100.) as i32),Ordering::Relaxed);
    PITCH.store(reading.map_or(24, |r| rain_spacing(r.1)), Ordering::Relaxed);
    let mode = if cfg.reduce_motion { 0 } else { effect(&cfg.precipitation, code) };
    DENSITY.store(reading.map_or(100, |r| (100.*snow_density(r.0,r.1)) as u8),Ordering::Relaxed);
    LIGHT.store(reading.map_or(100, |r| (100.*ambient(r.3,r.4)) as u8),Ordering::Relaxed);
    STORM.store(matches!(code,Some(95..=99)),Ordering::Relaxed);
    let previous = MODE.swap(mode, Ordering::SeqCst);
    let changed = previous != mode;
    if changed {
        let end = if previous==2 && mode==1 && reading.is_some() { clock_ms()+9000 } else { 0 };
        THAW_END.store(end, Ordering::Relaxed);
    }
    set(mode != 0);
    changed
}

// Share just the dock rectangle for water refraction. No desktop capture.
#[derive(Clone, Copy)]
pub struct Rim {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f32,
    pub alpha: u8,
}

type Layer = (isize, Rim, std::sync::Arc<Vec<u8>>);
static RIMS: std::sync::Mutex<Vec<Layer>> = std::sync::Mutex::new(Vec::new());

pub fn dock_rim(hwnd: HWND, rim: Option<Rim>, source: Option<(&mut Surface,i32,i32)>) {
    let id = hwnd.0 as isize;
    let mut list = RIMS.lock().unwrap_or_else(|e| e.into_inner());
    match rim.filter(|r| r.alpha > 0 && r.width > 0) {
        None => list.retain(|(key, _, _)| *key != id),
        Some(r) => {
            let i = list.iter().position(|v| v.0==id).unwrap_or_else(|| {
                list.push((id,r,Default::default()));
                list.len()-1
            });
            let (_,geometry,shared) = &mut list[i];
            *geometry = r;
            if MODE.load(Ordering::Relaxed)!=1 {
                if !shared.is_empty() { *shared=Default::default(); }
                return;
            }
            let Some((sf,x,y))=source else { return };
            let (left,top)=(r.left-x,r.top-y);
            if left<0 || top<0 || left+r.width>sf.w as i32 || top+r.height>sf.h as i32 ||
                r.height<=0 || r.width as i64*r.height as i64>524288 {
                *shared=Default::default();
                return;
            }
            let stride=sf.w as usize*4;
            let span=r.width as usize*4;
            let src=sf.bytes();
            // Never clone an old image just to overwrite it if a frame is still being read.
            if std::sync::Arc::strong_count(shared)>1 { *shared=Default::default(); }
            let dst=std::sync::Arc::make_mut(shared);
            dst.resize(span*r.height as usize,0);
            for (row,out) in dst.chunks_exact_mut(span).enumerate() {
                let at=(top as usize+row)*stride+left as usize*4;
                out.copy_from_slice(&src[at..at+span]);
            }
        }
    }
}

struct RainStrip {
    dock: isize,
    hwnd: HWND,

}

impl Drop for RainStrip {
    fn drop(&mut self) {
        unsafe { let _ = DestroyWindow(self.hwnd); }
    }
}

thread_local! {
    static SNAPSHOT: std::cell::RefCell<Vec<Layer>> = const { std::cell::RefCell::new(Vec::new()) };
    static RAIN_BUFFER: std::cell::RefCell<Option<Surface>> = const { std::cell::RefCell::new(None) };
    static STRIPS: std::cell::RefCell<Vec<RainStrip>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn draw_strips(raining: bool, seconds: f64) {
    STRIPS.with(|state| {
        let mut strips = state.borrow_mut();
        // UpdateLayeredWindow copies the presented area synchronously. Reuse
        // one scratch bitmap across displays, including mixed DPI layouts.
        let mut buffer = RAIN_BUFFER.take();
        if !raining && !snowing() { strips.clear(); return; }
        let mut rims = SNAPSHOT.take();
        rims.clone_from(&RIMS.lock().unwrap_or_else(|e| e.into_inner()));
        strips.retain(|s| rims.iter().any(|(id, _, _)| *id == s.dock));
        let Some(width_max) = rims.iter().map(|(_,r,_)| r.width as u32).max() else { return };
        let extra = |r: &Rim| if raining { r.height.max(2) as u32 } else { 4 };
        let height_max = rims.iter().map(|(_,r,_)| (72. * r.scale).ceil() as u32 + extra(r)).max().unwrap();
        let cap = width_max.next_multiple_of(128);
        if buffer.as_ref().is_none_or(|s| s.w < width_max || s.h < height_max ||
            s.w > cap + 512 || s.h > height_max + 64) {
            if let Some(next) = Surface::new(cap, height_max) { buffer = Some(next); }
        }
        for &(id, r, ref texture) in &rims {
            let edge = (72.0 * r.scale).ceil() as i32;
            let h = edge as u32 + extra(&r);
            let width = r.width as u32;
            let Some(sf) = buffer.as_mut().filter(|s| s.w >= width && s.h >= h) else { continue };
            let strip = match strips.iter_mut().find(|s| s.dock == id) {
                Some(s) => s,
                None => {

                    let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
                    let Ok(hwnd) = (unsafe { CreateWindowExW(ex, w!("STATIC"), w!("Dock rain"), WS_POPUP,
                        0, 0, 1, 1, HWND::default(), HMENU::default(), None, None) }) else { continue };
                    strips.push(RainStrip { dock: id, hwnd });
                    strips.last_mut().unwrap()
                }
            };
            let pitch=sf.w as usize*4;
            let used = pitch * h as usize;
            if width*4 < sf.w*3 {
                for row in sf.bytes()[..used].chunks_exact_mut(pitch) {
                    row[..width as usize*4].fill(0);
                }
            } else { sf.bytes()[..used].fill(0); }
            if raining {
                glass_water(&mut sf.pixmap(), r, edge as f32, seconds, id as u32, texture);
                draw_rain(&mut sf.pixmap(), r, edge as f32, seconds, id as u32);
                melt_beads(&mut sf.pixmap(), r, edge as f32, id as u32);
                if STORM.load(Ordering::Relaxed) {
                    let flash = lightning();
                    if flash > 0. {
                        let w = r.width as f32;
                        particle(&mut sf.pixmap(),(0.27*w,edge as f32),(0.46*w,0.),3.*r.scale,[255,219,193],36.*flash);
                    }
                }
            } else {
                dock_flurries(&mut sf.pixmap(), r, edge as f32, seconds, id as u32, wind());
            }
            // Keep an explicit destination and size: on some compositor paths
            // a successful pixel-only update can leave the previous frame visible.
            sf.present_part_alpha(strip.hwnd, (r.left, r.top - edge), (0, 0), r.width, h as i32, r.alpha);
            unsafe {
                if !IsWindowVisible(strip.hwnd).as_bool() { let _ = ShowWindow(strip.hwnd, SW_SHOWNOACTIVATE); }
            }
        }
        rims.clear();
        RAIN_BUFFER.set(buffer);
        SNAPSHOT.set(rims);
    });
}

// Analytic trajectories anchored to screen DIPs. Hovering changes the clip,
// never the speed or the spacing. A short fade settles each flake into the drift.
fn dock_flurries(pm: &mut tiny_skia::PixmapMut, r: Rim, edge: f32, seconds: f64, seed: u32, breeze: f32) {
    let s = r.scale;
    let left = r.left as f32 / s;
    let width = r.width as f32 / s;
    // A spatial wind field shared by nearby flakes, independent of Dock width.
    let pitch = 24./density();
    let light = LIGHT.load(Ordering::Relaxed) as f32 / 100.;
    let wind_phase=(seconds*0.93).rem_euclid(std::f64::consts::TAU) as f32;
    let slow=(seconds*0.52).rem_euclid(std::f64::consts::TAU) as f32;
    let padding=(85./pitch).ceil() as i32;
    for lane in (left/pitch).floor() as i32-padding..=((left+width)/pitch).ceil() as i32+padding {
        let key=seed ^ (lane as u32).wrapping_mul(31337);
        let depth=hash(key ^ 0x735a).powf(1.45);
        let period=5.1-3.65*depth+hash(key ^ 5)*0.82;
        let clock=seconds/period as f64 + hash(key ^ 17) as f64;
        let event=key ^ (clock.floor() as u32).wrapping_mul(127);
        let u=clock.fract() as f32;
        let phase=hash(event ^ 23)*std::f32::consts::TAU+u*(4.+6.*hash(key ^ 61));
        let anchor=(lane as f32+hash(event)*1.55-0.275)*pitch;
        let gust=(wind_phase+anchor*0.009).sin()*5.2+(slow-anchor*0.016).cos()*3.4;
        let drift=(gust+(2.6+depth*4.1)*phase.sin())*(1.-u*u);
        let x=anchor-left+breeze*53.*(u-1.)+drift;
        let margin=x.min(width-x);
        if margin<=19. {continue;}
        let fade=((margin-19.)/12.).min(1.)*(u*5.).min(1.)*((1.-u)*12.).min(1.);
        let y=edge+s*(-69.+66.*u+phase.cos()*3.2*u*(1.-u));
        let pos=(x*s,y);
        let opacity=light*fade*(0.38+0.42*depth)*(0.84+0.16*phase.cos());
        if depth>0.83 {
            // Broad defocused foreground, never a hard six-point star.
            let r=(2.1+hash(event ^ 92)*1.45)*s;
            stroke_layers(pm,pos,(0.,0.4*s),[
                (r*1.2,[255,240,225],opacity*19.),
                (r*0.82,[255,246,235],opacity*46.),
                (r*0.49,[255,252,248],opacity*87.),
                (r*0.24,[255;3],opacity*62.)]);
        } else {
            let radius=(0.72+1.36*depth)*s;
            snow_crystal(pm,pos,radius,opacity,phase);
        }
    }
}

pub(crate) fn snow_crystal(pm: &mut tiny_skia::PixmapMut, pos: (f32,f32), radius: f32, alpha: f32, phase: f32) {
    let a = alpha * (0.91 + 0.09*(phase*1.71).cos());
    // Three diameters share a single rotation. Resolve the facets only
    // where the display actually has enough pixels for them.
    let facets = ((radius-1.35)/1.7).clamp(0.,1.)*0.65;
    stroke_layers(pm, pos, (0.,0.), [
        (radius*1.2, [255,241,228], a*30.),
        (radius*(0.92-0.36*facets), [255,249,242], a*143.),
        (radius*0.37, [255;3], a*224.),
    ]);
    if facets > 0. {
        let (dy,dx) = (phase*0.41).sin_cos();
        let (u,v) = (dx*0.8660254,dy*0.8660254);
        for (x,y) in [(dx,dy),(0.5*dx-v,0.5*dy+u),(0.5*dx+v,0.5*dy-u)] {
            let (x,y) = (x*radius*1.23, y*radius*1.23);
            particle(pm, (pos.0-x,pos.1-y), (2.*x,2.*y), radius*0.135, [255;3], a*225.*facets);
        }
    }
}

#[test]
fn flurries_follow_time_and_stay_above_icons() {
    for scale in [1.,1.25,2.] {
        let rim = Rim { left:-1800, top:700, width:1200, height:60, scale, alpha:255 };
        let mut p = tiny_skia::Pixmap::new(1200,170).unwrap();
        let edge = 72.*scale;
        dock_flurries(&mut p.as_mut(),rim,edge,86400.,44,0.32);
        let one = p.clone();
        p.data_mut().fill(0);
        dock_flurries(&mut p.as_mut(),rim,edge,86400.016,44,0.32);
        assert!(one.data()!=p.data());
        assert!(p.data()[(edge as usize+4)*4800..].iter().all(|&v|v==0));
        assert!(p.data().chunks_exact(4).all(|p|p[..3].iter().all(|&v|v<=p[3])));
    }
}

fn draw_rain(pm: &mut tiny_skia::PixmapMut, r: Rim, edge: f32, seconds: f64, seed: u32) {
    let scale = r.scale;
    let stride = pm.width() as i32;
    let light = LIGHT.load(Ordering::Relaxed) as f32 / 100.;
    let slope = 0.21*wind() + 0.018*(seconds*0.93).sin() as f32;
    let height = pm.height() as i32;
    let pixels = pm.data_mut();
    // Subpixel coverage keeps fine streaks moving smoothly at fractional DPI.
    let mut dot = |x: f32, y: f32, radius: f32, alpha: f32| {
        if alpha < 1. { return; }
        let (x, y, rad) = (x * scale, edge + y * scale, radius * scale + 0.5);
        for py in ((y-rad).floor() as i32).max(0)..((y+rad).ceil() as i32).min(height) {
            for px in ((x-rad).floor() as i32).max(0)..((x+rad).ceil() as i32).min(r.width) {
                let d = ((px as f32 + 0.5-x).powi(2) + (py as f32 + 0.5-y).powi(2)).sqrt();
                let a = (light * alpha * (rad-d).clamp(0.,1.)) as u8;
                let i = ((py * stride + px) * 4) as usize;
                if pixels[i+3] < a {
                    pixels[i..i+4].copy_from_slice(&[a, (a as u16*236/255) as u8, (a as u16*204/255) as u8, a]);
                }
            }
        }
    };
    // Anchor lanes to screen coordinates. Magnification reveals more rain without stretching it.
    let left = r.left as f32 / scale;
    let width = r.width as f32 / scale;
    let pitch = PITCH.load(Ordering::Relaxed) as f32;
    for lane in (left/pitch).floor() as i32..=((left+width)/pitch).ceil() as i32 {
        let (key, period, time, speed) = rain_lane(lane, seed, seconds);
        let depth = hash(key);
        let age = time.fract() as f32 * period;
        let event = key ^ (time as u32).wrapping_mul(71);
        let x = (lane as f32 + hash(event)) * pitch - left;
        let slope = slope * (0.8 + 0.38*depth) + (hash(event ^ 83)-0.5)*0.025;
        if x < 22. || x > width - 22. { continue; }
        let t = age - 70. / speed;
        let light = (58. + depth * 108.) * (0.75 + 0.25*hash(event ^ 97));
        if t < 0. {
            let y = t * speed;
            let length = 6. + depth * 10.;
            let count = (length * scale).ceil() as i32;
            for j in 0..count {
                let f = j as f32 / count as f32;
                let yy = y - f * length;
                dot(x + yy * slope, yy, 0.48 + depth * 0.25, light * (1.-f) * ((yy+70.)/22.).clamp(0.,1.));
            }
        } else if t < 0.21 {
            let u = t / 0.21;
            dot(x, -0.3, 1.55 - u, light * (1.-u));
            for side in [-1., 1.] {
                let k = event ^ if side < 0. { 141 } else { 237 };
                let impulse = (0.48 + 0.52*hash(k)) * (0.65 + 0.35*depth);
                let v = (u / impulse).min(1.);
                let rise = 30. * impulse * impulse * v * (1.-v);
                let dx = side * (0.45 + v * (3. + 8.*hash(k ^ 9))) + slope * v * 5.;
                dot(x + dx, -rise, 0.56 + 0.28*depth, light * (1.-v));
                if impulse > 0.68 {
                    dot(x + dx * 0.56, -rise * 0.44, 0.54, light * (1.-v)*0.78);
                }
            }
        }
    }
}

fn hash(v: u32) -> f32 {
    let v = (v ^ (v >> 16)).wrapping_mul(0x7feb352d);
    let v = (v ^ (v >> 15)).wrapping_mul(0x846ca68b);
    ((v ^ (v >> 16)) >> 8) as f32 / 16777216.
}

fn rain_lane(lane: i32, seed: u32, seconds: f64) -> (u32, f32, f64, f32) {
    let key = (lane as u32).wrapping_mul(31337) ^ seed;
    let depth = hash(key);
    let period = 0.56 + 0.49 * hash(key ^ 11);
    let time = seconds / period as f64 + hash(key ^ 23) as f64;
    (key, period, time, 170. + depth * 145.)
}

// Two smooth movements separated by a short contact-line pause.
pub(crate) fn bead_travel(run:f32) -> f32 {
    let slip=|a:f32| {let t=a.clamp(0.,1.); t*t*(3.-2.*t)};
    0.27*slip(run/0.38)+0.73*slip((run-0.43)/0.57)
}

#[test]
fn beads_never_flow_backwards() {
    assert_eq!(bead_travel(0.),0.);
    assert_eq!(bead_travel(1.),1.);
    for i in 1..=1000 {
        assert!(bead_travel(i as f32/1000.)>=bead_travel((i-1) as f32/1000.));
    }
}

// Reconstruct recent impacts from the same lanes as the falling drops.
// No particle history to grow, reset on resize, or catch up after sleep.
fn glass_water(pm: &mut tiny_skia::PixmapMut, r: Rim, edge: f32, seconds: f64, seed: u32, texture: &[u8]) {
    let scale = r.scale;
    let width = r.width as f32 / scale;
    let left = r.left as f32 / scale;
    let stride = pm.width() as usize;
    let bottom = (edge as i32 + r.height).min(pm.height() as i32);
    let pixels = pm.data_mut();
    let pitch = PITCH.load(Ordering::Relaxed) as f32;
    for lane in (left/pitch).floor() as i32..=((left+width)/pitch).ceil() as i32 {
        let (key, period, clock, speed) = rain_lane(lane, seed, seconds);
        let contact = 70. / speed;
        for back in 0..6 {
            let event = (clock.floor() as i64 - back) as u32;
            let k = key ^ event.wrapping_mul(71);
            let size = hash(k ^ 91);
            let life = 1.25 + 1.26 * hash(k ^ 31);
            let t = (clock.fract() as f32 + back as f32) * period - contact;
            if t >= 2.51 { break; }
            if t <= 0. || t >= life { continue; }
            let mut x = (lane as f32 + hash(k))*pitch - left;
            if x < 24. || x > width-24. { continue; }
            let u = t / life;
            let run = ((u - 0.23) / 0.77).max(0.);
            // Reconstruct a second impact in this lane. Nearby beads drift
            // together before the heavier drop breaks free of the rim.
            let next=(lane as f32+hash(key ^ event.wrapping_add(1).wrapping_mul(71)))*pitch-left;
            let merge=((t-period)/0.24).clamp(0.,1.)*(1.-(next-x).abs()/8.).max(0.);
            x+=(next-x)*merge*0.5;
            let slide = ((size+merge*0.18 - 0.68) / 0.32).clamp(0.,1.);
            let travel = slide * r.height as f32 / scale;
            let y = 1.4 + size + 3. * u + travel * (0.55*run*run+0.45*bead_travel(run));
            let radius = (0.74 + size * 1.35 + merge * 0.48) * (0.63 + 0.37 * (t*4.).min(1.));
            let tail = (y-1.).min(29. * slide * run);
            // A portion of the moving bead pins to the glass at a fixed
            // height. Its neck narrows as the heavier front runs away.
            let pin = 3. + travel * (0.12 + hash(k ^ 243)*0.26);
            let split = ((y-pin)/5.).clamp(0.,1.) * slide;
            let wet_start = if split > 0. { (y-tail).min(pin) } else { y-tail };
            let fade = (t*10.).min(1.) * ((1.-u)*4.).min(1.);
            let drift = hash(k ^ 7)*0.22 - 0.11;
            let start = (edge + (wet_start-radius*1.6)*scale).floor() as i32;
            let end = (edge + (y+radius+0.6)*scale).ceil() as i32;
            for py in start.max(edge as i32)..end.min(bottom-1) {
                let row = (py as f32 + 0.5 - edge)/scale;
                let dy = row-y;
                let center = (x + drift * row * (1.-0.012*row)) * scale;
                let extent = radius*scale+0.5;
                let residual = split * (1.-((row-pin)/(radius*0.66)).powi(2)).max(0.);
                let v = dy / (radius * if dy < 0. { 1. + 0.6*slide } else { 1. });
                for px in ((center-extent).floor() as i32).max(0)..((center+extent).ceil() as i32).min(r.width) {
                    let h = (px as f32 + 0.5-center)/(radius*scale);
                    let d = (h*h+v*v).sqrt();
                    let body = ((1.-d)*radius*scale+0.5).clamp(0.,1.);
                    let trail = if dy < 0. && tail > 0. {
                        (1.+dy/tail).max(0.) * (1.-h.abs()*1.45).max(0.)
                    } else { 0. };
                    // A dark meniscus, a tiny sky reflection and a bright lower lip.
                    let glint = (1.-((h+0.32).powi(2)+(v+0.42).powi(2))*4.).max(0.);
                    let bead = residual * (1.-(h*1.9).powi(2)).max(0.);
                    let light = body*(glint*172. + (v-0.21).max(0.)*150.) + trail*24. + bead*113.;
                    let shade = body*(26. + 58.*d);
                    let a = (fade*light.max(shade)) as u8;
                    let i = (py as usize*stride + px as usize)*4;
                    if a > pixels[i+3] {
                        let b = a as u16;
                        let mut color = if light > shade { [a,(b*243/255) as u8,(b*222/255) as u8,a] }
                                    else { [(b/4) as u8,(b/8) as u8,(b/16) as u8,a] };
                        if d<0.93 && !texture.is_empty() {
                            let sx=(center + (px as f32+0.5-center)*0.52).clamp(0.,(r.width-1) as f32) as usize;
                            let sy=((y+dy*0.52)*scale).clamp(0.,(r.height-1) as f32) as usize;
                            let sample=(sy*r.width as usize+sx)*4;
                            if let Some(texel)=texture.get(sample..sample+4) {
                                let strength=(fade*body*(1.-d)*155.) as u16;
                                for c in 0..4 {
                                    color[c]=(color[c] as u16+texel[c] as u16*strength/255*(255-b)/255) as u8;
                                }
                            }
                        }
                        pixels[i..i+4].copy_from_slice(&color);
                    }
                }
            }
        }
    }
}

#[test]
fn rain_stops_on_the_rim_and_changes_over_time() {
    for scale in [1., 1.25, 1.5, 2.] {
        let r = Rim { left: -1210, top: 650, width: 1100, height: (46.*scale) as i32, scale, alpha: 255 };
        let mut pm = tiny_skia::Pixmap::new(1280, 180).unwrap();
        let edge = 72. * scale;
        draw_rain(&mut pm.as_mut(), r, edge, 0.1, 42);
        assert!(pm.data().iter().any(|&v| v > 0));
        assert!(pm.data()[((edge+4.) as usize)*1280*4..].iter().all(|&v| v == 0));
        let before = pm.clone();
        pm.data_mut().fill(0);
        draw_rain(&mut pm.as_mut(), r, edge, 0.116, 42);
        assert!(pm.data() != before.data());
        let mut last = 0;
        for frame in [0., 0.1, 0.6, 360000.] {
            pm.data_mut().fill(0);
            glass_water(&mut pm.as_mut(), r, edge, frame, 42, &vec![255;r.width as usize*r.height as usize*4]);
            let mut sum = 0u64;
            for (i, p) in pm.data().chunks_exact(4).enumerate().filter(|(_,p)| p[3] > 0) {
                assert!(i%1280 < r.width as usize);
                assert!((edge as usize..edge as usize+r.height as usize).contains(&(i/1280)));
                assert!(p[..3].iter().all(|&c| c <= p[3]));
                sum += i as u64 * p[3] as u64;
            }
            assert!(sum > 0 && sum != last);
            last = sum;
        }
    }
}

// Analytic coverage for tiny rain streaks and flakes. BGRA source-over, no path allocations.
pub(crate) fn particle(pm: &mut tiny_skia::PixmapMut, at: (f32,f32), delta: (f32,f32),
                       radius: f32, color: [u8;3], alpha: f32) {
    stroke_layers(pm, at, delta, [(radius, color, alpha)]);
}

// A streak's shadow and highlight have identical centerlines. Calculate
// subpixel distance once, preserving the original source-over order.
fn stroke_layers<const N: usize>(pm: &mut tiny_skia::PixmapMut, at: (f32,f32), delta: (f32,f32),
                                  layers: [(f32,[u8;3],f32); N]) {
    let (x,y) = at;
    let (dx,dy) = delta;
    let r = layers[0].0 + 0.5;
    let inv = 1. / (dx*dx+dy*dy).max(0.0001);
    let w = pm.width() as i32;
    let h = pm.height() as i32;
    let data = pm.data_mut();
    let left = ((x+dx.min(0.)-r).floor() as i32).max(0);
    let right = ((x+dx.max(0.)+r).ceil() as i32).min(w);
    for j in ((y+dy.min(0.)-r).floor() as i32).max(0)..((y+dy.max(0.)+r).ceil() as i32).min(h) {
        let v = j as f32 + 0.5 - y;
        for i in left..right {
            let u = i as f32 + 0.5 - x;
            let t = ((u*dx+v*dy)*inv).clamp(0.,1.);
            let d = ((u-t*dx).powi(2)+(v-t*dy).powi(2)).sqrt();
            if d >= r { continue; }
            let off = ((j*w+i)*4) as usize;
            let p = &mut data[off..off+4];
            for (radius,color,alpha) in layers {
                let a = (alpha*(radius+0.5-d).clamp(0.,1.)) as u8 as u16;
                if a == 0 { continue; }
                for k in 0..3 {
                    p[k] = ((color[k] as u16*a + p[k] as u16*(255-a)+127)/255) as u8;
                }
                p[3] = (a + (p[3] as u16*(255-a)+127)/255) as u8;
            }
        }
    }
}

#[test]
fn streak_layers_match_separate_passes() {
    let mut a = tiny_skia::Pixmap::new(64,64).unwrap();
    let mut b = a.clone();
    for s in [1.,1.25,1.5,2.] {
        for n in -3..70 {
            let at = (n as f32+0.25, n as f32+0.875);
            let line = (-2.*s,-13.*s);
            let layers = [(0.85*s,[60,40,20],85.),(0.475*s,[255,220,174],209.)];
            stroke_layers(&mut a.as_mut(),at,line,layers);
            for (r,c,alpha) in layers { particle(&mut b.as_mut(),at,line,r,c,alpha); }
        }
        assert_eq!(a.data(),b.data());
    }
}

#[test]
fn clipped_particles_blend_over_clear_and_opaque_pixels() {
    let mut image = tiny_skia::Pixmap::new(21, 21).unwrap();
    for bg in [0, 255] {
        image.data_mut().fill(bg);
        for i in -1..23 {
            particle(&mut image.as_mut(), (i as f32, 12.), (2., -17.), 0.9, [255,220,174], 188.);
            particle(&mut image.as_mut(), (i as f32, 20.), (0., 0.), 1.4, [255;3], 133.);
        }
        assert!(image.data().chunks_exact(4).all(|p| p[3]>=bg && p[..3].iter().all(|&c| c<=p[3])));
        assert!(image.data().iter().any(|&c| c!=bg));
    }
}

struct Flake {
    x: f32,
    y: f32,
    r: f32,
    speed: f32,
    sway: f32,
    phase: f32,
    alpha: f32,
}

struct Snow {
    hwnd: HWND,
    surface: Option<Surface>,
    /// screen size in px, DIP scale
    w: i32,
    s: f32,
    flakes: Vec<Flake>,
    rng: u64,
    last: Instant,
    born: Instant,
    running: bool,
}

impl Snow {
    fn rand(&mut self) -> f32 {
        // xorshift64*: plenty for snow
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn new_flake(&mut self, anywhere: bool) -> Flake {
        let wd = self.w as f32 / self.s;
        let r = 0.82 + self.rand().powf(1.4) * 1.85;
        Flake {
            x: self.rand() * wd,
            y: if anywhere { self.rand() * (BAR + FADE) } else { -r - self.rand() * 10.0 },
            r,
            // bigger flakes are nearer, so they fall a little faster
            speed: 6.0 + r * r * 3.9 + self.rand() * 4.0,
            sway: 2.0 + self.rand() * 5.0,
            phase: self.rand() * std::f32::consts::TAU,
            alpha: 0.55 + self.rand() * 0.4,
        }
    }

    fn layout(&mut self) {

        let (w, _, s) = screen();
        self.w = w;
        self.s = s;
        let h = ((BAR + FADE) * s).ceil() as u32;
        self.surface = Surface::new(w.max(1) as u32, h.max(1));
        let n = ((w as f32 / s) / 45.0).round() as usize;
        self.flakes.clear();
        for _ in 0..n {
            let f = self.new_flake(true);
            self.flakes.push(f);
        }
    }

    fn frame(&mut self) {
        if !self.running{return;}
        if self.born.elapsed().as_secs()>5 {
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo,LASTINPUTINFO};
            let mut info=LASTINPUTINFO{cbSize:std::mem::size_of::<LASTINPUTINFO>() as u32,..Default::default()};
            unsafe{
                if GetLastInputInfo(&mut info).as_bool(){
                    let ms=interval(windows::Win32::System::SystemInformation::GetTickCount().wrapping_sub(info.dwTime));
                    if PERIOD.with(|p|p.get())!=ms {stop_clock(self.hwnd);start_clock(self.hwnd,ms);}
                }
            }
        }
        let dt = self.last.elapsed().as_secs_f32().min(0.085);
        let rain = MODE.load(Ordering::Relaxed) == 1;
        self.last = Instant::now();
        let t = self.born.elapsed().as_secs_f32();
        let bottom = BAR + FADE;
        let breeze = wind();
        let gust = (t*0.68).sin()*3.;
        let intensity = if rain { 1. } else { density() };
        let count = (self.w as f32/self.s/45.*intensity).round() as usize;
        self.flakes.truncate(count);
        while self.flakes.len()<count {
            let f = self.new_flake(false);
            self.flakes.push(f);
        }
        let span = (self.w as f32/self.s).max(1.);
        for i in 0..self.flakes.len() {
            let f = &mut self.flakes[i];
            if rain {
                f.y += (125.0 + f.r * 48.0) * dt;
                f.x += breeze*0.32*(125. + f.r*48.)*dt;
            } else {
                f.y += f.speed * dt;
                f.x += (breeze*(11.+5.*f.r) + gust)*dt;
            }
            if f.x < 0. || f.x >= span { f.x = f.x.rem_euclid(span); }
            if f.y - f.r > bottom {
                self.flakes[i] = self.new_flake(false);
            }
        }
        let Some(mut surf) = self.surface.take() else { return };
        surf.bytes().fill(0);
        self.draw(&mut surf.pixmap(), t);
        surf.present(self.hwnd, 0, 0);
        draw_strips(rain, self.born.elapsed().as_secs_f64());
        #[cfg(test)]
        FRAMES.fetch_add(1, Ordering::Relaxed);
        self.surface = Some(surf);
    }

    fn draw(&self, pm: &mut tiny_skia::PixmapMut, t: f32) {
        let s = self.s;

        let rain = MODE.load(Ordering::Relaxed) == 1;
        let light = LIGHT.load(Ordering::Relaxed) as f32/100.;
        for f in &self.flakes {
            let phase = t * (0.46 + f.r*0.19) + f.phase;
            let x = f.x + phase.sin() * f.sway + (t*0.81 + f.phase*0.31).sin()*1.65;
            // full strength in the bar, fading out below it
            let fade = if f.y <= BAR { 1.0 } else { (1.0 - (f.y - BAR) / FADE).max(0.0) };
            let a = (f.alpha * fade * light).min(1.);
            if a < 0.02 {
                continue;
            }
            if rain {
                let len = (3.5 + f.r * 2.4)*s;
                let line = (-len*0.32*wind(),-len);
                stroke_layers(pm, (x*s,f.y*s), line, [
                    (0.85*s, [60,40,20], a*90.), (0.475*s, [255,220,174], a*215.)
                ]);
            } else {
                particle(pm, (x*s,(f.y+0.5)*s), (0.,0.), (f.r*0.83+0.4)*s, [50,33,18], a*48.);
                if f.r>2.28 {
                    stroke_layers(pm,(x*s,f.y*s),(0.,0.36*s),[
                        (f.r*s*1.3,[255,240,228],a*24.),
                        (f.r*s*0.81,[255,248,239],a*54.),
                        (f.r*s*0.44,[255;3],a*123.)]);
                } else { snow_crystal(pm,(x*s,f.y*s),f.r*s,a,phase); }
            }
        }
    }

    fn set_running(&mut self, on: bool) {
        if on == self.running {
            return;
        }
        self.running = on;
        unsafe {
            if on {
                if self.surface.is_none() {
                    self.layout();
                }
                self.last = Instant::now();
                start_clock(self.hwnd,FRAME_MS);
                self.frame();
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                // above the menu bar, which is topmost too
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            } else {
                STRIPS.with(|state| state.borrow_mut().clear());
                RAIN_BUFFER.set(None);
                self.surface = None;
                stop_clock(self.hwnd);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
}

fn screen() -> (i32, i32, f32) {
    let (w, h, dpi) = crate::dock::primary_screen();
    ((w * dpi).round() as i32, (h * dpi).round() as i32, dpi as f32)
}

thread_local! {
    static SNOW: std::cell::RefCell<Option<Snow>> = const { std::cell::RefCell::new(None) };
}

/// Run f on the snow state. Win32 calls made while it is borrowed (ShowWindow, SetWindowPos,
/// UpdateLayeredWindow) can deliver sent messages such as WM_DISPLAYCHANGE straight back into wndproc;
/// a second borrow_mut there panicked and, inside an extern "system" callback, aborted the whole app.
/// So a re-entrant call returns false instead of borrowing.
fn with_snow(f: impl FnOnce(&mut Snow)) -> bool {
    SNOW.with(|s| match s.try_borrow_mut() {
        Ok(mut g) => {
            if let Some(s) = g.as_mut() {
                f(s);
            }
            true
        }
        Err(_) => false,
    })
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            with_snow(|s| s.frame());
        }
        WM_SNOW_RUN => {
            if !with_snow(|s| s.set_running(WANT.load(Ordering::SeqCst) && !PAUSED.load(Ordering::SeqCst))) {
                let _ = PostMessageW(h, WM_SNOW_RUN, wp, lp);
            }
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SNOW_LAYOUT => {
            if !with_snow(|s| s.layout()) {
                let _ = PostMessageW(h, WM_SNOW_LAYOUT, WPARAM(0), LPARAM(0));
            }
        }
        WM_SNOW_QUIT => {
            if !WANT.load(Ordering::SeqCst) { let _ = DestroyWindow(h); }
        }
        WM_DESTROY => {
            HWND_SNOW.store(0, Ordering::SeqCst);
            ALIVE.store(false, Ordering::SeqCst);
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    LRESULT(0)
}

/// Start or stop the snow. Cheap to call again with the same value.
pub fn set(on: bool) {
    if WANT.swap(on, Ordering::SeqCst) == on && (!on || ALIVE.load(Ordering::SeqCst)) {
        return;
    }
    let h = HWND_SNOW.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), if on { WM_SNOW_RUN } else { WM_SNOW_QUIT }, WPARAM(1), LPARAM(0));
        }
        return;
    }
    if !on || ALIVE.swap(true, Ordering::SeqCst) {
        return;
    }
    if std::thread::Builder::new().name("snow".into()).spawn(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: w!("MacDockSnow"), ..Default::default() };
        RegisterClassW(&wc);
        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let Ok(hwnd) = CreateWindowExW(ex, w!("MacDockSnow"), w!(""), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None) else {
            ALIVE.store(false, Ordering::SeqCst);
            return;
        };
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x9E37) | 1;
        SNOW.with(|s| *s.borrow_mut() = Some(Snow { hwnd, surface: None, w: 0, s: 1.0, flakes: Vec::new(), rng: seed, last: Instant::now(), born: Instant::now(), running: false }));
        HWND_SNOW.store(hwnd.0 as isize, Ordering::SeqCst);
        SNOW.with(|s| {
            if let Some(s) = s.borrow_mut().as_mut() {
                if !WANT.load(Ordering::SeqCst) {
                    let _ = PostMessageW(hwnd, WM_SNOW_QUIT, WPARAM(0), LPARAM(0));
                } else { s.set_running(!PAUSED.load(Ordering::SeqCst)); }
            }
        });
        let mut m = MSG::default();
        'pump: loop {
            while PeekMessageW(&mut m, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                if m.message == WM_QUIT { break 'pump; }
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            if let Some(timer) = CLOCK.with(|c| c.get()) {
                let signal = MsgWaitForMultipleObjectsEx(Some(&[timer]), u32::MAX, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                if signal == WAIT_OBJECT_0 { with_snow(|s| s.frame()); }
                else if signal.0 == u32::MAX {
                    stop_clock(hwnd);
                    SetTimer(hwnd, TIMER, FRAME_MS, None);
                }
            } else {
                let _ = WaitMessage();
            }
        }
        STRIPS.with(|state| state.borrow_mut().clear());
        stop_clock(hwnd);
        SNOW.with(|s| *s.borrow_mut() = None);
    }).is_err() { ALIVE.store(false, Ordering::SeqCst); }
}

/// Hold the snow while a fullscreen app is in front (the window and its timer go away; set(true) resumes).
pub fn pause(on: bool) {
    PAUSED.store(on, Ordering::SeqCst);
    let h = HWND_SNOW.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), WM_SNOW_RUN, WPARAM(!on as usize), LPARAM(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "isolated layered window and compositor"]
    fn layer_refresh_live() {
        use windows::Win32::Graphics::Gdi::{GetDC,GetPixel,ReleaseDC};
        use windows::Win32::Graphics::Dwm::DwmFlush;
        unsafe {
            let h=CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("STATIC"),w!("Layer test"),WS_POPUP,0,0,1,1,HWND::default(),HMENU::default(),None,None).unwrap();
            let mut sf=Surface::new(160,100).unwrap();
            sf.pixmap().fill(tiny_skia::Color::from_rgba8(70,100,140,255));
            sf.present_part_alpha(h,(280,210),(0,0),100,80,255);
            let _=ShowWindow(h,SW_SHOWNOACTIVATE);
            DwmFlush().unwrap();
            for red in [64,180,90] {
                sf.pixmap().fill(tiny_skia::Color::from_rgba8(70,100,red,255));
                sf.present_part_alpha(h,(280,210),(0,0),100,80,255);
                DwmFlush().unwrap();
                DwmFlush().unwrap();
                let mut r=windows::Win32::Foundation::RECT::default();
                GetWindowRect(h,&mut r).unwrap();
                assert_eq!((r.left,r.top,r.right,r.bottom),(280,210,380,290));
                let screen=GetDC(HWND::default());
                let p=GetPixel(screen,300,240).0;
                ReleaseDC(HWND::default(),screen);
                assert!((p as u8).abs_diff(red)<10, "pixel {p:x}");
            }
            let _=DestroyWindow(h);
        }
    }

    #[test]
    #[ignore = "brief visible rain and snow on the desktop"]
    fn live_precipitation() {
        use std::time::Duration;
        for mode in [1,2] {
            MODE.store(mode, Ordering::SeqCst);
            set(true);
            std::thread::sleep(Duration::from_millis(300));
            dock_rim(HWND(12345 as *mut _), Some(Rim { left:220,top:640,width:980,height:54,scale:1.,alpha:255 }),None);
            let start = Instant::now();
            FRAMES.store(0, Ordering::Relaxed);
            std::thread::sleep(Duration::from_secs(2));
            let fps = FRAMES.load(Ordering::Relaxed) as f64 / start.elapsed().as_secs_f64();
            println!("mode={mode} submitted {fps:.1} frames/s");
            assert!(fps > 20.0 && fps < 85.);
        }
        pause(true);
        std::thread::sleep(Duration::from_millis(120));
        let stopped = FRAMES.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(stopped, FRAMES.load(Ordering::Relaxed));
        pause(false);
        std::thread::sleep(Duration::from_millis(240));
        assert!(FRAMES.load(Ordering::Relaxed)>stopped);
        set(false);
        std::thread::sleep(Duration::from_millis(200));
        dock_rim(HWND(12345 as *mut _),None,None);
        assert!(!ALIVE.load(Ordering::SeqCst));
        pause(false);
        MODE.store(0, Ordering::SeqCst);
    }

    /// Snow over a dark and a pale strip, 3x, to target/snow.png (cargo test snow_snapshot -- --ignored).
    #[test]
    #[ignore]
    fn snow_snapshot() {
        let mut s = Snow { hwnd: HWND::default(), surface: None, w: 600, s: 3.0, flakes: Vec::new(), rng: 99, last: Instant::now(), born: Instant::now(), running: false };
        for _ in 0..30 {
            let f = s.new_flake(true);
            s.flakes.push(f);
        }
        let h = ((BAR + FADE) * 3.0) as u32;
        let mut out = tiny_skia::Pixmap::new(600, h * 2).unwrap();
        out.fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, 600.0, h as f32).unwrap(), &tiny_skia::Paint { shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(0x50, 0x38, 0x2A, 255)), ..Default::default() }, Transform::identity(), None);
        out.fill_rect(tiny_skia::Rect::from_xywh(0.0, h as f32, 600.0, h as f32).unwrap(), &tiny_skia::Paint { shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(0xE8, 0xE4, 0xE0, 255)), ..Default::default() }, Transform::identity(), None);
        for half in 0..2 {
            let mut layer = tiny_skia::Pixmap::new(600, h).unwrap();
            s.draw(&mut layer.as_mut(), half as f32 * 3.0);
            out.draw_pixmap(0, (half * h) as i32, layer.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
        }
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let path = format!(r"{}/target/snow.png", env!("CARGO_MANIFEST_DIR"));
        assert!(crate::gfx::save_png(&path, out.width(), out.height(), out.data()));
    }

    /// Flakes stay inside the strip and come back from the top once they fade out at the bottom.
    #[test]
    fn flakes_recycle() {
        let mut s = Snow { hwnd: HWND::default(), surface: None, w: 2560, s: 1.25, flakes: Vec::new(), rng: 12345, last: Instant::now(), born: Instant::now(), running: false };
        for _ in 0..200 {
            let f = s.new_flake(true);
            assert!(f.y >= 0.0 && f.y <= BAR + FADE);
            assert!(f.x >= 0.0 && f.x <= 2560.0 / 1.25);
            let g = s.new_flake(false);
            assert!(g.y < 0.0);
        }
    }
}

#[test]
#[ignore = "manual deterministic renderer comparison"]
fn winter_strip_preview() {
    use tiny_skia::{Color,Pixmap,Paint,Rect,Transform,FillRule};
    use crate::{gfx,dock_snow::{Plate,Pile}};
    use std::io::Write;
    let mut out=std::env::var_os("MACDOCK_WINTER_FRAMES")
        .map(|_|std::fs::File::create("target/winter.bgra").unwrap());
    let mut scene=Pixmap::new(960,168).unwrap();
    for (i,p) in scene.data_mut().chunks_exact_mut(4).enumerate(){
        let x=(i%960) as f32;
        let y=(i/960) as f32;
        let a=(-((x-250.+1.65*y)/135.).powi(2)).exp();
        let b=(-((x-720.-0.58*y)/170.).powi(2)).exp();
        let c=(-((x-485.+0.88*y)/36.).powi(2)).exp();
        p.copy_from_slice(&[(47.+85.*a+74.*b+46.*c) as u8,(27.+62.*a+16.*b+34.*c) as u8,(17.+14.*a+45.*b+24.*c) as u8,255]);
    }
    let r=Rim{left:40,top:90,width:880,height:62,scale:1.,alpha:255};
    let plate=Plate{left:40.,top:90.,width:880.,radius:24.};
    let pile=Pile::new();
    let (mut layer,x,y)=gfx::dock_glass(&scene,40.,90.,880.,62.,24.,12.,(0.,0.),(0.,0.)).unwrap();
    gfx::finish_dock(&mut layer,90.-y as f32,62.);
    gfx::blit_over(&mut scene.as_mut(),&layer,x,y);
    let mut paint=Paint::default();
    gfx::dock_edge(&mut scene.as_mut(),Transform::identity(),(40.,90.,880.,62.),24.,1.);
    pile.draw(&mut scene.as_mut(),Transform::identity(),plate,false);
    for i in 0..19 {
        let x=480.+(i as f32-9.)*45.;
        let (b,g,r)=[(245,166,50),(236,243,250),(105,194,52),(59,132,246),(232,86,132),(58,48,42)][i%6];
        gfx::icon_contact(&mut scene.as_mut(),(x,137.),40.,[b,g,r],1.);
        paint.set_color(Color::from_rgba8(b,g,r,255));
        scene.fill_path(&gfx::rrect(x-17.,103.,34.,34.,8.).unwrap(),&paint,FillRule::Winding,Transform::identity(),None);
        paint.set_color_rgba8(255,255,255,230);
        if i%6==1 {paint.set_color_rgba8(90,80,75,255);}
        for j in 0..3 {
            scene.fill_rect(Rect::from_xywh(x-9.,113.+j as f32*6.,18.-(j*j) as f32,2.).unwrap(),&paint,Transform::identity(),None);
        }
    }
    let mut strip=Pixmap::new(880,76).unwrap();
    for i in 0..if out.is_some() {300} else {1} {
        strip.fill(Color::TRANSPARENT);
        dock_flurries(&mut strip.as_mut(),r,72.,91.+i as f64/60.,42,0.17);
        let mut frame=scene.clone();
        gfx::blit_over(&mut frame.as_mut(),&strip,40,18);
        if i==0 {assert!(gfx::save_png("target/winter.png",960,168,frame.data()));}
        if let Some(file)=&mut out {file.write_all(frame.data()).unwrap();}
    }
}
