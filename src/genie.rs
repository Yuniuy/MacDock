//! Genie minimize/restore (port of Genie.cs). Keeps recent snapshots of app windows and, when one minimizes
//! or comes back from the dock, bends the snapshot into the dock icon: a 128-row strip mesh rasterized on the
//! CPU (bilinear, all cores) into a click-through layered overlay. Only the mesh's bounding box is drawn and
//! pushed each frame (UpdateLayeredWindow with a source point), so the cost follows what is on screen.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tiny_skia::{IntSize, Pixmap};
use windows::core::w;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS, DWM_TIMING_INFO};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::genie_gpu::{Gpu, Look};
use crate::gfx::Surface;
use crate::{push, shell, Ev};

// Rows of the strip mesh. The GPU draws each strip as two affine triangles, so few rows show as kinks in the
// curved sides and a diagonal shear in the content; 128 keeps both under a pixel and still costs nothing.
pub(crate) const ROWS: usize = 128;
const MAX_SNAPS: usize = 12; // windows still on screen
const MAX_MINIMIZED: usize = 10; // in memory (and SNAP_BYTES_MINIMIZED); older ones are read back from disk
const TIMER_CAPTURE: usize = 1;
const TIMER_PENDING: usize = 2;
const TIMER_DISARM: usize = 3;
const TIMER_COOL: usize = 4;
const WM_CAPTURED: u32 = WM_APP + 5;
pub(crate) const WM_HOOK_DOWN: u32 = WM_APP + 6;
const WM_HOOK_UP: u32 = WM_APP + 7;
const WM_DESKTOP_MENU:u32=WM_APP+8;
const WM_CAPTION_NEAR:u32=WM_APP+9;
pub(crate) const WM_STAGE_UP:u32=WM_APP+11;
const WM_CAPTION_READY:u32=WM_APP+10;
const TIMER_PRIME:usize=5;
static CAP_RIGHT:AtomicI32=AtomicI32::new(i32::MIN);
static CAP_TOP:AtomicI32=AtomicI32::new(0);
static CAP_DPI:AtomicI32=AtomicI32::new(96);
static IN_CAPTION:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);

fn caption_zone(h:HWND) {
    let mut r=RECT::default();
    unsafe {
        if !h.0.is_null() && GetWindowRect(h,&mut r).is_ok() &&
            GetWindowLongPtrW(h,GWL_STYLE)&WS_MINIMIZEBOX.0 as isize!=0 {
            CAP_TOP.store(r.top,Ordering::Relaxed);
            CAP_DPI.store(windows::Win32::UI::HiDpi::GetDpiForWindow(h).max(96) as i32,Ordering::Relaxed);
            CAP_RIGHT.store(r.right,Ordering::Relaxed);
        } else {CAP_RIGHT.store(i32::MIN,Ordering::Relaxed);}
    }
    IN_CAPTION.store(false,Ordering::Relaxed);
}

struct CaptionFrame {
    hwnd:HWND, pid:u32, bounds:RECT, at:Instant,
    button:Arc<Mutex<Option<RECT>>>, staged:bool,
    pixels:Arc<Mutex<Option<Pixmap>>>,
}
static DESKTOP_CLICK:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
const HTMINBUTTON: isize = 8;

// Some Chromium frames expose the maximize button for Snap Layouts, but
// report the adjacent minimize and close controls as ordinary client pixels.
// Require a matching maximize slot to the right and a draggable strip on
// the left. This is only a hint to prepare pixels, never a command to click.
fn custom_min_slot(from_right:i32, from_top:i32, dpi:u32, hit:impl Fn(i32)->Option<isize>)->bool {
    let dip=|v:i32| (v*dpi.clamp(96,768) as i32+48)/96;
    if !(0..dip(56)).contains(&from_top) || !(dip(72)..=dip(156)).contains(&from_right) {
        return false;
    }
    for width in [46,40,48,36] {
        let w=dip(width);
        if !(2*w..=3*w).contains(&from_right) {continue;}
        let Some(right)=hit(w) else{return false};
        if right==HTMAXBUTTON as isize && hit(-w)==Some(HTCAPTION as isize) {
            return true;
        }
    }
    false
}

// Restored Win32 frames can have narrower caption buttons than Chromium.
// Resolve the safe interior before mouse-down, while the target can still
// answer WM_NCHITTEST. Never infer a button from its position alone.
fn caption_interior(outer:RECT, dpi:i32, hit:impl Fn(i32,i32)->bool)->Option<RECT> {
    let dip=|v:i32| v*dpi.clamp(96,768)/96;
    let cy=outer.top+dip(20);
    let start=Instant::now();
    let check=|x,y| x>=outer.left && y<outer.bottom &&
        start.elapsed()<Duration::from_millis(24) && hit(x,y);
    for offset in [115,95] {
        let cx=outer.right-dip(offset);
        if !check(cx,cy) {continue;}
        let (dx,dy)=(dip(13),dip(9));
        let mut r=RECT{left:cx,right:cx+1,top:cy,bottom:cy+1};
        if check(cx-dx,cy) {r.left=cx-dx;}
        if check(cx+dx,cy) {r.right=cx+dx+1;}
        if check(cx,cy-dy) {r.top=cy-dy;}
        if check(cx,cy+dy) {r.bottom=cy+dy+1;}
        return Some(r);
    }
    None
}

#[test]
fn restored_caption_slot_is_verified_before_press() {
    for scale in [1,2,3] {
        let outer=RECT{left:-800*scale,top:0,right:-100*scale,bottom:480*scale};
        for (lo,hi,center) in [(78,111,95),(93,138,115)] {
            let hit=|x:i32,y:i32| (lo*scale..=hi*scale).contains(&(outer.right-x))
                && (9*scale..=29*scale).contains(&y);
            let r=caption_interior(outer,96*scale,hit).unwrap();
            assert!((r.left..r.right).contains(&(outer.right-center*scale)));
            assert!(hit(r.left,r.top) && hit(r.right-1,r.bottom-1));
        }
        assert!(caption_interior(outer,96*scale,|_,_|false).is_none());
    }
}

// Some custom frames report every button as HTCLIENT. Look for a thin dash,
// a hollow square and an X on the same baseline, with equal spacing. Only
// scan the existing hover capture, never capture or wait in the input hook.
fn visual_caption(img:&Pixmap,r:RECT,dpi:i32)->Option<RECT> {
    let (w,h)=(img.width() as i32,img.height() as i32);
    if w!=r.right-r.left || h!=r.bottom-r.top {return None;}
    let d=|v:i32| (v*dpi.clamp(96,768)+48)/96;
    let lum=|x:i32,y:i32| {
        let i=(y as usize*w as usize+x as usize)*4;
        let p=&img.data()[i..i+3];
        (p[0] as i32+2*p[1] as i32+p[2] as i32)/4
    };
    for y in d(9)..d(34).min(h-d(9)) {
        for a in (w-d(160)).max(d(4))..w-d(68) {
            let bg=lum(a-1,y);
            if (lum(a,y)-bg).abs()<55 {continue;}
            let mut n=1;
            while n<=d(15) && (lum(a+n,y)-bg).abs()>=45 {n+=1;}
            if n<d(7) || n>d(15) || (a..a+n).any(|x|
                (lum(x,y-d(3))-bg).abs()>30 || (lum(x,y+d(3))-bg).abs()>30) {continue;}
            let cx=a+n/2;
            for step in d(29)..=d(56) {
                let close=cx+2*step;
                if !(d(10)..=d(38)).contains(&(w-close)) {continue;}
                // Each control may have its own hover background.
                let matches=|x:i32,cross:bool| {
                    let base=lum(x-d(9),y);
                    let ink=|xx,yy| (lum(xx,yy)-base).abs()>=45;
                    let mut score=0;
                    for i in 0..n {
                        let k=i-n/2;
                        let opp=n-1-i-n/2;
                        if cross {
                            if (-1..=1).any(|j|ink(x+k,y+k+j)) {score+=1;}
                            if (-1..=1).any(|j|ink(x+k,y+opp+j)) {score+=1;}
                        } else {
                            if ink(x,y) {return false;}
                            for side in [-n/2,n-1-n/2] {
                                if (-1..=1).any(|j|ink(x+k,y+side+j)) {score+=1;}
                                if (-1..=1).any(|j|ink(x+side+j,y+k)) {score+=1;}
                            }
                        }
                    }
                    score*10>=n*if cross {16} else {32}
                };
                if matches(cx+step,false) && matches(close,true) {
                    let dx=step/2-d(3);
                    let (x,y)=(r.left+cx,r.top+y);
                    return Some(RECT{left:x-dx,right:x+dx,top:y-d(12),bottom:y+d(12)});
                }
            }
        }
    }
    None
}

#[test]
fn custom_caption_follows_glyphs() {
    for (scale,step,edge) in [(1,44,23),(2,36,18),(3,48,28)] {
        let mut img=Pixmap::new(200*scale,44*scale).unwrap();
        let r=RECT{left:-200*scale as i32,top:0,right:0,bottom:44*scale as i32};
        let x=200-edge-2*step;
        for part in 0..3 {
            for u in 0..10 {for v in 0..10 {
                if match part {0=>v==4,1=>u==0||u==9||v==0||v==9,_=>u==v||u+v==9} {
                    for j in 0..scale {for k in 0..scale {
                        let i=(((11+v)*scale+j)*200*scale+(x+part*step+u-5)*scale+k) as usize;
                        img.data_mut()[i*4..i*4+4].fill(255);
                    }}
                }
            }}
            let area=visual_caption(&img,r,96*scale as i32);
            assert_eq!(area.is_some(),part==2);
            if let Some(b)=area {
                let center=r.left+(x*scale) as i32;
                assert!(b.left<center && b.right>center && b.right<center+(step*scale) as i32);
            }
        }
    }
}

#[test]
#[ignore]
fn weixin_caption_live() {
    use windows::Win32::Storage::Xps::{PrintWindow,PRINT_WINDOW_FLAGS};
    let h=hwnd_of(std::env::var("DOCK_TEST_WEIXIN_HWND").unwrap().parse().unwrap());
    let mut r=RECT::default();
    unsafe {GetWindowRect(h,&mut r).unwrap();}
    let dpi=unsafe{windows::Win32::UI::HiDpi::GetDpiForWindow(h)}.max(96) as i32;
    let px=|v:i32| v*dpi/96;
    r.bottom=r.top+px(44);
    let mut strip=Surface::new((r.right-r.left) as u32,px(44) as u32).unwrap();
    unsafe {assert!(PrintWindow(h,strip.dc(),PRINT_WINDOW_FLAGS(2)).as_bool());let _=GdiFlush();}
    let mut img=Pixmap::new((r.right-r.left) as u32,px(44) as u32).unwrap();
    img.data_mut().copy_from_slice(strip.bytes());
    let m=visual_caption(&img,r,dpi).unwrap();
    for dx in [30,74,102,118,134,162] {
        assert_eq!((m.left..m.right).contains(&(r.right-px(dx))),(102..=134).contains(&dx));
    }
    assert!((m.top..m.bottom).contains(&(r.top+px(15))));
}

fn minimize_hit(h:HWND,x:i32,y:i32)->bool {
    let start=Instant::now();
    let hit=|dx:i32| {
        let left=24u128.saturating_sub(start.elapsed().as_millis());
        if left==0 {return None;}
        let lp=LPARAM((((y&0xffff)<<16)|((x+dx)&0xffff)) as isize);
        let mut result=0usize;
        unsafe {
            (SendMessageTimeoutW(h,WM_NCHITTEST,WPARAM(0),lp,SMTO_ABORTIFHUNG,
                left as u32,Some(&mut result)).0!=0).then_some(result as isize)
        }
    };
    match hit(0) {
        Some(HTMINBUTTON)=>true,
        Some(v) if v==HTCLIENT as isize=>unsafe {
            let mut r=RECT::default();
            if GetWindowRect(h,&mut r).is_err() || x<r.left || x>=r.right || y<r.top || y>=r.bottom ||
                GetWindowLongPtrW(h,GWL_STYLE)&WS_MINIMIZEBOX.0 as isize==0 {return false;}
            let dpi=windows::Win32::UI::HiDpi::GetDpiForWindow(h).max(96);
            custom_min_slot(r.right-x,y-r.top,dpi,hit)
        },
        _=>false,
    }
}

#[test]
fn custom_caption_requires_neighbors_and_dpi() {
    for scale in [1,2,3] {
        for x in 1..200 {
            let hit=|dx| Some(match x*scale-dx {
                n if n>46*scale && n<=92*scale=>HTMAXBUTTON as isize,
                n if n>138*scale=>HTCAPTION as isize,
                _=>HTCLIENT as isize
            });
            assert_eq!(hit(0)==Some(HTCLIENT as isize) && custom_min_slot(x*scale,20*scale,96*scale as u32,hit),x>92 && x<=138);
        }
    }
    assert!(!custom_min_slot(115,18,96,|_|None));
    assert!(!custom_min_slot(115,18,96,|_|Some(HTCLIENT as isize)));
    assert!(!custom_min_slot(115,80,96,|_|panic!("outside caption")));
    assert!(custom_min_slot(144,24,120,|dx|Some(if dx>0 {9}else{2})));
}

pub enum GenieEv {
    Timer(usize),
    Captured(usize),
    Near(i32,i32),
    CaptionReady,
    Down(i32, i32),
    Up(isize, bool),
    Display,
}

// ------------------------------------------------------------------ window actions

// Hide uses minimize, but only windows visible before Hide should reappear.
static HIDDEN: Mutex<Vec<(isize, u32)>> = Mutex::new(Vec::new());

pub fn remember_hidden(wins: &[HWND]) {
    if let Ok(mut saved) = HIDDEN.lock() {
        saved.retain(|&(h, pid)| unsafe { IsIconic(hwnd_of(h)).as_bool() } && shell::window_pid(hwnd_of(h)) == pid);
        for &h in wins {
            if !unsafe { IsIconic(h) }.as_bool() {
                let key = (h.0 as isize, shell::window_pid(h));
                if key.1 != 0 && !saved.contains(&key) { saved.push(key); }
            }
        }
    }
}

pub fn take_hidden(wins: &[HWND]) -> Vec<HWND> {
    let Ok(mut saved) = HIDDEN.lock() else { return Vec::new() };
    let mut result = Vec::new();
    for &h in wins {
        if let Some(i) = saved.iter().position(|&(key, _)| key == h.0 as isize) {
            let (_, pid) = saved.swap_remove(i);
            if unsafe { IsIconic(h) }.as_bool() && pid == shell::window_pid(h) {
                result.push(h);
            }
        }
    }
    result
}

#[test]
fn hide_keeps_previously_minimized_windows_out_of_restore() {
    unsafe {
        let make = |style| CreateWindowExW(WINDOW_EX_STYLE::default(), w!("STATIC"), None, style,
            0, 0, 100, 100, None, None, None, None).unwrap();
        let a = make(WS_OVERLAPPEDWINDOW);
        let b = make(WS_OVERLAPPEDWINDOW | WS_MINIMIZE);
        let wins = [a, b];
        remember_hidden(&wins);
        SetWindowLongW(a, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_MINIMIZE).0 as i32);
        let result = take_hidden(&wins);
        let again = take_hidden(&wins);
        DestroyWindow(a).unwrap();
        DestroyWindow(b).unwrap();
        assert_eq!(result, [a]);
        assert!(again.is_empty());
    }
}

pub fn minimize_all(wins: &[HWND]) {
    for &w in wins {
        shell::minimize(w);
    }
}

/// `minimized` is front first. They come back from the back, each put on top of the one before, so they
/// stack the way the genie drew them (Windows may refuse to activate a restored window, leaving it behind).
pub fn restore_all(front: HWND, minimized: &[HWND]) {
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
    for (i,&w) in minimized.iter().enumerate().rev() {
        if minimized[..i].contains(&w) { continue; }
        shell::restore(w);
        unsafe {
            let _ = SetWindowPos(w, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    // The first restore may still be queued when we reach the foreground window.
    if minimized.contains(&front) {
        shell::focus_window(front);
    } else {
        shell::activate(front);
    }
}

/// What happens when the overlay is up (`Then` on start) or the motion is over (on done).
#[derive(Clone)]
pub enum Then {
    Nothing,
    Minimize(Vec<HWND>),
    Restore(HWND, Vec<HWND>),
}

impl Then {
    fn run(self) {
        match self {
            Then::Nothing => {}
            Then::Minimize(w) => minimize_all(&w),
            Then::Restore(f, m) => restore_async(f, m),
        }
    }
}

/// restore_all on a thread of its own. ShowWindow on another process's window waits until that app has
/// handled the restore, which for a busy app (a browser, an editor) is a good part of a second; on the frame
/// loop that froze the overlay on its last frame and the window then popped in.
pub fn restore_async(front: HWND, minimized: Vec<HWND>) {
    let (f, m): (isize, Vec<isize>) = (front.0 as isize, minimized.iter().map(|h| h.0 as isize).collect());
    let spawned = std::thread::Builder::new().name("genie-restore".into()).spawn(move || {
        let m: Vec<HWND> = m.into_iter().map(hwnd_of).collect();
        restore_all(hwnd_of(f), &m);
    });
    if spawned.is_err() {
        restore_all(front, &minimized);
    }
}

/// After a restore: the snapshot stays up until the real window is out of the dock and has had a moment to
/// paint, then dissolves into it instead of vanishing, which hides whatever changed since the snapshot.
const RESTORE_WAIT_MAX: f64 = 0.6; // give up waiting for the window after this long
const RESTORE_PAINT: f64 = 0.05; // frames for the window to paint once it is shown
const RESTORE_FADE: f64 = 0.12;

// ------------------------------------------------------------------ Windows' own minimize animation

/// Puts Windows' minimize animation back to the user's saved setting (WindowMetrics\MinAnimate).
pub fn restore_system_animation() {
    set_min_animate(read_min_animate().unwrap_or(true));
}

fn read_min_animate() -> Option<bool> {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let mut buf = [0u16; 8];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, w!("Control Panel\\Desktop\\WindowMetrics"), w!("MinAnimate"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len))
    };
    if r.is_err() {
        return None;
    }
    Some(buf[0] != '0' as u16)
}

/// Not written to the profile (no SPIF_UPDATEINIFILE), so a reboot undoes it.
pub fn set_min_animate(on: bool) {
    let mut ai = ANIMATIONINFO { cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32, iMinAnimate: on as i32 };
    unsafe {
        let _ = SystemParametersInfoW(SPI_SETANIMATION, ai.cbSize, Some(&mut ai as *mut _ as *mut _), SPIF_SENDCHANGE);
    }
}

// ------------------------------------------------------------------ geometry

#[derive(Clone, Copy, Debug)]
pub struct R {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl R {
    fn right(&self) -> f64 {
        self.x + self.w
    }
    fn bottom(&self) -> f64 {
        self.y + self.h
    }
    fn grow(&self, m: f64) -> R {
        R { x: self.x - m, y: self.y - m, w: self.w + 2.0 * m, h: self.h + 2.0 * m }
    }
    fn union(&self, o: &R) -> R {
        let (l, t) = (self.x.min(o.x), self.y.min(o.y));
        R { x: l, y: t, w: self.right().max(o.right()) - l, h: self.bottom().max(o.bottom()) - t }
    }
}

fn frame_bounds(area: R, win: R, margin: f64) -> R {
    area.union(&win.grow(margin))
}

/// The look of a window at `win` (screen pixels) the way DWM draws it: rounded corners on Windows 11 and a
/// soft shadow, scaled to its monitor's DPI. A maximized window (it fills the work area) has neither.
fn look_of(win: R) -> Look {
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let rc = RECT { left: win.x as i32, top: win.y as i32, right: win.right() as i32, bottom: win.bottom() as i32 };
    let (mut s, mut maxed) = (1.0f32, false);
    unsafe {
        let mon = MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (0u32, 0u32);
        if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 {
            s = dx as f32 / 96.0;
        }
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let w = mi.rcWork;
            maxed = rc.left <= w.left + 1 && rc.top <= w.top + 1 && rc.right >= w.right - 1 && rc.bottom >= w.bottom - 1;
        }
    }
    if maxed {
        return Look::flat(win.w, win.h);
    }
    let (sigma, drop) = (SHADOW_SIGMA * s, SHADOW_DROP * s);
    Look {
        w: win.w as f32, h: win.h as f32, margin: (drop + 3.0 * sigma).ceil(),
        radius: if crate::compat::desktop().rounded { CORNER * s } else { 0.0 }, sigma, shadow: SHADOW_ALPHA, drop,
    }
}

/// Windows 11's window corner radius and (roughly) its active-window shadow, at 100% scale.
const CORNER: f32 = 8.0;
const SHADOW_SIGMA: f32 = 10.0;
const SHADOW_DROP: f32 = 4.0;
const SHADOW_ALPHA: f32 = 0.32;
/// The most any look grows a window by (at 300% scale), so the overlay always has room for the shadow.
#[cfg(test)]
const MARGIN_MAX: f64 = 3.0 * (SHADOW_DROP as f64 + 3.0 * SHADOW_SIGMA as f64) + 1.0;

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

fn half_cosine(t: f64) -> f64 {
    if t <= 0.0 { return 0.0; }
    if t >= 1.0 { return 1.0; }
    0.5 - 0.5 * (std::f64::consts::PI * t).cos()
}

// Match the leading edge's arrival to the end of the bend. Geometry and timing
// reference: https://www.raphaelsalaja.com/work/genie
fn phases(win: R, icon: R, p: f64, travel: f64) -> (f64, f64) {
    let gap = icon.y - win.bottom();
    let sides = (win.x - icon.x).abs() + (win.right() - icon.right()).abs();
    let weight = |d: f64| (0.5 * d).ln_1p().max(1.0);
    let bend = weight((sides / 8.0).max(-2.0 * gap));
    let slide = weight(travel);
    let reach = slide * (1.0 - 2.0 * (gap / travel).clamp(0.0, 1.0)).acos() / std::f64::consts::PI;
    // Let the upper edge start moving while the neck forms, even on maximized windows.
    let delay = (bend - reach).max(0.0).min(slide * 0.46);
    let t = p.clamp(0.0, 1.0) * (slide + delay);
    (half_cosine(t / (delay + reach).max(0.001)), half_cosine((t - delay) / slide))
}

/// The display refresh a frame presented now will show at, and the refresh period, both in seconds on the QPC
/// clock. Animation time taken from it advances in exact refresh steps, so the motion stays even however late
/// in the loop the frame is drawn (Instant::now() there jitters by a millisecond or two, which at genie speed
/// is several pixels of stutter). None when DWM gives no timing.
fn next_vblank() -> Option<(f64, f64)> {
    unsafe {
        let mut ti = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
        DwmGetCompositionTimingInfo(HWND::default(), &mut ti).ok()?;
        let (mut now, mut freq) = (0i64, 0i64);
        QueryPerformanceCounter(&mut now).ok()?;
        QueryPerformanceFrequency(&mut freq).ok()?;
        let (vb, per) = (ti.qpcVBlank as f64, ti.qpcRefreshPeriod as f64);
        if per <= 0.0 || freq <= 0 || vb <= 0.0 {
            return None;
        }
        // floor, not round: a stale qpcVBlank (DWM not updated it yet) then still lands on the right refresh
        let k = ((now as f64 - vb) / per).floor().max(0.0);
        let f = freq as f64;
        Some(((vb + (k + 1.0) * per) / f, per / f))
    }
}

/// Which way a window pours into its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pour {
    /// a bottom dock: down onto the icon's top
    Down,
    /// a left dock: toward decreasing X, into the icon's right edge
    Left,
    /// a right dock: toward increasing X, into the icon's left edge
    Right,
}

/// Window and icon in the space `shape` already knows. Y runs toward the icon's inward edge and
/// increases along the way; X is the screen's other axis. The icon is a one-pixel lip on that edge.
fn shaped_pair(win: R, icon: R, pour: Pour) -> (R, R) {
    match pour {
        Pour::Down => (win, icon),
        Pour::Left => (
            R { x: win.y, y: -(win.x + win.w), w: win.h, h: win.w },
            R { x: icon.y, y: -(icon.x + icon.w), w: icon.h, h: 1.0 },
        ),
        Pour::Right => (
            R { x: win.y, y: win.x, w: win.h, h: win.w },
            R { x: icon.y, y: icon.x - 1.0, w: icon.h, h: 1.0 },
        ),
    }
}

/// Genie rows in screen pixels. A bottom dock is `(left, right, y)`. A side dock is `(top, bottom, x)`:
/// the funnel runs sideways and finishes on the icon's inward edge.
pub fn shape_toward(win: R, icon: R, p: f64, pour: Pour) -> [(f64, f64, f64); ROWS + 1] {
    if pour == Pour::Down {
        return shape(win, icon, p);
    }
    let (win_s, icon_s) = shaped_pair(win, icon, pour);
    shape(win_s, icon_s, p)
        .map(|(l, r, y)| {
            let x = if pour == Pour::Left { -y } else { y };
            (l, r, x)
        })
}

/// Genie: first the sides bend into a funnel towards the icon (squeeze), then every row slides down and piles
/// up at the icon's inward edge (slide). p = 0 is the window, p = 1 is fully inside the icon.
/// Returns (left, right, y) per row edge, screen pixels.
fn shape(win: R, icon: R, p: f64) -> [(f64, f64, f64); ROWS + 1] {
    let travel = (icon.y - win.y).max(1.0);
    let (squeeze, slide) = phases(win, icon, p, travel);
    // Preserve the original bottom row on the first frame of an overlapping window.
    let lip = win.y + travel + (win.h - travel).max(0.0) * (1.0 - squeeze);
    // Peak stretch is reached just before mid-travel; the last rows then
    // settle gradually. Keep the row derivative positive in either direction.
    let stretch = 0.325 * 4.0 * slide * (1.-slide) * (1.14 - 0.28*slide);
    // Phase-locked to the playhead, so reversing retraces the same mesh.
    // Accelerate the neck first, then let the shoulder relax as the tail drains.
    let pulse=4.*slide*(1.-slide);
    let recoil=0.089*(std::f64::consts::TAU*slide).sin();
    let waist=(0.415+0.055*(win.w/travel-1.).clamp(0.,1.)+0.025*pulse).min(0.49);
    let taper=waist*(win.w-icon.w).max(0.);
    std::array::from_fn(|i| {
            let v = i as f64 / ROWS as f64;
            // Stretch the leading rows slightly as they drain into the icon. The derivative
            // with respect to v remains positive, so scanlines cannot fold on reversal.
            // The shoulder follows the leading edge, then relaxes into the mouth.
            // Motion within the stream vanishes at both ends of the texture.
            let flow = (stretch + recoil*(2.*v-1.)) * v * (1.0-v);
            let y = (win.y + win.h * (v+flow) + travel * slide).min(lip);
            // Pull the waist in sooner without changing the centre trajectory.
            let f = half_cosine((y - win.y) / travel);
            let bend = (f + (0.18+0.075*pulse)*f*(1.-f)*squeeze) * squeeze;
            // A wider shoulder taper with a narrow, fixed mouth. Bound the inset
            // by the remaining width so short and very wide windows stay ordered.
            // Bound the taper by the unconsumed width, even for ultrawide
            // windows. A slight release follows peak compression.
            let inset = 0.26*icon.w*bend + taper*bend*(1.-bend)*squeeze;
            let l = win.x + (icon.x - win.x) * bend + inset;
            let r = win.right() + (icon.right() - win.right()) * bend - inset;
            (l, r, y)
        })
}

/// Rasterize the strip mesh into `dst` (premultiplied BGRA, `stride` px per row), whose top-left pixel sits at
/// screen (`ox`, `oy`). Scanline by scanline: find the strip, interpolate its edges, sample bilinearly in
/// fixed point (two channels per u32 lane pair). Lines go out in small blocks that threads pull from a shared
/// counter, so fast and slow cores (P/E, or parked cores on battery) finish together.
fn raster(dst: &mut [u8], stride: usize, ox: f64, oy: f64, w: usize, h: usize, rows: &[(f64, f64, f64)], tex: &Pixmap) {
    const BLOCK: usize = 24;
    let blocks = h.div_ceil(BLOCK);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(16).min(blocks).max(1);
    let (tw, th) = (tex.width() as usize, tex.height() as usize);
    let td: &[u32] = bytemuck_u32(tex.data());
    let base = dst.as_mut_ptr() as usize;
    let len = dst.len();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || loop {
        let b = next.fetch_add(1, Ordering::Relaxed);
        if b >= blocks {
            return;
        }
        let mut seg = 0usize;
        for ly in b * BLOCK..((b + 1) * BLOCK).min(h) {
            let off = ly * stride * 4;
            if off + w * 4 > len {
                return;
            }
            // SAFETY: every line belongs to exactly one block, and blocks are handed out once
            let line = unsafe { std::slice::from_raw_parts_mut((base + off) as *mut u32, w) };
            line.fill(0);
            let yc = oy + ly as f64 + 0.5;
            let (top, bot) = (rows[0].2, rows[ROWS].2);
            let vc = ((yc - top + 0.5).clamp(0.0, 1.0)) * ((bot - yc + 0.5).clamp(0.0, 1.0));
            if vc <= 0.0 || bot - top < 1e-3 {
                continue; // also: fully collapsed into the icon's edge, nothing left to draw
            }
            let yy = yc.clamp(top, bot - 1e-6);
            while seg + 1 < ROWS && rows[seg + 1].2 <= yy {
                seg += 1;
            }
            while seg > 0 && rows[seg].2 > yy {
                seg -= 1;
            }
            let (a, b2) = (rows[seg], rows[seg + 1]);
            let span = b2.2 - a.2;
            if span <= 1e-6 {
                continue;
            }
            let t = ((yy - a.2) / span).clamp(0.0, 1.0);
            let l = a.0 + (b2.0 - a.0) * t;
            let r = a.1 + (b2.1 - a.1) * t;
            if r - l < 0.01 {
                continue;
            }
            let v = (seg as f64 + t) / ROWS as f64;
            let sy = (v * th as f64 - 0.5).clamp(0.0, (th - 1) as f64);
            let y0t = sy as usize;
            let fy = (sy.fract() * 256.0) as u32;
            let y1t = (y0t + 1).min(th - 1);
            let (row0, row1) = (&td[y0t * tw..y0t * tw + tw], &td[y1t * tw..y1t * tw + tw]);
            let x_from = ((l - ox - 1.0).floor().max(0.0)) as usize;
            let x_to = ((r - ox + 1.0).ceil().max(0.0) as usize).min(w);
            // texture x as a linear function of the output x, 16.16 fixed point
            let ds = tw as f64 / (r - l);
            let s0 = ((ox + x_from as f64 + 0.5 - l) * ds - 0.5) * 65536.0;
            let (s0, ds) = (s0 as i64, (ds * 65536.0) as i64);
            let smax = ((tw - 1) as i64) << 16;
            let vc8 = (vc * 256.0 + 0.5) as u32;
            // interior pixels are fully covered horizontally; only the edge pixels need the slow path
            let in_from = (l - ox + 0.5).ceil().max(0.0) as usize;
            let in_to = ((r - ox - 0.5).floor().max(0.0) as usize).min(w);
            for x in x_from..x_to {
                let cov8 = if x >= in_from && x < in_to {
                    vc8
                } else {
                    let xc = ox + x as f64 + 0.5;
                    let c = (xc - l + 0.5).clamp(0.0, 1.0) * (r - xc + 0.5).clamp(0.0, 1.0) * vc;
                    (c * 256.0 + 0.5) as u32
                };
                if cov8 == 0 {
                    continue;
                }
                let sx = (s0 + (x - x_from) as i64 * ds).clamp(0, smax);
                let x0t = (sx >> 16) as usize;
                let fx = ((sx >> 8) & 0xFF) as u32;
                let x1t = (x0t + 1).min(tw - 1);
                let top = lerp2(row0[x0t], row0[x1t], fx);
                let btm = lerp2(row1[x0t], row1[x1t], fx);
                let mut c = lerp2(top, btm, fy) & 0x00FF_FFFF;
                if cov8 < 256 {
                    let rb = ((c & 0x00FF_00FF) * cov8 >> 8) & 0x00FF_00FF;
                    let g = ((c & 0x0000_FF00) * cov8 >> 8) & 0x0000_FF00;
                    c = rb | g;
                }
                line[x] = c | (cov8.min(255) << 24);
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 1..threads {
            s.spawn(&work);
        }
        work();
    });
}

/// Blend two BGRA pixels, f in 0..=256 towards `b`, two channels per masked lane.
#[inline(always)]
fn lerp2(a: u32, b: u32, f: u32) -> u32 {
    let g = 256 - f;
    let rb = ((a & 0x00FF_00FF) * g + (b & 0x00FF_00FF) * f) >> 8 & 0x00FF_00FF;
    let ag = ((a >> 8) & 0x00FF_00FF) * g + ((b >> 8) & 0x00FF_00FF) * f & 0xFF00_FF00;
    rb | ag
}

fn bytemuck_u32(b: &[u8]) -> &[u32] {
    // tiny-skia pixmaps are 4-byte aligned RGBA/BGRA rows
    assert!(b.as_ptr() as usize % 4 == 0 && b.len() % 4 == 0);
    unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u32, b.len() / 4) }
}

// ------------------------------------------------------------------ snapshots

struct Snap {
    cold: bool,
    img: Arc<Pixmap>,
    rect: R, // screen pixels
    at: Instant,
}

/// Snapshot width limit. The restore ends on the snapshot laid exactly over the real window, so it has to be
/// full resolution: the old 1024 px ones showed as a blurry window that turned sharp when the real one took
/// over (and the other way round as a minimize began). Unscaled is no slower to grab than shrunk (~21 ms for
/// 1920x1040, HALFTONE scaling costs as much as it saves).
const SNAP_W: i32 = 2560;
/// Memory for snapshots of minimized windows (newest first; older ones come back from disk) and for windows
/// still on screen; the newest of each kind is always kept. About what 14 shrunk snapshots used to take.
const SNAP_BYTES_MINIMIZED: usize = 56 << 20;
const SNAP_BYTES_ON_SCREEN: usize = 40 << 20;
/// Snapshots of windows still on screen other than the newest are halved down to under 2x this width
/// (2560 -> 1280, 1920 -> 960): a quarter of the memory, so several fit the budget. They are the fallback when
/// a window can't be read at minimize time (Chrome stops drawing a window that is covered, and PrintWindow
/// then returns black), which is softer at the very end of a restore but beats no genie at all.
const OLD_SNAP_W: u32 = 800;

/// Copies a window's pixels straight off the screen (the window in front is what's visible there), shrunk to
/// at most `max_w` px wide by GDI (HALFTONE) so no bigger bitmap is ever allocated.
pub(crate) fn grab(r: RECT, max_w: i32) -> Option<Pixmap> {
    screen_frame(r,max_w,None).map(|(img,_)| img)
}

// The captured DIB doubles as the first cover. Keep only the owned snapshot
// after UpdateLayeredWindow copies it, including on the failure paths.
fn screen_frame(r: RECT, max_w: i32, arm: Option<(HWND,HWND)>) -> Option<(Pixmap,bool)> {
    let (w,h) = (r.right-r.left,r.bottom-r.top);
    let dw = w.min(max_w);
    if dw <= 0 || h <= 0 { return None; }
    let dh = ((h as f64*dw as f64/w as f64).round() as i32).max(1);
    let size = IntSize::from_wh(dw as u32,dh as u32)?;
    let mut sf = Surface::new(size.width(),size.height())?;
    unsafe {
        let screen = GetDC(HWND::default());
        if screen.0.is_null() { return None; }
        let dc = sf.dc();
        let copied = if w == dw {
            BitBlt(dc,0,0,w,h,screen,r.left,r.top,SRCCOPY)
        } else {
            SetStretchBltMode(dc,HALFTONE);
            let _ = SetBrushOrgEx(dc,0,0,None);
            StretchBlt(dc,0,0,dw,dh,screen,r.left,r.top,w,h,SRCCOPY).ok()
        };
        let flushed = GdiFlush();
        ReleaseDC(HWND::default(),screen);
        copied.ok()?;
        if !flushed.as_bool() { return None; }
        for px in sf.bytes().chunks_exact_mut(4) { px[3]=255; }
        let mut shown = false;
        if let Some((target,overlay)) = arm {
            if IsIconic(target).as_bool() { return None; }
            if dw==w && w as i64*h as i64 <= 9_000_000 {
                sf.present(overlay,r.left,r.top);
                let _ = ShowWindow(overlay,SW_SHOWNOACTIVATE);
                shown = true;
            }
        }
        Some((Pixmap::from_vec(sf.bytes().to_vec(),size)?,shown))
    }
}

// Only used after the exact PNG is durable. Box average directly into the
// fallback so a 4K image needs no half-size or floating-point scratch frame.
fn cold_frame(src:&Pixmap) -> Option<Pixmap> {
    let (w,h)=(src.width() as usize,src.height() as usize);
    let scale=(384./w as f64).min((110000./(w*h) as f64).sqrt()).min(1.);
    let dw=((w as f64*scale).floor() as usize).max(1);
    let dh=((h as f64*scale).floor() as usize).max(1);
    let mut out=Pixmap::new(dw as u32,dh as u32)?;
    for (y,row) in out.data_mut().chunks_exact_mut(dw*4).enumerate() {
        let (top,bottom)=(y*h/dh,(y+1)*h/dh);
        for (x,px) in row.chunks_exact_mut(4).enumerate() {
            let (l,r)=(x*w/dw,(x+1)*w/dw);
            let n=((bottom-top)*(r-l)) as u32;
            let mut sum=[n/2;4];
            for j in top..bottom {
                for p in src.data()[(j*w+l)*4..(j*w+r)*4].chunks_exact(4) {
                    for c in 0..4 { sum[c]+=p[c] as u32; }
                }
            }
            for c in 0..4 { px[c]=(sum[c]/n) as u8; }
        }
    }
    Some(out)
}

#[test]
fn cold_fallback_bounds_landscape_and_portrait() {
    for (w,h) in [(1921,1081),(703,1601),(770,443)] {
        let mut frame=Pixmap::new(w,h).unwrap();
        frame.fill(tiny_skia::Color::WHITE);
        let small=cold_frame(&frame).unwrap();
        assert!(small.width()<=384 && small.data().len()<=440000);
        assert!(small.data().iter().all(|&v|v==255));
    }
}

pub(crate) fn release_free_heap() -> windows::core::Result<()> {
    use windows::Win32::System::Memory::{GetProcessHeap, HeapOptimizeResources, HeapSetInformation};
    use windows::Win32::System::SystemServices::{
        HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
    };
    let info = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, Flags: 0,
    };
    unsafe {
        HeapSetInformation(GetProcessHeap()?, HeapOptimizeResources,
            Some(std::ptr::addr_of!(info).cast()), std::mem::size_of_val(&info))
    }
}

#[test]
fn heap_cooling_preserves_live_pixels() {
    let pixels = vec![72u8; 1024 * 1024];
    release_free_heap().unwrap();
    assert!(pixels.iter().all(|&p| p == 72));
}

fn virtual_screen() -> R {
    unsafe {
        R {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN) as f64,
            y: GetSystemMetrics(SM_YVIRTUALSCREEN) as f64,
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN) as f64,
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN) as f64,
        }
    }
}

// A screen StretchBlt can keep the virtual desktop mapped for minutes.
// For periodic reads ask just the foreground window for its pixels. One
// outstanding print at most, with a timed fallback for stuck or black clients.
fn periodic_image(key: isize, rect: RECT, limit: i32, window_only: bool) -> Option<Pixmap> {
    use std::sync::atomic::AtomicBool;
    static PRINTING: AtomicBool = AtomicBool::new(false);
    struct Permit;
    impl Drop for Permit {
        fn drop(&mut self) { PRINTING.store(false, Ordering::Release); }
    }
    let h = hwnd_of(key);
    if unsafe { GetForegroundWindow() } != h { return None; }
    if !unsafe { IsHungAppWindow(h) }.as_bool()
        && PRINTING.compare_exchange(false,true,Ordering::Acquire,Ordering::Relaxed).is_ok() {
        let permit = Permit;
        let (tx,rx) = std::sync::mpsc::sync_channel(1);
        let _ = std::thread::Builder::new().name("snapshot-print".into()).spawn(move || {
            let _permit = permit;
            let _ = tx.send(print_scaled(hwnd_of(key), rect, limit));
        });
        if let Ok(Some(image)) = rx.recv_timeout(Duration::from_millis(150)) {
            return Some(image);
        }
    }
    if window_only || unsafe { GetForegroundWindow() } != h || unsafe { IsIconic(h) }.as_bool() { return None; }
    grab(rect,limit)
}

fn print_scaled(h: HWND, r: RECT, limit: i32) -> Option<Pixmap> {
    use windows::Win32::Storage::Xps::{PrintWindow,PRINT_WINDOW_FLAGS};
    unsafe {
        let mut outer = RECT::default();
        GetWindowRect(h,&mut outer).ok()?;
        let (ow,oh) = (outer.right-outer.left, outer.bottom-outer.top);
        let (x,y,w,height) = (r.left-outer.left,r.top-outer.top,r.right-r.left,r.bottom-r.top);
        if x<0 || y<0 || w<=0 || height<=0 || x+w>ow || y+height>oh || ow as i64*oh as i64>4_300_000 {
            return None;
        }
        let mut src = Surface::new(ow as u32,oh as u32)?;
        if !PrintWindow(h,src.dc(),PRINT_WINDOW_FLAGS(2)).as_bool() { return None; }
        let dw = w.min(limit);
        let dh = ((height as f64*dw as f64/w as f64).round() as i32).max(1);
        if w == dw {
            // PrintWindow already produced the final resolution. Crop straight
            // into the owned frame, avoiding a second full-size GDI bitmap.
            if !GdiFlush().as_bool() { return None; }
            let mut image = Pixmap::new(dw as u32,dh as u32)?;
            let mut lit = 0usize;
            for (to,from) in image.data_mut().chunks_exact_mut(dw as usize*4)
                .zip(src.bytes().chunks_exact(ow as usize*4).skip(y as usize)) {
                to.copy_from_slice(&from[x as usize*4..(x+w) as usize*4]);
                for p in to.chunks_exact_mut(4) {
                    lit += ((p[0]|p[1]|p[2]) >= 16) as usize;
                    p[3] = 255;
                }
            }
            return (lit*100 > dw as usize*dh as usize).then_some(image);
        }
        let mut dst = Surface::new(dw as u32,dh as u32)?;
        SetStretchBltMode(dst.dc(),HALFTONE);
        let _ = SetBrushOrgEx(dst.dc(),0,0,None);
        if !StretchBlt(dst.dc(),0,0,dw,dh,src.dc(),x,y,w,height,SRCCOPY).as_bool() { return None; }
        let _ = GdiFlush();
        drop(src);
        let mut lit=0usize;
        for p in dst.bytes().chunks_exact_mut(4) {
            if (p[0]|p[1]|p[2]) >= 16 { lit+=1; }
            p[3]=255;
        }
        if lit*100 <= dw as usize*dh as usize { return None; }
        Some(dst.pixmap().to_owned())
    }
}

/// A window's own pixels, read from DWM even where other windows cover it (PrintWindow with
/// PW_RENDERFULLCONTENT), cropped to its visible frame `r`. The screen grab only sees what is in front, so
/// this is what lets several windows animate at once. None if it fails, the window is wider than `max_w`, or
/// it comes back black (some GPU-drawn windows do), so the caller can fall back to the screen.
fn grab_window(h: HWND, r: RECT, max_w: i32) -> Option<Pixmap> {
    unsafe {
        let mut wr = RECT::default();
        GetWindowRect(h, &mut wr).ok()?;
        let (ww, wh) = (wr.right - wr.left, wr.bottom - wr.top);
        let (cx, cy, w, hh) = (r.left - wr.left, r.top - wr.top, r.right - r.left, r.bottom - r.top);
        if ww <= 0 || wh <= 0 || w <= 0 || hh <= 0 || w > max_w || cx < 0 || cy < 0 || cx + w > ww || cy + hh > wh {
            return None;
        }
        let sdc = GetDC(HWND::default());
        let mdc = CreateCompatibleDC(sdc);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: 40, biWidth: ww, biHeight: -wh, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let out = match CreateDIBSection(sdc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(dib) => {
                let old = SelectObject(mdc, dib);
                let ok = windows::Win32::Storage::Xps::PrintWindow(h, mdc, windows::Win32::Storage::Xps::PRINT_WINDOW_FLAGS(2)).as_bool();
                let _ = GdiFlush();
                SelectObject(mdc, old);
                let src = std::slice::from_raw_parts(bits as *const u32, (ww * wh) as usize);
                let mut v: Vec<u8> = Vec::with_capacity((w * hh * 4) as usize);
                let mut lit = 0u32;
                for y in 0..hh {
                    let row = &src[((cy + y) * ww + cx) as usize..((cy + y) * ww + cx + w) as usize];
                    for &px in row {
                        if px & 0x00F0_F0F0 != 0 {
                            lit += 1;
                        }
                        v.extend_from_slice(&(px | 0xFF00_0000).to_le_bytes());
                    }
                }
                let _ = DeleteObject(dib);
                // black (or nearly) means the window did not render into the print: not a usable snapshot
                if ok && lit as i64 * 100 > (w as i64 * hh as i64) { Pixmap::from_vec(v, IntSize::from_wh(w as u32, hh as u32)?) } else { None }
            }
            Err(_) => None,
        };
        let _ = DeleteDC(mdc);
        ReleaseDC(HWND::default(), sdc);
        out
    }
}

pub fn overview_picture(h: HWND) -> Option<Pixmap> {
    let pid=shell::window_pid(h).to_string();
    let f=snap_files(h.0 as isize).into_iter().find(|f|
        f.file_stem().is_some_and(|s|s.to_string_lossy().split('_').nth(1)==Some(pid.as_str())))?;
    crate::gfx::image_file(&f.to_string_lossy(),480)
}

/// A picture of a window for the dock's window fan: from DWM while it is on screen (even covered), else the
/// snapshot saved when it was minimized (the pid must still match: hwnds get reused). Full size; None if
/// neither is there.
pub fn window_picture(h: HWND) -> Option<Pixmap> {
    if unsafe { IsIconic(h) }.as_bool() {
        let pid = shell::window_pid(h).to_string();
        let f = snap_files(h.0 as isize).into_iter().find(|f| {
            f.file_stem().is_some_and(|s| s.to_string_lossy().split('_').nth(1) == Some(pid.as_str()))
        })?;
        return crate::gfx::image_file(&f.to_string_lossy(), 4096);
    }
    if unsafe { IsHungAppWindow(h) }.as_bool() {
        return None; // PrintWindow would wait for it to paint, holding up the whole fan
    }
    // not held to SNAP_W, a genie snapshot's limit: the fan shrinks the picture to a card anyway, and a window
    // wider than that (maximized on a 4K screen, or across two) came out as a grey card with only the icon (#36)
    grab_window(h, window_rect(h)?, FAN_MAX_W)
}

/// The widest window the fan reads: two 4K screens side by side. Its bitmap is 4 bytes a pixel for a moment.
const FAN_MAX_W: i32 = 2 * 3840;

/// grab_window for several windows at once, one thread each (~12-22 ms apiece). Those that fail are left out, and
/// so are those of a hung app or that take longer than GRAB_WAIT: PrintWindow waits for the app to paint, and this
/// runs on the UI thread when a window is minimized from the dock.
#[test]
fn pending_batch_cancels_on_second_click() {
    let mut g=Genie::new();
    let (tx,rx)=std::sync::mpsc::channel();
    let h=hwnd_of(42);
    g.group=Some(PendingGroup{front:h,pid:1,windows:vec![(h,1)],icon:R{x:1.,y:1.,w:20.,h:20.},
        pour:Pour::Down,started:Instant::now(),rx,images:Vec::new()});
    assert!(g.busy());
    assert!(g.reverse_click(&[h]));
    assert!(!g.busy());
    assert!(tx.send(None).is_err());
    unsafe {let _=DestroyWindow(g.hwnd);}
}

type GrabResult = (isize, Pixmap, R);
type GrabReceiver = std::sync::mpsc::Receiver<Option<GrabResult>>;
struct PendingGroup {
    front: HWND, pid: u32, windows: Vec<(HWND,u32)>, icon: R, pour: Pour,
    started: Instant, rx: GrabReceiver, images: Vec<GrabResult>,
}
fn start_grabs(hs: &[isize]) -> GrabReceiver {
    // PrintWindow can outlive the receiver's timeout. Bound outstanding
    // work across consecutive requests, not just within a single group.
    static IN_FLIGHT: AtomicU32 = AtomicU32::new(0);
    struct Slot;
    impl Drop for Slot {
        fn drop(&mut self) { IN_FLIGHT.fetch_sub(1, Ordering::Relaxed); }
    }
    // Threads take another small window only if the original batch still
    // has time and memory. The number of workers is not the batch size.
    let (tx,rx)=std::sync::mpsc::channel();
    let started=Instant::now();
    let work=Arc::new(Mutex::new((hs.iter().copied().collect::<std::collections::VecDeque<_>>(),
        SNAP_BYTES_ON_SCREEN as usize)));
    for _ in 0..hs.len().min(4) {
        if IN_FLIGHT.try_update(Ordering::Relaxed,Ordering::Relaxed,|n|(n<4).then_some(n+1)).is_err(){break;}
        let permit=Slot;
        let tx=tx.clone();
        let work=work.clone();
        let _=std::thread::Builder::new().name("window-grab".into()).spawn(move||{
            let _permit=permit;
            while started.elapsed()<Duration::from_millis(24) {
                let k={
                    let Ok(mut q)=work.lock() else{break};
                    let Some(k)=q.0.pop_front() else{break};
                    k
                };
                let h=hwnd_of(k);
                if unsafe{IsHungAppWindow(h).as_bool()}{continue;}
                let Some(r)=window_rect(h) else{continue;};
                let (w,height)=(r.right-r.left,r.bottom-r.top);
                if w<=0 || height<=0 || w>SNAP_W {continue;}
                let bytes=(w as usize).saturating_mul(height as usize).saturating_mul(4);
                {
                    let Ok(mut q)=work.lock() else{break};
                    if bytes>q.1 {continue;}
                    q.1-=bytes;
                }
                let got=grab_window(h,r,SNAP_W).map(|img|
                    (k,img,R{x:r.left as f64,y:r.top as f64,w:w as f64,h:height as f64}));
                if tx.send(got).is_err(){break;}
            }
        });
    }
    rx
}

#[cfg(test)]
fn grab_windows(hs: &[isize]) -> Vec<GrabResult> {
    let rx=start_grabs(hs);
    let end = Instant::now() + Duration::from_millis(24);
    let mut out = Vec::new();
    loop {
        match rx.recv_timeout(end.saturating_duration_since(std::time::Instant::now())) {
            Ok(Some(g)) => out.push(g),
            Ok(None) => {}
            Err(_) => break,
        }
    }
    out.sort_by_key(|g| hs.iter().position(|&k| k == g.0));
    out
}

/// `wins` sorted by z-order, front first; any not found among the top-level windows go last.
fn front_first(wins: &[HWND]) -> Vec<HWND> {
    let mut order = Vec::with_capacity(wins.len());
    unsafe {
        let mut h = GetTopWindow(HWND::default()).unwrap_or_default();
        while !h.0.is_null() && order.len() < wins.len() {
            if wins.contains(&h) {
                order.push(h);
            }
            h = GetWindow(h, GW_HWNDNEXT).unwrap_or_default();
        }
    }
    for &w in wins {
        if !order.contains(&w) {
            order.push(w);
        }
    }
    order
}

/// The window's visible frame on screen, clipped to all monitors; None if too small to bother.
// A background-only window can minimize before ever exposing a frame. Never
// substitute a screenshot of whatever is behind it. Use a translucent contour
// at its restore bounds, sharing a single small texture across all such windows.
static CONTOUR: std::sync::OnceLock<Arc<Pixmap>> = std::sync::OnceLock::new();

fn is_contour(img: &Arc<Pixmap>) -> bool {
    CONTOUR.get().is_some_and(|p| Arc::ptr_eq(p, img))
}

fn window_contour(h: HWND) -> Option<Snap> {
    let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe {
        if !IsWindowVisible(h).as_bool() || GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0
            || shell::window_pid(h) == std::process::id() { return None; }
        GetWindowPlacement(h, &mut wp).ok()?;
    }
    let mut rc = wp.rcNormalPosition;
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        if !GetMonitorInfoW(MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() { return None; }
        if wp.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0 {
            rc = mi.rcWork;
        } else {
            let _ = OffsetRect(&mut rc, mi.rcWork.left-mi.rcMonitor.left, mi.rcWork.top-mi.rcMonitor.top);
        }
    }
    let v = virtual_screen();
    let x = (rc.left as f64).max(v.x);
    let y = (rc.top as f64).max(v.y);
    let w = (rc.right as f64).min(v.right()) - x;
    let height = (rc.bottom as f64).min(v.bottom()) - y;
    if w < 80. || height < 60. || w*height > 16_000_000. { return None; }
    let img = CONTOUR.get_or_init(|| {
        let mut image = Pixmap::new(192, 128).unwrap();
        for (i, px) in image.data_mut().chunks_exact_mut(4).enumerate() {
            let (x,y) = (i%192, i/192);
            let light = if x==0 || x==191 || y==0 || y==127 { 217 }
                else { 63 + ((191-x)*38/191 + (127-y)*48/127) as u8 };
            px.copy_from_slice(&[light+32,light+13,light,255]);
        }
        Arc::new(image)
    }).clone();
    Some(Snap { img, rect:R{x,y,w,h:height}, cold:false, at:Instant::now() })
}

fn window_rect(h: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32).is_err() {
            GetWindowRect(h, &mut r).ok()?;
        }
    }
    let v = virtual_screen();
    r.left = r.left.max(v.x as i32);
    r.top = r.top.max(v.y as i32);
    r.right = r.right.min(v.right() as i32);
    r.bottom = r.bottom.min(v.bottom() as i32);
    ((r.right - r.left) >= 80 && (r.bottom - r.top) >= 60).then_some(r)
}

struct WriteJob {
    key: isize,
    pid: u32,
    file: String,
    img: Arc<Pixmap>,
}

// One short-lived encoder. A rapid reversal invalidates the write before
// publication; the window fan can never open a partially encoded PNG.
#[derive(Default)]
struct Writes {
    published:HashMap<isize,std::sync::Weak<Pixmap>>,
    running: bool,
    active: Option<isize>,
    pending: std::collections::VecDeque<WriteJob>,
}

impl Writes {
    fn cancel(&mut self, key: isize) {
        if self.active == Some(key) { self.active = None; }
        self.pending.retain(|j| j.key != key);
        self.published.remove(&key);
    }

    fn durable(&self,key:isize,img:&Arc<Pixmap>)->bool{
        self.published.get(&key).is_some_and(|p|std::ptr::eq(p.as_ptr(),Arc::as_ptr(img)))
    }
    fn enqueue(&mut self, job: WriteJob) {
        self.cancel(job.key);
        self.pending.push_back(job);
        while self.pending.len() > 4 || (self.pending.len() > 1 &&
            self.pending.iter().map(|j| j.img.data().len()).sum::<usize>() > 24 << 20) {
            self.pending.pop_front();
        }
    }
}

static WRITES: std::sync::LazyLock<Mutex<Writes>> = std::sync::LazyLock::new(Default::default);

fn queue_write(job: WriteJob) {
    let Ok(mut q) = WRITES.lock() else { return };
    q.enqueue(job);
    if q.running { return; }
    q.running = true;
    if std::thread::Builder::new().name("persist".into()).spawn(write_snapshots).is_err() {
        *q = Writes::default();
    }
}

fn write_snapshots() {
    let dir = snap_dir();
    let _ = std::fs::create_dir_all(&dir);
    let tmp = std::path::Path::new(&dir).join("encoding.part");
    loop {
        let job = {
            let Ok(mut q) = WRITES.lock() else { return };
            let Some(j) = q.pending.pop_front() else { q.running = false; return };
            q.active = Some(j.key);
            j
        };
        let img = &job.img;
        let saved = crate::gfx::save_png(&tmp.to_string_lossy(), img.width(), img.height(), img.data());
        let old = snap_files(job.key);
        let Ok(mut q) = WRITES.lock() else { return };
        let valid = q.active.take() == Some(job.key) && shell::window_pid(hwnd_of(job.key)) == job.pid;
        if saved && valid && std::fs::rename(&tmp, &job.file).is_ok() {
            q.published.retain(|_,v|v.strong_count()>0);
            q.published.insert(job.key,Arc::downgrade(img));
            drop(q);
            for path in old {
                if path != std::path::Path::new(&job.file) { let _ = std::fs::remove_file(path); }
            }
        } else {
            drop(q);
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

#[test]
fn snapshot_queue_cancels_stale_and_bounds_backlog() {
    let mut q = Writes { active: Some(1), ..Default::default() };
    let img = Arc::new(Pixmap::new(1, 1).unwrap());
    for key in [1, 2, 3, 4, 5, 3] {
        q.enqueue(WriteJob { key, pid: 1, file: String::new(), img: img.clone() });
    }
    assert_eq!(q.active, None);
    assert_eq!(q.pending.iter().map(|j| j.key).collect::<Vec<_>>(), [2, 4, 5, 3]);
    q.published.insert(5,Arc::downgrade(&img));
    assert!(q.durable(5,&img));
    assert!(!q.durable(5,&Arc::new(img.as_ref().clone())));
    q.cancel(5);
    assert!(!q.durable(5,&img));
    assert_eq!(q.pending.len(), 3);
}

fn snap_dir() -> String {
    if cfg!(test) { return format!("{}\\snaps", crate::config::dir()); }
    format!("{}\\MacDock-Preview-V2\\snaps", std::env::var("LOCALAPPDATA").unwrap_or_default())
}

fn snap_files(h: isize) -> Vec<std::path::PathBuf> {
    let prefix = format!("{h}_");
    std::fs::read_dir(snap_dir())
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| {
            let n = n.to_string_lossy();
            n.starts_with(&prefix) && n.strip_suffix(".png").is_some_and(|stem| {
                stem.split('_').count() == 6 && stem.split('_').all(|v| v.parse::<i64>().is_ok())
            })
        })).collect())
        .unwrap_or_default()
}

fn forget(h: isize) {
    if let Ok(mut q) = WRITES.lock() { q.cancel(h); }
    for f in snap_files(h) {
        let _ = std::fs::remove_file(f);
    }
}

/// Small diagnostic log of animations that could not play, kept under ~100 KB.
fn log(s: &str) {
    let path = format!("{}\\genie.log", crate::config::dir());
    if std::fs::metadata(&path).map(|m| m.len() > 100_000).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{t} {s}");
    }
}

thread_local! {
    static LOOP: std::cell::Cell<(f64, f64, u32)> = const { std::cell::Cell::new((0.0, 0.0, 0)) };
}

/// Main loop timings (dock frame ms, DwmFlush ms), summed while an animation runs.
pub fn loop_times(dock: f64, flush: f64) {
    LOOP.with(|c| {
        let (d, f, n) = c.get();
        c.set((d + dock, f + flush, n + 1));
    });
}

fn on_battery() -> bool {
    let mut ps = windows::Win32::System::Power::SYSTEM_POWER_STATUS::default();
    unsafe { windows::Win32::System::Power::GetSystemPowerStatus(&mut ps).is_ok() && ps.ACLineStatus == 0 }
}

fn describe(h: HWND) -> String {
    let pid = shell::window_pid(h);
    format!("pid {pid} ({:?})", h.0)
}

// ------------------------------------------------------------------ the low-level mouse hook
// Only post hints. No input is held while the overlay prepares its first frame.

static OVERLAY: AtomicIsize = AtomicIsize::new(0);

static ARMED_FOR: AtomicIsize = AtomicIsize::new(0);
static ARM_X: AtomicI32 = AtomicI32::new(0);
static ARM_Y: AtomicI32 = AtomicI32::new(0);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);

fn hwnd_of(v: isize) -> HWND {
    HWND(v as *mut _)
}



unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let ms = &*(l.0 as *const MSLLHOOKSTRUCT);
        let ov = hwnd_of(OVERLAY.load(Ordering::Relaxed));
        if ov.is_invalid(){
            let edge=hwnd_of(STAGE_EDGE.load(Ordering::Relaxed));
            if !edge.is_invalid() && matches!(w.0 as u32,WM_LBUTTONDOWN|WM_LBUTTONUP){
                let msg=if w.0 as u32==WM_LBUTTONDOWN{WM_HOOK_DOWN}else{WM_STAGE_UP};
                let _=PostMessageW(edge,msg,WPARAM(ms.pt.x as usize),LPARAM(ms.pt.y as isize));
            }
            return CallNextHookEx(None,code,w,l);
        }
        // Leave normal Explorer context menus alone. Resolve only deliberate
        // Ctrl+right clicks on the desktop, never on other applications.
        if w.0==WM_RBUTTONDOWN as usize {
            DESKTOP_CLICK.store(false,Ordering::Relaxed);
            if !ov.0.is_null() && windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(17)<0 {
                let root=GetAncestor(WindowFromPoint(ms.pt),GA_ROOT);
                if crate::is_desktop(root) {
                    DESKTOP_CLICK.store(true,Ordering::Relaxed);
                    return LRESULT(1);
                }
            }
        } else if w.0==WM_RBUTTONUP as usize && DESKTOP_CLICK.swap(false,Ordering::Relaxed) {
            if crate::is_desktop(GetAncestor(WindowFromPoint(ms.pt),GA_ROOT)) {
                let _=PostMessageW(ov,WM_DESKTOP_MENU,WPARAM(ms.pt.x as usize),LPARAM(ms.pt.y as isize));
            }
            return LRESULT(1);
        }
        if w.0==WM_MOUSEMOVE as usize {
            // No window queries, capture or waiting in the input hook.
            let d=CAP_DPI.load(Ordering::Relaxed);
            let x=CAP_RIGHT.load(Ordering::Relaxed).saturating_sub(ms.pt.x);
            let y=ms.pt.y.saturating_sub(CAP_TOP.load(Ordering::Relaxed));
            let near=(60*d/96..=180*d/96).contains(&x) && (0..=64*d/96).contains(&y);
            if near!=IN_CAPTION.load(Ordering::Relaxed) {
                IN_CAPTION.store(near,Ordering::Relaxed);
                if near {let _=PostMessageW(ov,WM_CAPTION_NEAR,WPARAM(ms.pt.x as u32 as usize),LPARAM(ms.pt.y as isize));}
            }
        }
        if w.0 == WM_LBUTTONDOWN as usize {
            let _ = PostMessageW(ov, WM_HOOK_DOWN, WPARAM(ms.pt.x as u32 as usize), LPARAM(ms.pt.y as isize));
        } else if w.0 == WM_LBUTTONUP as usize {
            if crate::stage::TRACK_TAP.load(Ordering::Relaxed){
                let _=PostMessageW(ov,WM_STAGE_UP,WPARAM(ms.pt.x as usize),LPARAM(ms.pt.y as isize));
            }
            let armed = ARMED_FOR.load(Ordering::Acquire);
            if armed != 0 {
                let near = (ms.pt.x - ARM_X.load(Ordering::Relaxed)).abs() < 12 && (ms.pt.y - ARM_Y.load(Ordering::Relaxed)).abs() < 12;
                let _ = PostMessageW(ov, WM_HOOK_UP, WPARAM(near as usize), LPARAM(armed));
            }
        }
    }
    CallNextHookEx(None, code, w, l)
}

static STAGE_EDGE:AtomicIsize=AtomicIsize::new(0);
pub fn stage_edge(edge:HWND){
    STAGE_EDGE.store(edge.0 as isize,Ordering::Relaxed);
    if OVERLAY.load(Ordering::Relaxed)==0 {
        if edge.is_invalid(){stop_mouse_hook();}else{start_mouse_hook();}
    }
}
fn start_mouse_hook() {
    if HOOK_THREAD.compare_exchange(0,u32::MAX,Ordering::AcqRel,Ordering::Relaxed).is_err() {
        return;
    }
    if std::thread::Builder::new().name("mouse-hook".into()).spawn(|| unsafe {
        let mut msg=MSG::default();
        let _=PeekMessageW(&mut msg,None,0,0,PM_NOREMOVE);
        if HOOK_THREAD.compare_exchange(u32::MAX,GetCurrentThreadId(),Ordering::AcqRel,Ordering::Relaxed).is_err(){return;}
        let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), HINSTANCE::from(GetModuleHandleW(None).unwrap_or_default()), 0);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
        if let Ok(h) = hook {
            let _ = UnhookWindowsHookEx(h);
        }
    }).is_err(){HOOK_THREAD.store(0,Ordering::Release);}
}

fn stop_mouse_hook() {
    if STAGE_EDGE.load(Ordering::Relaxed)!=0{return;}
    let tid = HOOK_THREAD.swap(0, Ordering::Relaxed);
    if tid != 0 && tid!=u32::MAX {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

// ------------------------------------------------------------------ overlay window

unsafe extern "system" fn overlay_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => push(Ev::Genie(GenieEv::Timer(w.0))),
        WM_CAPTURED => push(Ev::Genie(GenieEv::Captured(w.0))),
        WM_STAGE_UP => push(Ev::StageTap(w.0 as i32,l.0 as i32,false)),
        WM_DESKTOP_MENU => push(Ev::DesktopMenu(w.0 as i32,l.0 as i32)),
        WM_CAPTION_NEAR => push(Ev::Genie(GenieEv::Near(w.0 as u32 as i32,l.0 as i32))),
        WM_CAPTION_READY => push(Ev::Genie(GenieEv::CaptionReady)),
        WM_HOOK_DOWN => push(Ev::Genie(GenieEv::Down(w.0 as u32 as i32, l.0 as i32))),
        WM_HOOK_UP => push(Ev::Genie(GenieEv::Up(l.0, w.0 != 0))),
        WM_DISPLAYCHANGE => push(Ev::Genie(GenieEv::Display)),
        WM_POWERBROADCAST if matches!(w.0, 7 | 18) => {
            push(Ev::Genie(GenieEv::Display));
            return LRESULT(1);
        }
        WM_DPICHANGED => return LRESULT(0), // we place ourselves in pixels
        _ => {}
    }
    DefWindowProcW(h, msg, w, l)
}

fn create_overlay() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW { lpfnWndProc: Some(overlay_proc), hInstance: hinst.into(), lpszClassName: w!("MacDockGenie"), ..Default::default() };
        RegisterClassW(&wc);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            w!("MacDockGenie"), w!("MacDock Genie"), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None,
        )
        .unwrap()
    }
}

// ------------------------------------------------------------------ the genie

// Reuse the original strip mesh and stacking order. Only the playhead changes direction.
struct Playhead {
    time: f64,
    last: f64,
    speed: f64,
    frame: f64,
    backwards: bool,
}

impl Playhead {
    fn new() -> Self {
        Self { time: 0.0, last: 0.0, speed: 1.0, frame: 1.0 / 60.0, backwards: false }
    }

    fn present(&mut self, elapsed: f64, end: f64) -> bool {
        // Drop only the excess of a late refresh, never repay it as a second jump.
        let observed = elapsed.max(self.last);
        let interval = observed - self.last;
        // A single stalled frame must not raise its own travel limit.
        if (0.002..=0.035).contains(&interval) && interval <= self.frame * 2.5 {
            self.frame += (interval - self.frame) * 0.18;
        }
        let cap = (self.frame * 2.5).clamp(0.009, 0.040);
        let arrived = self.advance(observed.min(self.last + cap), end);
        self.last = observed;
        arrived
    }

    fn advance(&mut self, elapsed: f64, end: f64) -> bool {
        let dt = (elapsed - self.last).max(0.0);
        self.last = self.last.max(elapsed);
        let dir = if self.backwards { -1.0 } else { 1.0 };
        // Integrate a short exponential velocity transition exactly, independent of frame rate.
        let tau = 0.020;
        let change = (self.speed - dir) * (1.0 - (-dt / tau).exp());
        self.time = (self.time + dir * dt + tau * change).clamp(0.0, end);
        self.speed -= change;
        if self.backwards { self.time <= 0.0 } else { self.time >= end }
    }
}

struct Anim {
    head: Playhead,
    initial_restore: bool,
    /// the windows animating together, back to front (the last one is the window in front)
    items: Vec<Item>,
    looks: Vec<Look>,
    icon: R,
    pour: Pour,
    restore: bool,
    duration: f64, // shared across the batch
    frame: u32,
    start: Instant,
    /// (first, last) refresh time of the motion on the DWM clock; None falls back to `start`
    vsync: Option<(f64, f64)>,
    started: Then,
    // A covered window may have missed the capture deadline. Reverse the
    // complete minimize operation, including windows without a mesh.
    reverse_windows: Vec<(HWND, u32)>,
    done: Then,
    finished: Option<Instant>,
    /// restore: when the windows were first seen out of the dock
    shown: Option<Instant>,
    stats: Stats,
}

/// One window in an animation: its snapshot, where it sits, and how long after the start it begins to move.
struct Item {
    h: isize,
    img: Arc<Pixmap>,
    win: R,
}

// One gesture owns one playhead, including during a reversal.
fn group_progress(head:&mut Playhead, elapsed:f64, duration:f64, restore:bool)->(bool,f64){
    let arrived=head.present(elapsed,duration);
    let p=(head.time/duration).clamp(0.,1.);
    (arrived,if restore{1.-p}else{p})
}

#[test]
fn group_latency_is_bounded(){
    for hz in [60,120,144,165,240] {
        for n in 1..100 {
            let mut head=Playhead::new();
            for frame in 0..=hz {
                let (done,p)=group_progress(&mut head,frame as f64/hz as f64,0.5,false);
                assert!((0..n).all(|_| (0.0..=1.0).contains(&p)));
                if done {assert!(frame<=hz/2+1);break;}
                assert!(frame<hz);
            }
        }
    }
}

pub(crate) fn diagnostics()->bool{
    static ENABLED:std::sync::OnceLock<bool>=std::sync::OnceLock::new();
    *ENABLED.get_or_init(||std::env::var_os("MACDOCK_GENIE_STATS").is_some_and(|v|v=="1"))
}

/// Frame timing of one animation, written to genie.log when it ends.
#[derive(Default)]
struct Stats {
    last: Option<Instant>,
    frames: u32,
    gaps:Vec<f64>,
    cpu_ms:f64,
    present_wait:f64,
    upload:f64,
    gap_sum: f64,
    gap_max: f64,
    raster: f64,
    present: f64,
}

// Queue identities only. A waiting restore must not consume its snapshot until
// it owns the overlay. Revalidate HWND and process after the wait.
struct WaitingRestore {
    wins: Vec<(HWND,u32)>,
    icon: R,
    pour: Pour,
}

impl WaitingRestore {
    fn live(self) -> Vec<HWND> {
        self.wins.into_iter().filter_map(|(h,pid)|
            (pid!=0 && shell::window_pid(h)==pid && unsafe { IsIconic(h) }.as_bool()).then_some(h)).collect()
    }
}

// Store identities only. Native requests have already been handled by Windows,
// whereas a Dock click must still minimize its foreground window under the overlay.
struct WaitingMinimize {
    h: HWND, pid: u32, icon: R, pour: Pour, dock: bool, at: Instant, group:Vec<(HWND,u32)>,
}

pub struct Genie {
    group: Option<PendingGroup>,
    minimizes: std::collections::VecDeque<WaitingMinimize>,
    restores: std::collections::VecDeque<WaitingRestore>,
    last_overlay: Instant,
    heap_cooled: bool,
    heap_pass: Option<Instant>,
    hwnd: HWND,
    snaps: HashMap<isize, Snap>,
    capture: Option<(isize, R, Arc<Mutex<Option<Pixmap>>>)>,
    capture_id: usize,
    capture_pid: u32,
    capture_window_only: bool,
    capture_at: Instant,
    pending: Vec<(Instant, isize)>,
    anim: Option<Anim>,
    prime: Option<CaptionFrame>,
    armed: Option<(isize, Arc<Pixmap>, R)>,
    disarm_at: Option<Instant>,
    surface: Option<(Surface, R)>, // CPU path: pixels and where they map on screen
    gpu: Option<Gpu>,
    gpu_area: Option<R>, // GPU path: where the overlay sits on screen
    gpu_tried: bool,
    retry_gpu_at: Option<Instant>,
    original_min_animate: Option<bool>,
    paused: bool,
    stores: u32,
    /// (minimize, restore) length in seconds, from the settings
    pub secs: (f64, f64),
    /// Stacking of minimized windows, from when they went into the dock: higher was further in front. A
    /// restore brings them back in this order, so the overlay and the real windows agree on what is on top.
    stack: HashMap<isize, u64>,
    stack_seq: u64,
    /// the windows of the last dock minimize, already placed in `stack` (their own minimize events follow)
    stack_batch: Vec<isize>,
}

impl Genie {
    pub fn new() -> Genie {
        let hwnd = create_overlay();
        OVERLAY.store(hwnd.0 as isize, Ordering::Relaxed);
        Genie {
            minimizes: Default::default(), restores: Default::default(), last_overlay: Instant::now(), heap_cooled: false, heap_pass: None,
            group: None, hwnd, snaps: HashMap::new(), capture: None, capture_id:0, capture_pid:0, capture_window_only:false, capture_at:Instant::now(), pending: Vec::new(), anim: None, prime:None, armed: None, disarm_at: None, surface: None,
            gpu: None, gpu_area: None, gpu_tried: false, retry_gpu_at: None, original_min_animate: None, paused: false, stores: 0,
            secs: (0.56, 0.5), stack: HashMap::new(), stack_seq: 0, stack_batch: Vec::new(),
        }
    }

    pub fn start(&mut self) {
        // Windows' own minimize animation would fight ours
        self.original_min_animate = Some(read_min_animate().unwrap_or(true));
        set_min_animate(false);
        self.clean_persisted();
        caption_zone(unsafe {GetForegroundWindow()});
        start_mouse_hook();
        unsafe {
            SetTimer(self.hwnd, TIMER_CAPTURE, 6000, None);
        }
    }

    pub fn stop(&mut self) {
        self.minimizes.clear();
        while let Some(job)=self.restores.pop_front() {
            let wins=job.live();
            if let Some(&h)=wins.first() { restore_async(h,wins); }
        }
        OVERLAY.store(0,Ordering::Relaxed);
        stop_mouse_hook();
        if let Some(on) = self.original_min_animate.take() {
            set_min_animate(on);
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    pub fn cover_armed(&self)->bool {self.armed.is_some()}

    pub fn busy(&self) -> bool {
        self.group.is_some() || !self.minimizes.is_empty() || !self.restores.is_empty() || self.anim.is_some()
    }

    /// Game mode: no mouse hook in the input path, no screen captures, drop what can be captured again.
    pub fn pause(&mut self, on: bool) {
        if on == self.paused {
            return;
        }
        self.paused = on;
        if on {self.group=None;}
        unsafe {
            if on {
                let _ = KillTimer(self.hwnd, TIMER_CAPTURE);
                stop_mouse_hook();
                self.reset_overlay();
                self.snaps.retain(|&k, _| IsIconic(hwnd_of(k)).as_bool());
                // The overlay and driver resources were released together above.
            } else {
                start_mouse_hook();
                SetTimer(self.hwnd, TIMER_CAPTURE, 6000, None);
            }
        }
    }

    // -------------------------------------------------------------- snapshots

    /// Off the UI thread unless `sync` (the dock or a minimize button is about to minimize it).
    fn capture(&mut self, h: HWND, sync: bool) {
        // Desktop transitions expose intermediate windows and wallpaper. Neither
        // is a useful source for a subsequent minimize. Preserve synchronous clicks.
        if !sync && (crate::desktop_slide::active() || crate::is_desktop(h)) {return;}
        // A newly exposed window may be minimized before the previous pour ends.
        // Only read that window's own pixels while the overlay covers the screen.
        let window_only = self.anim.is_some() || self.armed.is_some();
        if window_only && (sync || self.snaps.contains_key(&(h.0 as isize))
            || self.anim.as_ref().is_some_and(|a| a.items.iter().any(|i| i.h == h.0 as isize))) { return; }
        unsafe {
            if self.paused || h.0.is_null() || (self.capture.is_some() && !sync) || !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
                return;
            }
        }
        if shell::window_pid(h) == std::process::id() {
            return;
        }
        let Some(r) = window_rect(h) else { return };
        let rect = R { x: r.left as f64, y: r.top as f64, w: (r.right - r.left) as f64, h: (r.bottom - r.top) as f64 };
        if sync {
            if let Some(img) = grab(r, SNAP_W) {
                // A quick release may have removed the window during the screen read.
                // In that case keep the last foreground image instead of the desktop.
                if !unsafe { IsIconic(h) }.as_bool() || !self.snaps.contains_key(&(h.0 as isize)) {
                    self.store(h.0 as isize, img, rect);
                }
            }
            return;
        }
        let slot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        self.capture_id = self.capture_id.wrapping_add(1);
        let id = self.capture_id;
        self.capture_pid = shell::window_pid(h);
        self.capture_window_only = window_only;
        self.capture_at = Instant::now();
        let ov = self.hwnd.0 as isize;
        let rr = (r.left, r.top, r.right, r.bottom);
        let key = h.0 as isize;
        if std::thread::Builder::new()
            .name("snapshot".into())
            .spawn(move || {
                // Only the background fallback is bounded by area. Button and Dock
                // captures still use the full SNAP_W budget.
                let pixels=(rr.2-rr.0).max(1) as f64*(rr.3-rr.1).max(1) as f64;
                let limit=((rr.2-rr.0) as f64*(720000./pixels).sqrt()).round() as i32;
                let img = periodic_image(key, RECT { left: rr.0, top: rr.1, right: rr.2, bottom: rr.3 }, limit.clamp(1,SNAP_W), window_only);
                if let Ok(mut g) = out.lock() {
                    *g = img;
                }
                unsafe {
                    let _ = PostMessageW(hwnd_of(ov), WM_CAPTURED, WPARAM(id), LPARAM(0));
                }
            })
            .is_ok()
        {
            self.capture = Some((h.0 as isize, rect, slot));
        }
    }

    // A completed worker can be ahead of its WM_CAPTURED in the UI queue.
    // Use only this window's fresh image and never wait on its worker.
    fn take_ready(&mut self, key:isize, pid:u32) -> Option<(Pixmap,R)> {
        let (target, rect, slot) = self.capture.as_ref()?;
        if key != *target || pid == 0 || pid != self.capture_pid ||
           self.capture_at.elapsed() > Duration::from_millis(750) { return None; }
        let rect = *rect;
        let img = slot.try_lock().ok()?.take()?;
        self.capture = None;
        Some((img,rect))
    }

    fn captured(&mut self, id:usize) {
        if id != self.capture_id { return; }
        let Some((h, rect, slot)) = self.capture.take() else { return };
        if self.capture_pid == 0 || shell::window_pid(hwnd_of(h)) != self.capture_pid ||
            self.snaps.get(&h).is_some_and(|s|s.at >= self.capture_at) { return; }
        if self.minimizes.iter().any(|j| !j.dock && j.h == hwnd_of(h) && j.pid == self.capture_pid)
            && self.capture_at.elapsed() < Duration::from_millis(750) && !self.snaps.contains_key(&h) {
            if let Some(img) = slot.lock().ok().and_then(|mut g| g.take()) {
                self.store(h, img, rect);
            }
            return;
        }
        // A newer synchronous capture may already have started a pour.
        // A late background grab must never replace its restore image.
        if (!self.capture_window_only && (self.busy() || self.armed.is_some())) || unsafe { IsIconic(hwnd_of(h)) }.as_bool() || unsafe { GetForegroundWindow() } != hwnd_of(h) {
            return;
        }
        let img = slot.lock().ok().and_then(|mut g| g.take());
        if let Some(img) = img {
            self.store(h, img, rect);
        }
    }

    fn store(&mut self, h: isize, img: Pixmap, rect: R) {
        if self.paused {
            return;
        }
        self.snaps.insert(h, Snap { cold:false, img: Arc::new(img), rect, at: Instant::now() });
        self.stack.retain(|&key, _| unsafe { IsWindow(hwnd_of(key)).as_bool() });
        self.stores += 1;
        self.prune();
    }

    /// A minimized window can't be captured again, so its snapshot is the only way to animate it back: keep
    /// those (the newest in memory, all on disk) and evict only snapshots of windows still on screen.
    fn prune(&mut self) {
        let gone: Vec<isize> = self.snaps.keys().copied().filter(|&k| !unsafe { IsWindow(hwnd_of(k)) }.as_bool()).collect();
        for k in gone {
            self.snaps.remove(&k);
            forget(k);
        }
        for want_iconic in [false, true] {
            let mut v: Vec<(isize, Instant)> = self
                .snaps
                .iter()
                .filter(|(&k, _)| unsafe { IsIconic(hwnd_of(k)) }.as_bool() == want_iconic)
                .map(|(&k, s)| (k, s.at))
                .collect();
            let (max, budget) = if want_iconic { (MAX_MINIMIZED, SNAP_BYTES_MINIMIZED) } else { (MAX_SNAPS, SNAP_BYTES_ON_SCREEN) };
            v.sort_by_key(|x| std::cmp::Reverse(x.1)); // newest first
            if !want_iconic {
                for (k, _) in v.iter().skip(1) {
                    // Avoid copying a full desktop on the frame thread. Shared
                    // snapshots are in flight and will be reconsidered later.
                    if self.snaps.get(k).is_some_and(|s| s.img.width() >= OLD_SNAP_W * 2 && Arc::strong_count(&s.img) == 1) {
                        if let Some(mut s) = self.snaps.remove(k) {
                            s.img = Arc::new(crate::gfx::shrink(Arc::unwrap_or_clone(s.img), OLD_SNAP_W));
                            self.snaps.insert(*k, s);
                        }
                    }
                }
            }
            let mut used = 0usize;
            for (i, (k, _)) in v.iter().enumerate() {
                used += self.snaps.get(k).map_or(0, |s| s.img.data().len());
                if i > 0 && (i >= max || used > budget) {
                    self.snaps.remove(k);
                }
            }
        }
    }

    // ---------- snapshots on disk, so minimized windows still animate back after a restart (same files as C#)

    fn persist(&self, h: HWND, s: &Snap) {
        if is_contour(&s.img) { return; }
        let pid = shell::window_pid(h);
        let r = s.rect;
        let hv = h.0 as isize;
        let file = format!("{}\\{hv}_{pid}_{}_{}_{}_{}.png", snap_dir(), r.x as i32, r.y as i32, r.w as i32, r.h as i32);
        queue_write(WriteJob { key: hv, pid, file, img: s.img.clone() });
    }

    /// Snapshot of a minimized window from disk (the hwnd may have been reused: the pid must still match).
    fn load_persisted(&self, h: HWND) -> Option<Snap> {
        let hv = h.0 as isize;
        for f in snap_files(hv) {
            let name = f.file_stem()?.to_string_lossy().into_owned();
            let p: Vec<&str> = name.split('_').collect();
            if p.len() != 6 {
                continue;
            }
            let n: Vec<f64> = p[2..].iter().filter_map(|s| s.parse().ok()).collect();
            if n.len() != 4 || p[1].parse::<u32>().ok() != Some(shell::window_pid(h)) {
                continue;
            }
            let img = crate::gfx::image_file(&f.to_string_lossy(), 4096)?;
            return Some(Snap { cold:false, img: Arc::new(img), rect: R { x: n[0], y: n[1], w: n[2], h: n[3] }, at: Instant::now() });
        }
        None
    }

    /// On start: delete snapshots of windows that are gone or no longer minimized.
    fn clean_persisted(&self) {
        let Ok(dir) = std::fs::read_dir(snap_dir()) else { return };
        for f in dir.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name == "encoding.part" { let _ = std::fs::remove_file(f.path()); continue; }
            if !name.ends_with(".png") { continue; }
            let p: Vec<&str> = name.trim_end_matches(".png").split('_').collect();
            if p.len() != 6 || !p.iter().all(|s| s.parse::<i64>().is_ok()) { continue; }
            let keep = p.len() == 6
                && match (p[0].parse::<isize>(), p[1].parse::<u32>()) {
                    (Ok(h), Ok(pid)) => {
                        let live = unsafe { IsWindow(hwnd_of(h)).as_bool() && IsIconic(hwnd_of(h)).as_bool() };
                        live && shell::window_pid(hwnd_of(h)) == pid
                    }
                    _ => false,
                };
            if !keep {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }

    // -------------------------------------------------------------- playing

    /// Make sure the surface covers `area` (screen pixels).
    fn ensure_surface(&mut self, area: R) {
        let area = area.grow(2.0); // fractional placement and edge antialiasing
        if !self.gpu_tried {
            self.gpu_tried = true;
            match Gpu::new() {
                Ok(g) => self.gpu = Some(g),
                Err(e) => {
                    self.defer_gpu_retry();
                    log(&format!("GPU genie unavailable, using the CPU: {e}"));
                }
            }
        }
        if let Some(g) = self.gpu.as_mut() {
            if let Some(r) = &self.gpu_area {
                if r.x <= area.x && r.y <= area.y && r.right() >= area.right() && r.bottom() >= area.bottom() {
                    return;
                }
            }
            let a = R { x: area.x.floor(), y: area.y.floor(), w: area.w.ceil() + 2.0, h: area.h.ceil() + 2.0 };
            match g.set_area(a.x as i32, a.y as i32, a.w as u32, a.h as u32) {
                Ok(()) => {
                    self.gpu_area = Some(a);
                    return;
                }
                Err(e) => self.gpu_failed(&e),
            }
        }
        if let Some((_, r)) = &self.surface {
            if r.x <= area.x && r.y <= area.y && r.right() >= area.right() && r.bottom() >= area.bottom() {
                return;
            }
        }
        let a = R { x: area.x.floor(), y: area.y.floor(), w: area.w.ceil() + 2.0, h: area.h.ceil() + 2.0 };
        self.surface = Surface::new(a.w as u32, a.h as u32).map(|s| (s, a));
    }

    /// Render the mesh at progress p and push only its bounding box to the overlay.
    // Avoid retrying inside a gesture or repeatedly loading a broken driver.
    fn defer_gpu_retry(&mut self) {
        self.retry_gpu_at = Some(Instant::now()+Duration::from_secs(60));
        crate::gfx::release_idle_device();
    }

    /// Finish the current gesture on the CPU after device loss.
    fn gpu_failed(&mut self, e: &windows::core::Error) {
        log(&format!("GPU genie failed, falling back to the CPU: {e}"));
        let visible = self.gpu.as_ref().is_some_and(|g| unsafe { IsWindowVisible(g.hwnd).as_bool() });
        self.gpu = None;
        self.defer_gpu_retry();
        if let Some(a) = self.gpu_area.take() {
            self.surface = Surface::new(a.w as u32, a.h as u32).map(|s| (s, a));
        }
        if visible {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    /// The window that shows the animation: the GPU overlay when that path works, else the layered one.
    fn overlay(&self) -> HWND {
        self.gpu.as_ref().map_or(self.hwnd, |g| g.hwnd)
    }

    /// Returns (raster ms, present ms); on the GPU path both are CPU time spent submitting.
    // UpdateLayeredWindow copies the pixels. Drop the staging DIB immediately.
    // Keep this click-through cover visible across GPU creation and swap-chain resize.
    fn cover(&self, img: &Pixmap, rect: R) -> bool {
        if !self.upload_cover(img,rect) {return false;}
        unsafe {let _=ShowWindow(self.hwnd,SW_SHOWNOACTIVATE);}
        true
    }

    fn upload_cover(&self, img: &Pixmap, rect: R) -> bool {
        let (w, h) = (rect.w as u32, rect.h as u32);
        if w == 0 || h == 0 || w as u64 * h as u64 > 9_000_000 { return false; }
        let Some(mut sf) = Surface::new(w, h) else { return false };
        if (w, h) == (img.width(), img.height()) {
            sf.pixmap().data_mut().copy_from_slice(img.data());
        } else {
            sf.pixmap().draw_pixmap(0, 0, img.as_ref(), &tiny_skia::PixmapPaint::default(),
                tiny_skia::Transform::from_scale(w as f32 / img.width() as f32, h as f32 / img.height() as f32), None);
        }
        sf.present(self.hwnd, rect.x as i32, rect.y as i32);
        let mut actual=RECT::default();
        unsafe {GetWindowRect(self.hwnd,&mut actual).is_ok() && actual.left==rect.x as i32 &&
            actual.top==rect.y as i32 && actual.right-actual.left==w as i32 && actual.bottom-actual.top==h as i32}
    }

    // Cache monitor/DPI geometry at admission. Every window shares the same progress.
    fn draw_set(&mut self, set:&[Item], looks:&[Look], p:f64, icon:R, alpha:f64, pour:Pour)->(f64,f64){
        let Some(front)=set.last() else{return (0.,0.)};
        let (img,win)=(&front.img,front.win);
        let alpha=if set.len()==1 && is_contour(img){alpha*(0.20+0.42*p)}else{alpha};
        if let (Some(g),Some(a))=(self.gpu.as_mut(),self.gpu_area){
            let t0=Instant::now();
            let shape=|i:usize|shape_toward(set[i].win.grow(looks[i].margin as f64),icon,p,pour);
            let submitted=if set.len()==1{
                g.draw_many(&[(img,shape(0).as_slice(),looks[0])],(a.x,a.y),alpha as f32,pour!=Pour::Down)
            }else{
                let rows:Vec<_>=(0..set.len()).map(shape).collect();
                let meshes:Vec<_>=rows.iter().enumerate().map(|(i,r)|(&set[i].img,r.as_slice(),looks[i])).collect();
                g.draw_many(&meshes,(a.x,a.y),alpha as f32,pour!=Pour::Down)
            };
            match submitted {
                Ok(()) => return (0.0, t0.elapsed().as_secs_f64() * 1e3),
                Err(e) => self.gpu_failed(&e),
            }
        }
        let rows = shape_toward(win, icon, p, pour);
        let Some((sf, area)) = self.surface.as_mut() else { return (0.0, 0.0) };
        let (mut l, mut r, mut t, mut b) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        if pour == Pour::Down {
            for &(a, c, _) in &rows {
                l = l.min(a);
                r = r.max(c);
            }
            (t, b) = (rows[0].2, rows[ROWS].2);
        } else {
            for &(top, bot, x) in &rows {
                t = t.min(top);
                b = b.max(bot);
                l = l.min(x);
                r = r.max(x);
            }
        }
        // bounding box in surface pixels, one pixel of slack for the antialiased edges
        let x0 = ((l - area.x).floor() as i32 - 1).clamp(0, sf.w as i32);
        let y0 = ((t - area.y).floor() as i32 - 1).clamp(0, sf.h as i32);
        let x1 = ((r - area.x).ceil() as i32 + 1).clamp(0, sf.w as i32);
        let y1 = ((b - area.y).ceil() as i32 + 1).clamp(0, sf.h as i32);
        let (bw, bh) = ((x1 - x0).max(1), (y1 - y0).max(1));
        let stride = sf.w as usize;
        let (dw, dh) = (sf.w as isize, sf.h as isize);
        let start = (y0 as usize * stride + x0 as usize) * 4;
        let bytes = sf.bytes();
        let t0 = Instant::now();
        if start < bytes.len() && pour == Pour::Down {
            raster(&mut bytes[start..], stride, area.x + x0 as f64, area.y + y0 as f64, bw as usize, bh as usize, &rows, img);
        } else if pour != Pour::Down {
            let (win_s, icon_s) = shaped_pair(win, icon, pour);
            let shaped = shape(win_s, icon_s, p);
            let (mut sl, mut sr) = (f64::MAX, f64::MIN);
            for &(a, c, _) in &shaped {
                sl = sl.min(a);
                sr = sr.max(c);
            }
            let (st, sb) = (shaped[0].2.min(shaped[ROWS].2), shaped[0].2.max(shaped[ROWS].2));
            let sw = ((sr - sl).ceil() as usize).max(1) + 2;
            let sh = ((sb - st).ceil() as usize).max(1) + 2;
            let mut tmp = vec![0u8; sw * sh * 4];
            let (sox, soy) = (sl - 1.0, st - 1.0);
            raster(&mut tmp, sw, sox, soy, sw, sh, &shaped, img);
            for py in 0..sh {
                for px in 0..sw {
                    let si = (py * sw + px) * 4;
                    if tmp[si + 3] == 0 {
                        continue;
                    }
                    let (sx, sy) = match pour {
                        Pour::Left => (-(soy + py as f64), sox + px as f64),
                        _ => (soy + py as f64, sox + px as f64),
                    };
                    let dx = (sx - area.x).floor() as isize;
                    let dy = (sy - area.y).floor() as isize;
                    if dx < 0 || dy < 0 || dx >= dw || dy >= dh {
                        continue;
                    }
                    let di = (dy as usize * stride + dx as usize) * 4;
                    if di + 4 <= bytes.len() {
                        bytes[di..di + 4].copy_from_slice(&tmp[si..si + 4]);
                    }
                }
            }
        }
        let t1 = Instant::now();
        let a8 = (alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        sf.present_part_alpha(self.hwnd, ((area.x as i32) + x0, (area.y as i32) + y0), (x0, y0), bw, bh, a8);
        ((t1 - t0).as_secs_f64() * 1e3, t1.elapsed().as_secs_f64() * 1e3)
    }

    fn arrive(&mut self, a: &mut Anim) {
        if a.restore {
            if !a.initial_restore {
                let mut wins: Vec<_> = a.items.iter().rev().map(|i| hwnd_of(i.h)).collect();
                for &(h, pid) in &a.reverse_windows {
                    if !wins.contains(&h) && shell::window_pid(h) == pid && unsafe { IsIconic(h) }.as_bool() {
                        wins.push(h);
                    }
                }
                a.done = Then::Restore(wins[0], wins);
            }
            std::mem::replace(&mut a.done, Then::Nothing).run();
        } else if a.initial_restore {
            // Restore took these snapshots out of the cache. Return them once, not on every click.
            for it in &a.items {
                let snap = Snap { cold:false, img: it.img.clone(), rect: it.win, at: Instant::now() };
                self.persist(hwnd_of(it.h), &snap);
                self.snaps.insert(it.h, snap);
            }
            self.prune();
        }
        a.finished = Some(Instant::now());
    }

    fn reset_overlay(&mut self) {
        self.group=None;
        self.clear_prime();
        self.capture = None;
        self.pending.clear();
        self.minimizes.clear();
        self.retry_gpu_at = None;
        self.stack_batch.clear();
        self.disarm();
        unsafe {
            let _ = KillTimer(self.hwnd,TIMER_DISARM);
            let _ = KillTimer(self.hwnd,TIMER_PENDING);
        }
        if let Some(mut a) = self.anim.take() {
            if a.finished.is_none() {
                std::mem::replace(&mut a.started,Then::Nothing).run();
                self.arrive(&mut a);
            }
        }
        while let Some(job) = self.restores.pop_front() {
            let wins = job.live();
            if let Some(&front) = wins.first() { restore_async(front,wins); }
        }
        self.hide_overlay();
        unsafe { let _ = KillTimer(self.hwnd,TIMER_COOL); }
        self.gpu = None;
        self.gpu_tried = false;
        crate::gfx::release_idle_device();
    }

    fn hide_cover(&self) {
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() { return; }
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            // SW_HIDE retains the layered window's backing bitmap. Replace it
            // only after the compositor has taken over or the gesture ended.
            if let Some(mut blank) = Surface::new(1,1) {
                blank.bytes().fill(0);
                blank.present_alpha(self.hwnd,0,0,0);
            }
        }
    }

    fn hide_overlay(&mut self) {
        self.last_overlay = Instant::now();
        self.hide_cover();
        unsafe {
            if let Some(g) = self.gpu.as_mut() {
                let _ = ShowWindow(g.hwnd, SW_HIDE);
                g.release_texture();
                g.release_buffers();
                SetTimer(self.hwnd,TIMER_COOL,1650,None);
            }
        }
        self.gpu_area = None; // set_area rebuilds the buffers for the next animation
        self.surface = None;
    }

    // Arm before the expensive grab. Even a release during capture queues cleanup.
    fn clear_prime(&mut self) {
        if self.prime.take().is_some_and(|p|p.staged) && !unsafe{IsWindowVisible(self.hwnd)}.as_bool() {
            if let Some(mut blank)=Surface::new(1,1) {
                blank.bytes().fill(0);
                blank.present_alpha(self.hwnd,0,0,0);
            }
        }
        unsafe {let _=KillTimer(self.hwnd,TIMER_PRIME);}
    }

    fn prime_caption(&mut self,x:i32,y:i32) {
        if self.paused || self.busy() || self.armed.is_some() || self.prime.is_some() ||
            crate::desktop_slide::active() {return;}
        unsafe {
            let h=GetForegroundWindow();
            if h.0.is_null() || h!=GetAncestor(WindowFromPoint(windows::Win32::Foundation::POINT{x,y}),GA_ROOT) {return;}
            let pid=shell::window_pid(h);
            if pid==0 || pid==std::process::id() || IsIconic(h).as_bool() {return;}
            let Some(r)=window_rect(h) else{return};
            if (r.right-r.left) as i64*(r.bottom-r.top) as i64>9_000_000 {return;}
            if SetTimer(self.hwnd,TIMER_PRIME,700,None)==0 {return;}
            let pixels=Arc::new(Mutex::new(None));
            let out=Arc::downgrade(&pixels);
            let button=Arc::new(Mutex::new(None));
            let verified=button.clone();
            let overlay=self.hwnd.0 as isize;
            let key=h.0 as isize;
            let at=Instant::now();
            if std::thread::Builder::new().name("caption-frame".into()).spawn(move || {
                if GetForegroundWindow()!=hwnd_of(key) || out.strong_count()==0 {return;}
                let target=hwnd_of(key);
                let mut outer=RECT::default();
                if GetWindowRect(target,&mut outer).is_err(){return;}
                let scale=windows::Win32::UI::HiDpi::GetDpiForWindow(target).max(96) as i32;
                let region=caption_interior(outer,scale,|x,y|minimize_hit(target,x,y));
                *verified.lock().unwrap()=region;
                if out.strong_count()==0 || GetForegroundWindow()!=target {return;}
                let img=grab(r,SNAP_W);
                if region.is_none() && GetWindowLongPtrW(target,GWL_STYLE)&WS_MAXIMIZEBOX.0 as isize!=0 {
                    if let Some(area)=img.as_ref().and_then(|im|visual_caption(im,r,scale)) {
                        *verified.lock().unwrap()=Some(area);
                    }
                }
                if GetForegroundWindow()==hwnd_of(key) && !IsIconic(hwnd_of(key)).as_bool() {
                    if let Some(slot)=out.upgrade(){
                        *slot.lock().unwrap()=img;
                        let _=PostMessageW(hwnd_of(overlay),WM_CAPTION_READY,WPARAM(0),LPARAM(0));
                    }
                }
            }).is_err(){self.clear_prime();return;}
            self.prime=Some(CaptionFrame{hwnd:h,pid,bounds:r,at,pixels,button,staged:false});
        }
    }

    fn stage_caption(&mut self) {
        let Some(p)=&self.prime else{return};
        if p.staged || self.busy() || self.armed.is_some() || p.at.elapsed().as_millis()>600 ||
            unsafe{IsWindowVisible(self.hwnd).as_bool() || GetForegroundWindow()!=p.hwnd} {return;}
        let r=p.bounds;
        let slot=p.pixels.clone();
        let Ok(image)=slot.try_lock() else{return};
        let Some(img)=image.as_ref() else{return};
        let staged=self.upload_cover(img,R{x:r.left as f64,y:r.top as f64,
            w:(r.right-r.left) as f64,h:(r.bottom-r.top) as f64});
        if let Some(p)=&mut self.prime {p.staged=staged;}
    }

    fn prime_valid(&self,h:HWND,r:RECT)->bool {
        self.prime.as_ref().is_some_and(|p|p.hwnd==h && p.bounds==r && p.at.elapsed().as_millis()<700 &&
            unsafe {GetForegroundWindow()}==h && p.pid==shell::window_pid(h))
    }

    fn primed_pixels(&mut self,h:HWND,r:RECT)->Option<(Pixmap,bool)> {
        if !self.prime_valid(h,r) {self.clear_prime();return None;}
        let p=self.prime.take()?;
        unsafe {let _=KillTimer(self.hwnd,TIMER_PRIME);}
        let image=p.pixels.try_lock().ok()?.take()?;
        if p.staged {unsafe{let _=ShowWindow(self.hwnd,SW_SHOWNOACTIVATE);}}
        Some((image,p.staged))
    }

    fn maybe_arm(&mut self, x: i32, y: i32) {
        if self.anim.is_some() || self.armed.is_some() || self.paused {
            return;
        }
        unsafe {
            let pt = windows::Win32::Foundation::POINT { x, y };
            let h = GetAncestor(WindowFromPoint(pt), GA_ROOT);
            if h.0.is_null() || shell::window_pid(h) == std::process::id() {
                return;
            }
            let verified=self.prime.as_ref().is_some_and(|p|p.hwnd==h &&
                p.button.try_lock().ok().and_then(|b|*b).is_some_and(|b|
                    (b.left..b.right).contains(&x) && (b.top..b.bottom).contains(&y)) &&
                window_rect(h).is_some_and(|r|self.prime_valid(h,r)));
            if !verified && !minimize_hit(h,x,y) {return;}
            ARM_X.store(x, Ordering::Relaxed);
            ARM_Y.store(y, Ordering::Relaxed);
            ARMED_FOR.store(h.0 as isize, Ordering::Release);
            let key = h.0 as isize;
            if SetTimer(self.hwnd,TIMER_DISARM,450,None) != 0 {
                let mut shown = false;
                if let Some(r) = window_rect(h) {
                    let frame=self.primed_pixels(h,r)
                        .or_else(||screen_frame(r,SNAP_W,Some((h,self.hwnd))));
                    if let Some((img,visible))=frame {
                        let rect=R{x:r.left as f64,y:r.top as f64,
                            w:(r.right-r.left) as f64,h:(r.bottom-r.top) as f64};
                        shown=visible || self.cover(&img,rect);
                        self.store(key,img,rect);
                    }
                }
                if let Some(s) = self.snaps.get(&key) {
                    if shown || (!is_contour(&s.img) && self.cover(&s.img,s.rect)) {
                        self.armed = Some((key,s.img.clone(),s.rect));
                        self.disarm_at = Some(Instant::now()+Duration::from_millis(450));
                        return;
                    }
                }
                if shown { self.hide_overlay(); }
                let _ = KillTimer(self.hwnd,TIMER_DISARM);
            }
            ARMED_FOR.store(0, Ordering::Relaxed);
        }
    }

    fn disarm(&mut self) {
        ARMED_FOR.store(0, Ordering::Relaxed);
        self.disarm_at = None;
        if self.armed.take().is_some() && self.anim.is_none() {
            self.hide_overlay();
        }
    }

    /// One window; both rects in screen pixels. False if the overlay is busy.
    fn play(&mut self, key: isize, img: Arc<Pixmap>, win: R, icon: R, restore: bool, started: Then, done: Then, pour: Pour) -> bool {
        self.play_set(vec![Item { h: key, img, win }], icon, restore, started, done, pour)
    }

    /// Several windows, back to front. Minimizing, the front one leaves first; restoring, it arrives last, so
    /// it ends up on top.
    fn play_set(&mut self, items: Vec<Item>, icon: R, restore: bool, started: Then, done: Then, pour: Pour) -> bool {
        if items.is_empty() {
            return false;
        }
        if self.anim.as_ref().is_some_and(|a| a.finished.is_some()) {
            // the last one is only dissolving into its window: cut that short rather than skip this one
            self.anim = None;
            self.hide_overlay();
        }
        if self.anim.is_some() {
            return false;
        }
        if self.prime.is_some(){self.clear_prime();}
        let n = items.len();
        if self.retry_gpu_at.is_some_and(|at|Instant::now()>=at) {
            self.retry_gpu_at = None;
            self.gpu_tried = false;
        }
        let front = items.last().unwrap();
        let prepared = !restore && n == 1 && self.armed.as_ref().is_some_and(|a| a.0 == front.h && Arc::ptr_eq(&a.1, &front.img));
        if !prepared {
            self.disarm();
        } else {
            self.armed = None;
            ARMED_FOR.store(0, Ordering::Relaxed);
        }
        // A keyboard or custom-caption minimize can arrive without a button down.
        // A warm device can still have a hidden, resized or released swap chain.
        // Publish the opaque first frame before allocating or submitting anything.
        if !prepared && !restore && matches!(started, Then::Nothing) && !is_contour(&front.img) {
            self.cover(&front.img, front.win);
        }
        // Size MSAA and both swap buffers for the actual mesh, not a 300% shadow
        // around the entire monitor and the Dock icon. Maximized windows are flat.
        let looks:Vec<_>=items.iter().map(|it|look_of(it.win)).collect();
        let area = items.iter().zip(&looks).fold(icon, |a, (it,k)| {
            frame_bounds(a, it.win, k.margin as f64)
        });
        let setup=Instant::now();
        self.ensure_surface(area);
        let setup_ms=setup.elapsed().as_secs_f64()*1000.;
        let p0 = if restore { 1.0 } else { 0.0 };
        let (raster,submit)=self.draw_set(&items,&looks,p0,icon,1.,pour);
        let upload=self.gpu.as_ref().map_or(0.,|g|g.upload_ms);
        if diagnostics(){log(&format!("setup {setup_ms:.2}ms first raster {raster:.2} submit {submit:.2}"));}
        unsafe {
            let _ = ShowWindow(self.overlay(), SW_SHOWNOACTIVATE);
        }
        self.anim = Some(Anim {
            head: Playhead::new(), initial_restore: restore,
            reverse_windows: match &started {
                Then::Minimize(wins) => wins.iter().copied()
                    .filter(|&h| !unsafe { IsIconic(h) }.as_bool())
                    .map(|h| (h, shell::window_pid(h))).collect(),
                _ => Vec::new(),
            },
            items, looks, icon, pour, restore, duration: if restore { self.secs.1 } else { self.secs.0 }, frame: if prepared { 1 } else { 0 },
            start: Instant::now(), vsync: None, started, done, finished: None, shown: None, stats: Stats{upload,..Default::default()},
        });
        true
    }

    fn finish_dissolve(&mut self, target: Option<isize>) {
        let Some(a) = self.anim.take() else { return };
        // Only the front image is needed for an immediate second click.
        // Drop the others without resampling a whole group on the frame thread.
        if let Some(it) = a.items.into_iter().rev().find(|it| target.is_none_or(|k| k == it.h)) {
            self.snaps.insert(it.h, Snap { cold:false, img: it.img, rect: it.win, at: Instant::now() });
        }
        self.hide_overlay();
        self.prune();
    }

    pub fn reverse_click(&mut self, wins: &[HWND]) -> bool {
        if self.group.as_ref().is_some_and(|g|wins.contains(&g.front)) {
            self.group=None;
            return true;
        }
        if let Some(n) = self.minimizes.iter().position(|j| j.dock && wins.contains(&j.h)) {
            self.minimizes.remove(n);
            return true;
        }
        // A second toggle while waiting cancels that request, not the active window.
        if let Some(n) = self.restores.iter().position(|j| j.wins.iter().any(|(h,_)| wins.contains(h))) {
            self.restores.remove(n);
            return true;
        }
        let Some(a) = self.anim.as_mut() else { return false };
        if !a.items.iter().any(|it| wins.contains(&hwnd_of(it.h))) { return false; }
        if a.finished.is_some() {
            // A click during the dissolve belongs to the newly visible window.
            // Keep its image for the next minimize, even before foreground capture.
            if a.restore {
                if a.items.iter().any(|it| unsafe { IsIconic(hwnd_of(it.h)) }.as_bool()) {
                    return true;
                }
                self.finish_dissolve(None);
            }
            return false;
        }
        a.head.backwards = !a.head.backwards;
        a.restore = !a.restore;
        // The real windows stay minimized until a restore reaches its endpoint.
        // If a click cancels a minimize before it even starts, leave the real windows alone.
        if a.frame < 3 && a.restore && matches!(a.started, Then::Minimize(_)) {
            self.anim = None;
            self.stack_batch.clear();
            self.hide_overlay();
        }
        true
    }

    fn defer_minimize(&mut self, h: HWND, icon: R, pour: Pour, dock: bool) -> bool {
        let pid = shell::window_pid(h);
        if pid == 0 || self.paused { return false; }
        if let Some(j) = self.minimizes.iter_mut().find(|j| j.h == h && j.pid == pid) {
            j.dock &= dock;
            return true;
        }
        if self.minimizes.len() >= 4 { return false; }
        self.minimizes.push_back(WaitingMinimize { h, pid, icon, pour, dock, at: Instant::now(),group:Vec::new() });
        true
    }

    /// Called once per display frame while busy. Frame 1: our first frame is on screen; frame 3: it has been
    /// composed, so the real window may now vanish under it and the motion starts.
    pub fn frame(&mut self) {
        if let Some(mut group)=self.group.take() {
            loop {
                match group.rx.try_recv() {
                    Ok(Some(img))=>group.images.push(img),
                    Ok(None)=>continue,
                    Err(std::sync::mpsc::TryRecvError::Empty) if group.started.elapsed()<Duration::from_millis(24)=>{
                        self.group=Some(group);
                        return;
                    }
                    Err(_)=>break,
                }
            }
            if !self.paused && self.anim.is_none() && group.pid!=0 && shell::window_pid(group.front)==group.pid
                && unsafe{GetForegroundWindow()}==group.front {
                let open:Vec<_>=group.windows.into_iter().filter_map(|(w,pid)|{
                    (pid!=0 && shell::window_pid(w)==pid && unsafe{IsWindowVisible(w).as_bool() && !IsIconic(w).as_bool()}).then_some(w)
                }).collect();
                if open.contains(&group.front) {
                    // A moved or resized foreground window needs its current geometry.
                    if self.snaps.get(&(group.front.0 as isize)).is_some_and(|s|
                        window_rect(group.front).is_some_and(|r|(r.left,r.top,r.right-r.left,r.bottom-r.top)!=
                            (s.rect.x as i32,s.rect.y as i32,s.rect.w as i32,s.rect.h as i32))) {
                        self.capture(group.front,true);
                    }
                    group.images.retain(|(id,_,r)|window_rect(hwnd_of(*id)).is_some_and(|b|
                        (b.left,b.top,b.right-b.left,b.bottom-b.top)==(r.x as i32,r.y as i32,r.w as i32,r.h as i32)));
                    self.finish_group(group.front,open,group.icon,group.pour,group.started,group.images);
                }
            }
        }
        if !self.restores.is_empty() && self.anim.as_ref().is_none_or(|a| !a.restore && a.finished.is_some()) {
            while let Some(job) = self.restores.pop_front() {
                let (icon,pour) = (job.icon,job.pour);
                let wins = job.live();
                if let Some(&front) = wins.first() {
                    log("starting queued restore");
                    self.restore(front,wins,icon,pour);
                    break;
                }
            }
        }
        if !self.minimizes.is_empty() && self.anim.as_ref().is_none_or(|a| a.finished.is_some()) {
            while let Some(job) = self.minimizes.pop_front() {
                let h = job.h;
                if shell::window_pid(h) != job.pid { continue; }
                let iconic = unsafe { IsIconic(h) }.as_bool();
                if job.dock {
                    if iconic || unsafe { GetForegroundWindow() } != h { continue; }
                    let mut wins=vec![h];
                    for (other,pid) in job.group{
                        if pid!=0 && shell::window_pid(other)==pid && unsafe{IsWindowVisible(other).as_bool() && !IsIconic(other).as_bool()}{
                            wins.push(other);
                        }
                    }
                    self.minimize_from_dock(h,wins,job.icon,job.pour);
                } else {
                    if !iconic { continue; }
                    // A 500 ms animation can span more than 850 ms of wall time
                    // when compositor stalls are clipped by the playhead.
                    if job.at.elapsed() > Duration::from_secs_f64((self.secs.0.max(self.secs.1) * 4. + 0.5).clamp(2.5, 5.)) {
                        log("expired stale minimize after prolonged stall");
                        continue;
                    }
                    let key = h.0 as isize;
                    if !self.snaps.contains_key(&key) && self.capture.as_ref().is_some_and(|c| c.0 == key) {
                        if let Some((img, rect)) = self.take_ready(key, job.pid) {
                            self.store(key, img, rect);
                        } else if job.at.elapsed() < Duration::from_millis(90) {
                            self.minimizes.push_front(job);
                            break;
                        } else {
                            self.capture = None; // ignore any late completion for this request
                        }
                    }
                    self.on_minimize_start(h, job.icon, job.pour);
                }
                break;
            }
        }
        let Some(mut a) = self.anim.take() else { return };
        if let Some(f) = a.finished {
            if !a.restore {
                self.hide_overlay(); // already inside the icon
                return;
            }
            // wait (without blocking) until the window is out of the dock, let it paint, then dissolve
            if a.shown.is_none() {
                let out = a.items.iter().all(|it| it.h == 0 || unsafe { !IsIconic(hwnd_of(it.h)).as_bool() });
                if (out || f.elapsed().as_secs_f64()>RESTORE_WAIT_MAX) && diagnostics(){
                    log(&format!("restore visible={} after {:.2}ms",out,f.elapsed().as_secs_f64()*1000.));
                }
                if out || f.elapsed().as_secs_f64() > RESTORE_WAIT_MAX {
                    a.shown = Some(Instant::now());
                }
            }
            let fade = a.shown.map_or(-1.0, |s| s.elapsed().as_secs_f64() - RESTORE_PAINT);
            if fade >= RESTORE_FADE {
                self.anim = Some(a);
                self.finish_dissolve(None);
                return;
            }
            if fade > 0.0 {
                self.draw_set(&a.items,&a.looks,0.,a.icon,1.-smooth(fade/RESTORE_FADE),a.pour);
            }
            self.anim = Some(a);
            return;
        }
        a.frame += 1;
        if a.frame == 3 {
            // At least one compositor tick has passed since the GPU frame was shown.
            if self.gpu.is_some() { self.hide_cover(); }
            LOOP.with(|c| c.set((0.0, 0.0, 0)));
            std::mem::replace(&mut a.started, Then::Nothing).run();
            a.start = Instant::now();
            a.vsync = next_vblank().map(|(v, _)| (v, v));
        }
        let elapsed = match (a.frame >= 3, a.vsync) {
            (false, _) => 0.0,
            (true, Some((first, last))) => match next_vblank() {
                Some((v, per)) => {
                    // never repeat or reverse a refresh step, even if DWM's clock hiccups
                    let v = if a.frame > 3 && v < last + per * 0.5 { last + per } else { v };
                    a.vsync = Some((first, v));
                    v - first
                }
                None => {
                    a.vsync = None;
                    a.start.elapsed().as_secs_f64()
                }
            },
            (true, None) => a.start.elapsed().as_secs_f64(),
        };
        let cpu_start=diagnostics().then(Instant::now);
        let (arrived,p)=group_progress(&mut a.head,elapsed,a.duration,a.initial_restore);
        let (rt,pt)=self.draw_set(&a.items,&a.looks,p,a.icon,1.,a.pour);
        if a.frame > 3 && diagnostics() {
            let st = &mut a.stats;
            let now = Instant::now();
            st.cpu_ms+=cpu_start.map_or(0.,|t|now.duration_since(t).as_secs_f64()*1000.);
            if let Some(g)=self.gpu.as_ref(){st.present_wait+=g.present_ms;st.upload+=g.upload_ms;}
            if let Some(l) = st.last {
                let g = (now - l).as_secs_f64() * 1e3;
                if st.gaps.len()<2048 {st.gaps.push(g);}
                st.frames += 1;
                st.gap_sum += g;
                st.gap_max = st.gap_max.max(g);
            }
            st.last = Some(now);
            st.raster += rt;
            st.present += pt;
        }
        if arrived {
            self.arrive(&mut a);
            let st = &mut a.stats;
            if st.frames > 0 {
                st.gaps.sort_unstable_by(f64::total_cmp);
                let pct=|p:usize|st.gaps[(st.gaps.len()*p).div_ceil(100)-1];
                let budget=next_vblank().map_or(0.,|(_,p)|p*1000.);
                log(&format!("p50/p95/p99 {:.2}/{:.2}/{:.2} ms, budget {budget:.2} ms, over {}/{}",pct(50),pct(95),pct(99),st.gaps.iter().filter(|&&v|v>budget).count(),st.gaps.len()));
                let n = st.frames as f64;
                let avg = st.gap_sum / n;
                log(&format!("frame wall {:.3}ms Present call {:.3}ms upload calls total {:.3}ms",st.cpu_ms/(n+1.),st.present_wait/(n+1.),st.upload));
                log(&format!(
                    "{} {}x {:.0}x{:.0}: {} frames, interval avg {avg:.1} ms max {:.1} ms, raster {:.2} ms, present {:.2} ms, dock {:.2} ms, flush {:.2} ms, on battery {}",
                    if a.restore { "restore" } else { "minimize" }, a.items.len(), a.items.last().map_or(0.0, |i| i.win.w), a.items.last().map_or(0.0, |i| i.win.h), st.frames, st.gap_max,
                    st.raster / (n + 1.0), st.present / (n + 1.0), LOOP.with(|c| { let (d, _, k) = c.get(); d / k.max(1) as f64 }), LOOP.with(|c| { let (_, f, k) = c.get(); f / k.max(1) as f64 }), on_battery()
                ));
            }
        }
        self.anim = Some(a);
    }

    /// A window started minimizing (title bar, keyboard, anything): fly its snapshot into the dock.
    pub fn on_minimize_start(&mut self, h: HWND, icon: R, pour: Pour) {
        ARMED_FOR.store(0, Ordering::Relaxed);
        let key = h.0 as isize;
        let in_batch = match self.stack_batch.iter().position(|&k| k == key) {
            Some(i) => {
                self.stack_batch.swap_remove(i);
                true
            }
            None => false,
        };
        // A failed capture has no Item but still receives MINIMIZESTART.
        if in_batch && self.anim.as_ref().is_some_and(|a| !a.initial_restore) {return;}
        if self.anim.as_ref().is_some_and(|a| a.items.iter().any(|it| it.h == key)) {
            if !self.anim.as_ref().is_some_and(|a| a.restore && a.finished.is_some()) {
                return; // already flying
            }
            self.finish_dissolve(Some(key));
        }
        if self.anim.as_ref().is_some_and(|a| a.finished.is_none()) {
            if !self.defer_minimize(h, icon, pour, false) { log("minimize queue unavailable"); }
            return;
        }
        if !self.snaps.contains_key(&key) {
            if let Some((img,rect))=self.take_ready(key,shell::window_pid(h)) {
                self.store(key,img,rect);
            }
        }
        if !self.snaps.contains_key(&key) {
            if self.capture.as_ref().is_some_and(|c| c.0 == key)
                && self.capture_pid == shell::window_pid(h)
                && self.defer_minimize(h, icon, pour, false) {
                return;
            }
            if !self.paused {
                if let Some(s) = window_contour(h) {
                    log("minimize using window contour");
                    self.snaps.insert(key,s);
                    self.prune();
                }
            }
        }
        let Some(s) = self.snaps.get_mut(&key) else {
            log(&format!("minimize without snapshot: {}", describe(h)));
            self.disarm();
            return;
        };
        s.at = Instant::now();
        let (img, rect) = (s.img.clone(), s.rect);
        if !in_batch {
            self.stack_seq += 1;
            self.stack.insert(key, self.stack_seq);
        }
        if !self.play(key, img, rect, icon, false, Then::Nothing, Then::Nothing, pour) {
            self.disarm();
        }
        // Snapshot persistence can contend with the encoder. Submit the visual first.
        if let Some(s)=self.snaps.get(&key) {self.persist(h,s);}
    }

    /// Minimize started by the dock: put the fresh snapshot on screen first, then minimize under it.
    /// Every open window of the app gets its own genie: the front one from the screen, the others (covered,
    /// at least in part) read from DWM with PrintWindow. A window that cannot be read just minimizes.
    pub fn minimize_from_dock(&mut self, h: HWND, wins: Vec<HWND>, icon: R, pour: Pour) {
        if self.anim.as_ref().is_some_and(|a| a.finished.is_some()) {
            self.finish_dissolve(Some(h.0 as isize));
        }
        if self.anim.is_some() && self.defer_minimize(h,icon,pour,true) {
            if let Some(job)=self.minimizes.iter_mut().find(|j|j.h==h && j.dock){
                job.group=wins.iter().copied().filter(|w|*w!=h).map(|w|(w,shell::window_pid(w))).collect();
            }
            return;
        }
        self.group=None;
        let capture=Instant::now();
        self.capture(h, true);
        let open: Vec<HWND> = wins.iter().copied().filter(|&w| unsafe { IsWindowVisible(w).as_bool() && !IsIconic(w).as_bool() }).collect();
        let others: Vec<isize> = open.iter().filter(|&&w| w != h).map(|w| w.0 as isize).collect();
        if !self.paused {
            let missing:Vec<_>=others.iter().copied().filter(|k|{
                !self.snaps.get(k).is_some_and(|s|!s.cold && !is_contour(&s.img) && s.at.elapsed()<Duration::from_millis(120)
                    && window_rect(hwnd_of(*k)).is_some_and(|r|(r.left,r.top,r.right-r.left,r.bottom-r.top)==(s.rect.x as i32,s.rect.y as i32,s.rect.w as i32,s.rect.h as i32)))
            }).collect();
            if !missing.is_empty() && open.contains(&h) && unsafe{GetForegroundWindow()}==h {
                self.group=Some(PendingGroup {
                    front:h,pid:shell::window_pid(h),windows:open.iter().map(|&w|(w,shell::window_pid(w))).collect(),
                    icon,pour,started:Instant::now(),rx:start_grabs(&missing),images:Vec::new()
                });
                return;
            }
        }
        self.finish_group(h,open,icon,pour,capture,Vec::new());
    }

    fn finish_group(&mut self,h:HWND,open:Vec<HWND>,icon:R,pour:Pour,capture:Instant,images:Vec<GrabResult>){
        let others=open.iter().filter(|&&w|w!=h).map(|w|w.0 as isize);
        let mut got: HashMap<isize, (Arc<Pixmap>, R)> = images.into_iter().map(|(k,img,r)|(k,(Arc::new(img),r))).collect();
        if let Some(s) = self.snaps.get(&(h.0 as isize)) {
            got.insert(h.0 as isize, (s.img.clone(), s.rect));
        }
        // a window DWM could not give back (covered Chrome draws nothing): the snapshot from when it was last
        // in front, if it has not moved since
        for k in others {
            if got.contains_key(&k) {
                continue;
            }
            let Some(s) = self.snaps.get(&k) else { continue };
            let same = window_rect(hwnd_of(k)).is_some_and(|r| {
                (r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64) == (s.rect.x, s.rect.y, s.rect.w, s.rect.h)
            });
            if same {
                got.insert(k, (s.img.clone(), s.rect));
            }
        }
        if diagnostics(){log(&format!("batch capture {:.2}ms",capture.elapsed().as_secs_f64()*1000.));}
        // back to front, the window in front last
        let stacking=front_first(&open);
        let mut order=stacking.clone();
        order.retain(|&w| w != h);
        order.reverse();
        order.push(h);
        let mut items = Vec::new();
        for w in order {
            let k = w.0 as isize;
            if let Some((img, rect)) = got.remove(&k) {
                let snap = Snap { cold:false, img: img.clone(), rect, at: Instant::now() };
                self.persist(w, &snap); // the restore reads it back if memory has let it go
                self.snaps.insert(k, snap);
                items.push(Item { h: k, img, win: rect });
            }
        }
        self.stack_batch.clear();
        for w in stacking.into_iter().rev() {
            self.stack_seq += 1;
            self.stack.insert(w.0 as isize, self.stack_seq);
            self.stack_batch.push(w.0 as isize);
        }
        self.prune();
        if !self.play_set(items, icon, false, Then::Minimize(open.clone()), Then::Nothing, pour) {
            minimize_all(&open);
        }else if diagnostics(){log(&format!("minimize admitted to first show {:.2}ms",capture.elapsed().as_secs_f64()*1000.));}
    }

    /// Plays the window coming out of the dock, then restores it. Restores at once if there is no snapshot.
    /// Every minimized window of the app comes out with its own genie, the front one last (on top).
    pub fn restore(&mut self, front: HWND, minimized: Vec<HWND>, icon: R, pour: Pour) {
        self.group=None;
        if let Some(a) = self.anim.as_ref().filter(|a| a.finished.is_none()) {
            let requested = if minimized.is_empty() { std::slice::from_ref(&front) } else { &minimized };
            if requested.iter().all(|h|a.items.iter().any(|it|it.h==h.0 as isize)) && requested.len()==a.items.len() {
                if !a.restore { self.reverse_click(requested); }
                return;
            }
            self.restores.retain(|job|job.wins.iter().any(|&(win,pid)|shell::window_pid(win)==pid));
            let wins: Vec<_> = requested.iter().copied()
                .filter(|h| !self.restores.iter().any(|j| j.wins.iter().any(|entry| entry.0==*h)))
                .map(|h| (h,shell::window_pid(h))).filter(|v| v.1!=0).collect();
            if !wins.is_empty() {
                self.restores.push_back(WaitingRestore { wins,icon,pour });
                log("queued restore behind active animation");
            }
            return;
        }
        self.minimizes.retain(|j| j.h != front && !minimized.contains(&j.h));
        // back to front as they went into the dock (unknown ones at the back); the front one returns last and
        // gets the focus. restore_all brings them back in this same order, each on top of the one before.
        let admitted=Instant::now();
        let mut order=Vec::with_capacity(minimized.len());
        for h in minimized {if !order.contains(&h){order.push(h);}}
        if order.is_empty() {
            order.push(front);
        }
        order.sort_by_key(|w| self.stack.get(&(w.0 as isize)).copied().unwrap_or(0));
        for w in &order {
            self.stack.remove(&(w.0 as isize));
        }
        self.stack_batch.clear();
        let front = *order.last().unwrap();
        let then = Then::Restore(front, order.iter().rev().copied().collect());
        let mut items = Vec::new();
        for w in order {
            let key = w.0 as isize;
            let snap = match self.snaps.remove(&key) {
                Some(s) if is_contour(&s.img) => None,
                Some(s) if s.cold =>
                    self.load_persisted(w).or(Some(s)),
                Some(s) => Some(s),
                None => self.load_persisted(w),
            };
            forget(key);
            match snap {
                Some(s) => items.push(Item { h: key, img: s.img, win: s.rect }),
                None => log(&format!("restore without snapshot: {}", describe(w))),
            }
        }
        if items.is_empty() && !self.paused {
            if let Some(s) = window_contour(front) {
                items.push(Item { h:front.0 as isize, img:s.img, win:s.rect });
            }
        }
        if items.is_empty() {
            then.run();
            return;
        }
        if !self.play_set(items, icon, true, Then::Nothing, then.clone(), pour) {
            log("restore could not start after admission");
            then.run();
        }else if diagnostics(){log(&format!("restore admitted to first show {:.2}ms",admitted.elapsed().as_secs_f64()*1000.));}
    }

    pub fn on_foreground_or_moved(&mut self, h: HWND) {
        let fg=unsafe{GetForegroundWindow()};
        if self.prime.as_ref().is_some_and(|p|p.hwnd!=fg) {self.clear_prime();}
        caption_zone(fg);
        if self.paused || h.0.is_null() || crate::is_desktop(h) { return; }
        // A restore doesn't move the window. Reuse its existing snapshot until
        // the regular refresh, but do capture new clients once motion settles.
        // Explorer may foreground several clients before returning to the
        // original one. Their existing previews stay valid during this switch.
        if crate::desktop_slide::active() && crate::desktop_slide::participant(h) {return;}
        // let the window finish painting after it comes to front or stops moving
        self.pending.retain(|p| p.1 != h.0 as isize);
        self.pending.push((Instant::now() + Duration::from_millis(100), h.0 as isize));
        unsafe {
            SetTimer(self.hwnd, TIMER_PENDING, 100, None);
        }
    }

    pub fn handle(&mut self, e: GenieEv) {
        match e {
            GenieEv::Timer(TIMER_CAPTURE) => {
                if self.paused { return; }
                // A lost completion message must not block all future captures.
                if self.capture.is_some() && self.capture_at.elapsed().as_secs() >= 6 {
                    self.capture = None;
                }
                use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
                let mut input = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, ..Default::default() };
                let h = unsafe { GetForegroundWindow() };
                let idle = unsafe {
                    GetLastInputInfo(&mut input).as_bool()
                        && windows::Win32::System::SystemInformation::GetTickCount().wrapping_sub(input.dwTime) > 8_000
                };
                if !idle { self.heap_cooled = false; }
                if !self.busy() && self.armed.is_none() && self.last_overlay.elapsed() > Duration::from_secs(if idle { 4 } else { 12 }) {
                    if self.gpu.take().is_some() {
                        self.gpu_tried = false;
                        self.gpu_area = None;
                        crate::gfx::release_idle_device();
                    }
                    // Keep the current foreground and recent full-resolution frames. Cold
                    // minimized frames retain a smaller in-memory copy even on disk failure.
                    self.snaps.retain(|&k,s| {
                        let win=hwnd_of(k);
                        unsafe { IsWindow(win).as_bool() && (win==h || IsIconic(win).as_bool() ||
                            s.at.elapsed()<Duration::from_secs(if idle { 4 } else { 10 })) }
                    });
                    // Only reduce a frame whose exact full-size PNG was published.
                    // Retain a fallback for external deletion or read failure.
                    for (&key,snap) in self.snaps.iter_mut() {
                        if hwnd_of(key)==h || snap.cold || snap.at.elapsed().as_secs() < (if idle { 8 } else { 18 }) ||
                            snap.img.data().len()<640*1024 || Arc::strong_count(&snap.img)!=1 {continue;}
                        let Ok(mut writes)=WRITES.try_lock() else {break};
                        if !writes.durable(key,&snap.img){continue;}
                        writes.published.remove(&key);
                        drop(writes);
                        if let Some(img)=cold_frame(&snap.img) {
                            snap.img=Arc::new(img);
                            snap.cold=true;
                        }
                        break;
                    }
                    // Reclaim unused heap spans once after interaction, after
                    // the Dock and animation scratch buffers have gone away.
                    // Never evict live pages or set a working set limit.
                    if idle && !self.heap_cooled && self.capture.is_none()
                        && self.heap_pass.is_none_or(|t| t.elapsed().as_secs() >= 30)
                    {
                        self.heap_cooled = true;
                        self.heap_pass = Some(Instant::now());
                        crate::dock::release_unused_icons();
                        crate::gfx::release_idle_caches();
                        // Let COM retire servers reporting no live objects. Preserve its
                        // delay for multi-threaded servers and never unload DLLs by hand.
                        unsafe { windows::Win32::System::Com::CoFreeUnusedLibrariesEx(30_000,0); }
                        let _ = release_free_heap();
                    }
                }
                // Keep a slow refresh for video. Foreground, move and minimize
                // requests still take fresh captures independently of this timer.
                // A periodic full-window PrintWindow scratch bitmap can otherwise
                // coincide with every Nth desktop reversal. Keep all direct grabs.
                if !crate::desktop_slide::recent() && (!idle || self.snaps.get(&(h.0 as isize)).is_none_or(|s| s.at.elapsed() >= Duration::from_secs(60))) {
                    self.capture(h, false);
                }
            }
            GenieEv::Timer(TIMER_PENDING) => {
                let now = Instant::now();
                let fg = unsafe { GetForegroundWindow() }.0 as isize;
                let due: Vec<isize> = self.pending.iter().filter(|p| p.0 <= now).map(|p| p.1).collect();
                self.pending.retain(|p| p.0 > now);
                // The foreground event often lands mid-pour. Keep the capture
                // request alive until a clean frame is possible.
                if due.contains(&fg) && !self.paused && crate::desktop_slide::active() {
                    if !crate::desktop_slide::participant(hwnd_of(fg)) {
                        self.pending.push((now + Duration::from_millis(240), fg));
                    }
                    if self.pending.is_empty() {unsafe{let _=KillTimer(self.hwnd,TIMER_PENDING);}}
                    return;
                }
                if due.contains(&fg) && !self.paused && (self.busy() || self.armed.is_some() || self.capture.is_some()) {
                    if self.capture.is_none() && (self.anim.is_some() || self.armed.is_some())
                        && !self.snaps.contains_key(&fg) {
                        self.capture(hwnd_of(fg), false);
                    }
                    self.pending.push((now + Duration::from_millis(180), fg));
                    return;
                }
                for h in due {
                    if h == fg {
                        self.capture(hwnd_of(h), false);
                    }
                }
                if self.pending.is_empty() {
                    unsafe {
                        let _ = KillTimer(self.hwnd, TIMER_PENDING);
                    }
                }
            }
            GenieEv::Timer(TIMER_DISARM) => {
                // WM_TIMER can already be queued when a later press resets the timer.
                if let Some(left) = self.disarm_at.and_then(|t| t.checked_duration_since(Instant::now())) {
                    if self.armed.is_some() && unsafe { SetTimer(self.hwnd, TIMER_DISARM, left.as_millis() as u32 + 1, None) } != 0 {
                        return;
                    }
                }
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_DISARM);
                }
                // no minimize after the release: take the cover away again
                if self.anim.is_none() {
                    self.disarm();
                }
            }
            GenieEv::Timer(TIMER_COOL) => {
                if self.last_overlay.elapsed() < Duration::from_millis(1600) { return; }
                unsafe { let _ = KillTimer(self.hwnd,TIMER_COOL); }
                if !self.busy() && self.armed.is_none() && self.gpu.take().is_some() {
                    self.gpu_tried = false;
                    self.gpu_area = None;
                    crate::gfx::release_idle_device();
                }
            }
            GenieEv::Timer(TIMER_PRIME)=>self.clear_prime(),
            GenieEv::Near(x,y)=>self.prime_caption(x,y),
            GenieEv::CaptionReady=>self.stage_caption(),
            GenieEv::Timer(_) => {}
            GenieEv::Captured(id) => self.captured(id),
            GenieEv::Down(x, y) => self.maybe_arm(x, y),
            GenieEv::Up(key, near) => {
                if self.armed.as_ref().is_some_and(|a| a.0 == key) {
                    if near {
                        self.disarm_at = Some(Instant::now() + Duration::from_millis(160));
                        unsafe { SetTimer(self.hwnd, TIMER_DISARM, 160, None); }
                    } else {
                        self.disarm();
                    }
                }
            }
            GenieEv::Display => self.reset_overlay(),
        }
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;
    #[test]
    fn tight_overlay_contains_every_mesh_row() {
        let win = R{x:-1820.,y:-34.,w:1442.,h:901.};
        for margin in [0.,34.,51.,68.,102.,136.] {
            for (pour,x,y) in [(Pour::Down,-900.,990.),(Pour::Left,-1920.,200.),(Pour::Right,-52.,300.)] {
                let icon=R{x,y,w:48.,h:48.};
                let area=frame_bounds(icon,win,margin).grow(2.);
                for step in 0..=100 {
                    for (l,r,t) in shape_toward(win.grow(margin),icon,step as f64/100.,pour) {
                        if pour==Pour::Down {
                            assert!(l>=area.x && r<=area.right() && t>=area.y && t<=area.bottom());
                        } else {
                            assert!(l>=area.y && r<=area.bottom() && t>=area.x && t<=area.right());
                        }
                    }
                }
            }
        }
    }

    #[test]
    #[ignore]
    fn hidden_peak_probe() {
        #[link(name="psapi")]
        unsafe extern "system" {
            fn GetProcessMemoryInfo(h: isize, buf: *mut usize, size: u32) -> i32;
        }
        fn sample(stage: &str) {
            let mut m = [0usize; 10]; // x64 PROCESS_MEMORY_COUNTERS_EX
            assert_ne!(unsafe { GetProcessMemoryInfo(-1, m.as_mut_ptr(), 80) },0);
            println!("{stage} WS {:.2} peak {:.2} private {:.2}",m[2] as f64/1048576.,m[1] as f64/1048576.,m[9] as f64/1048576.);
        }
        sample("base");
        let mut pix = Pixmap::new(1920,978).unwrap();
        pix.fill(tiny_skia::Color::WHITE);
        let img = Arc::new(pix);
        let win = R{x:0.,y:0.,w:1920.,h:978.};
        let icon = R{x:1200.,y:1000.,w:50.,h:50.};
        sample("snapshot");
        let mut g = Gpu::new().unwrap();
        sample("device");
        for _ in 0..2 {
            let area=if std::env::var_os("MACDOCK_PROBE_OLD_BOUNDS").is_some() {
                win.union(&icon).grow(MARGIN_MAX)
            } else {
                frame_bounds(icon,win,0.).grow(2.)
            };
            g.set_area(area.x as i32,area.y as i32,area.w as u32+2,area.h as u32+2).unwrap();
            sample("buffers");
            for i in 0..45 {
                g.draw(&img,&shape(win,icon,i as f64/45.),(area.x,area.y),1.).unwrap();
            }
            sample("draw");
            g.release_texture();
            g.release_buffers();
            sample("hidden");
        }
        drop(g);
        drop(img);
        crate::gfx::release_idle_device();
        std::thread::sleep(Duration::from_millis(300));
        sample("idle");
    }

    #[test]
    #[ignore = "isolated test window and compositor"]
    fn minimize_cover_live() {
        unsafe {
            let mut g = Genie::new();
            let h = CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!("Minimize probe"),
                WS_OVERLAPPEDWINDOW, 120, 120, 320, 220, HWND::default(), HMENU::default(),
                GetModuleHandleW(None).unwrap(), None).unwrap();
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            let key = h.0 as isize;
            let mut probe = RECT::default();
            GetWindowRect(h,&mut probe).unwrap();
            let (frame,shown) = screen_frame(probe, SNAP_W, Some((h,g.hwnd))).unwrap();
            assert!(shown && frame.data().chunks_exact(4).all(|p| p[3]==255));
            g.handle(GenieEv::Display);
            assert!(!IsWindowVisible(g.hwnd).as_bool() && g.gpu.is_none());
            let mut off = RECT::default();
            GetWindowRect(g.hwnd,&mut off).unwrap();
            assert_eq!((off.right-off.left,off.bottom-off.top),(1,1));
            let full = print_scaled(h,probe,320).unwrap();
            assert_eq!((full.width(),full.height()),(320,220));
            assert!(full.data().chunks_exact(4).all(|p|p[3]==255));
            let small = print_scaled(h,probe,160).unwrap();
            assert_eq!((small.width(),small.height()),(160,110));
            assert!(small.data().chunks_exact(4).all(|p|p[3]==255));
            let win = R { x: 120., y: 120., w: 320., h: 220. };
            let icon = R { x: 320., y: 540., w: 44., h: 44. };
            g.capture_id=42;
            g.capture_pid=std::process::id();
            g.capture_at=Instant::now();
            g.capture=Some((key,win,Arc::new(Mutex::new(Some(full)))));
            g.handle(GenieEv::Captured(41));
            assert!(g.take_ready(key,0).is_none());
            assert!(g.take_ready(key+1,g.capture_pid).is_none());
            assert!(g.take_ready(key,g.capture_pid).is_some());
            assert!(g.take_ready(key,g.capture_pid).is_none());
            g.defer_gpu_retry();
            assert!(g.retry_gpu_at.is_some());
            g.handle(GenieEv::Display);
            assert!(g.retry_gpu_at.is_none());
            let mut img = Pixmap::new(320, 220).unwrap();
            img.fill(tiny_skia::Color::from_rgba8(78, 138, 202, 255));
            g.store(key, img, win);
            let img = g.snaps[&key].img.clone();
            let flush = || windows::Win32::Graphics::Dwm::DwmFlush().unwrap();
            for event in [GenieEv::Up(key, false), GenieEv::Timer(TIMER_DISARM)] {
                assert!(g.cover(&img, win));
                g.armed = Some((key, img.clone(), win));
                g.handle(event);
                assert!(!IsWindowVisible(g.hwnd).as_bool() && g.armed.is_none());
            }
            g.minimize_from_dock(h, vec![h], icon, Pour::Down);
            g.frame();
            flush();
            assert!(IsWindowVisible(g.overlay()).as_bool() && !IsIconic(h).as_bool());
            assert!(g.reverse_click(&[h]) && !g.busy() && !IsIconic(h).as_bool());
            g.gpu = None;
            g.gpu_tried = false;
            assert!(g.cover(&img, win));
            g.armed = Some((key, img.clone(), win));
            g.handle(GenieEv::Up(key, true));
            g.handle(GenieEv::Timer(TIMER_DISARM));
            assert!(g.armed.is_some());
            let _ = ShowWindow(h, SW_SHOWMINNOACTIVE);
            flush();
            let sample = || {
                let dc = GetDC(HWND::default());
                let p = GetPixel(dc, 245, 210).0;
                ReleaseDC(HWND::default(), dc);
                eprintln!("cover pixel {p:x}");
                assert!((p & 255).abs_diff(202) < 12 && ((p >> 8) & 255).abs_diff(138) < 12);
            };
            sample();
            g.on_minimize_start(h, icon, Pour::Down);
            assert!(g.busy());
            for _ in 0..2 {
                g.frame();
                flush();
                sample();
            }
            assert!(g.gpu.is_none() || !IsWindowVisible(g.hwnd).as_bool());
            // Another title-bar minimize can arrive during the restore fade.
            let a = g.anim.as_mut().unwrap();
            a.restore = true;
            a.finished = Some(Instant::now());
            g.snaps.clear();
            g.on_minimize_start(h, icon, Pour::Down);
            assert!(g.anim.as_ref().is_some_and(|a| !a.restore && a.finished.is_none()));
            assert!(g.snaps.contains_key(&key));
            g.handle(GenieEv::Display);
            g.handle(GenieEv::Display);
            assert!(!g.busy() && g.gpu.is_none() && !g.gpu_tried && g.surface.is_none());
            let _ = DestroyWindow(h);
            let _ = DestroyWindow(g.hwnd);
        }
    }


    #[test]
    #[ignore = "isolated test windows and compositor"]
    fn minimize_underlay_live() {
        // A solid layered tile behind the overlay must appear once and never
        // disappear again as the window starts moving. Do not touch user windows.
        unsafe {
            let mut g=Genie::new();
            let tile=create_overlay();
            let mut back=Surface::new(160,120).unwrap();
            back.pixmap().fill(tiny_skia::Color::from_rgba8(20,220,20,255));
            back.present(tile,180,160);
            let _=ShowWindow(tile,SW_SHOWNOACTIVATE);
            let flush=||windows::Win32::Graphics::Dwm::DwmFlush().unwrap();
            let visible=||{
                let dc=GetDC(HWND::default());
                let rgb=GetPixel(dc,250,198).0;
                ReleaseDC(HWND::default(),dc);
                ((rgb>>8)&255)>185 && (rgb&255)<60
            };
            flush();
            assert!(visible());
            let win=R{x:140.,y:130.,w:260.,h:190.};
            let icon=R{x:330.,y:470.,w:40.,h:40.};
            let mut image=Pixmap::new(260,190).unwrap();
            image.fill(tiny_skia::Color::from_rgba8(60,60,220,255));
            let img=Arc::new(image);
            for pass in 0..2 {
                assert!(g.play(0,img.clone(),win,icon,false,Then::Nothing,Then::Nothing,Pour::Down));
                assert!(IsWindowVisible(g.hwnd).as_bool());
                let mut revealed=false;
                let mut frames=0;
                while g.busy() && frames<300 {
                    g.frame();
                    flush();
                    let now=visible();
                    if frames<3 {assert!(!now,"exposed before motion");}
                    assert!(!revealed || now,"tile flashed on frame {frames}");
                    revealed|=now;
                    frames+=1;
                }
                assert!(revealed && !g.busy());
                eprintln!("underlay pass={pass} frames={frames} gpu={}",g.gpu.is_some());
            }
            g.reset_overlay();
            let _=DestroyWindow(tile);
            let _=DestroyWindow(g.hwnd);
        }
    }

    #[test]
    #[ignore = "isolated test windows and compositor"]
    fn overlapping_minimize_live() {
        unsafe {
            let mut g = Genie::new();
            let h = CreateWindowExW(WS_EX_TOOLWINDOW,w!("STATIC"),w!("Queue probe"),WS_POPUP,
                50,50,300,200,HWND::default(),HMENU::default(),GetModuleHandleW(None).unwrap(),None).unwrap();
            let _ = ShowWindow(h,SW_SHOWMINNOACTIVE);
            let key = h.0 as isize;
            let win = R{x:50.,y:50.,w:300.,h:200.};
            let icon = R{x:250.,y:450.,w:44.,h:44.};
            let img = Pixmap::new(300,200).unwrap();
            g.store(key,img.clone(),win);
            assert!(g.play(0,Arc::new(img.clone()),win,icon,false,Then::Nothing,Then::Nothing,Pour::Down));
            for _ in 0..100 { g.on_minimize_start(h,icon,Pour::Down); }
            assert_eq!(g.minimizes.len(),1);
            g.minimizes.front_mut().unwrap().at -= Duration::from_millis(1250);
            g.anim.as_mut().unwrap().finished=Some(Instant::now());
            g.frame();
            assert!(g.anim.as_ref().is_some_and(|a| !a.restore && a.items[0].h==key));
            g.reset_overlay();
            g.snaps.clear();
            let slot = Arc::new(Mutex::new(None));
            g.capture = Some((key,win,slot.clone()));
            g.capture_pid = std::process::id();
            g.capture_at = Instant::now();
            g.on_minimize_start(h,icon,Pour::Down);
            assert_eq!(g.minimizes.len(),1);
            *slot.lock().unwrap() = Some(img);
            g.captured(g.capture_id);
            g.frame();
            assert!(g.anim.as_ref().is_some_and(|a| !a.restore && a.items[0].h==key));
            assert!(g.defer_minimize(h,icon,Pour::Down,true));
            assert!(g.reverse_click(&[h]) && g.minimizes.is_empty());
            g.reset_overlay();
            assert!(g.defer_minimize(h,icon,Pour::Down,false));
            let _ = DestroyWindow(h);
            g.frame();
            assert!(!g.busy());
            forget(key);
            let _ = DestroyWindow(g.hwnd);
        }
    }

    #[test]
    #[ignore = "real Win32 windows and DWM"]
    fn queued_restore_keeps_snapshot() {
        unsafe {
            let mut g=Genie::new();
            let h=CreateWindowExW(WS_EX_TOOLWINDOW,w!("STATIC"),w!("Restore test"),WS_POPUP,
                50,50,300,200,HWND::default(),HMENU::default(),GetModuleHandleW(None).unwrap(),None).unwrap();
            let _=ShowWindow(h,SW_SHOWMINNOACTIVE);
            assert!(IsIconic(h).as_bool());
            let key=h.0 as isize;
            let win=R{x:50.,y:50.,w:300.,h:200.};
            let icon=R{x:250.,y:450.,w:44.,h:44.};
            g.store(key,Pixmap::new(300,200).unwrap(),win);
            assert!(g.play(0,Arc::new(Pixmap::new(300,200).unwrap()),win,icon,false,Then::Nothing,Then::Nothing,Pour::Down));
            for _ in 0..100 {g.restore(h,vec![h],icon,Pour::Down);}
            assert_eq!(g.restores.len(),1);
            assert!(g.snaps.contains_key(&key));
            g.anim.as_mut().unwrap().finished=Some(Instant::now());
            g.frame();
            let a=g.anim.as_ref().unwrap();
            assert!(a.restore && a.items[0].h==key && g.restores.is_empty());
            assert!(g.reverse_click(&[h]));
            g.restore(h,vec![h],icon,Pour::Down);
            assert!(g.anim.as_ref().unwrap().restore);
            g.anim=None;
            g.hide_overlay();
            let _=DestroyWindow(h);
            let _=DestroyWindow(g.hwnd);
        }
    }

    #[test]
    #[ignore = "real Win32 windows and DWM"]
    fn restore_pair_live(){
        unsafe{
            let mut g=Genie::new();
            let icon=R{x:320.,y:540.,w:44.,h:44.};
            let windows=[80,460].map(|x|CreateWindowExW(WS_EX_TOOLWINDOW,w!("STATIC"),w!("Restore probe"),
                WS_OVERLAPPEDWINDOW,x,120,320,220,HWND::default(),HMENU::default(),GetModuleHandleW(None).unwrap(),None).unwrap());
            for round in 0..3 {
                for (i,h) in windows.into_iter().enumerate() {
                    let _=ShowWindow(h,SW_SHOWMINNOACTIVE);
                    assert!(IsIconic(h).as_bool());
                    let mut img=Pixmap::new(320,220).unwrap();
                    img.fill(tiny_skia::Color::from_rgba8(204,132,54,255));
                    g.store(h.0 as isize,img,R{x:80.+380.*i as f64,y:120.,w:320.,h:220.});
                    for _ in 0..20 {g.restore(h,vec![h],icon,Pour::Down);}
                }
                assert_eq!(g.restores.len(),1);
                let start=Instant::now();
                let mut frames=[0,0];
                let mut last=[None,None];
                let mut worst=[0u128;2];
                while g.busy() && start.elapsed()<Duration::from_secs(6) {
                    let mut m=MSG::default();
                    while PeekMessageW(&mut m,HWND::default(),0,0,PM_REMOVE).as_bool(){
                        let _=TranslateMessage(&m);
                        DispatchMessageW(&m);
                    }
                    g.frame();
                    if let Some(a)=&g.anim {
                        if a.restore && a.finished.is_none(){
                            let i=windows.iter().position(|h|h.0 as isize==a.items[0].h).unwrap();
                            let now = Instant::now();
                            if let Some(prev) = last[i].replace(now) {
                                worst[i] = worst[i].max(now.duration_since(prev).as_micros());
                            }
                            frames[i]+=1;
                        }
                    }
                    let _=windows::Win32::Graphics::Dwm::DwmFlush();
                }
                println!("round {round} frames {frames:?}, max gaps us {worst:?}, {:?}",start.elapsed());
                assert!(!g.busy() && frames.iter().all(|n|*n>=4));
                assert!(windows.iter().all(|h|!IsIconic(*h).as_bool() && IsWindowVisible(*h).as_bool()));
                assert!(!IsWindowVisible(g.hwnd).as_bool());
            }
            for h in windows {let _=DestroyWindow(h);}
            let _=DestroyWindow(g.hwnd);
        }
    }
    #[test]
    #[ignore="native DWM batch test with synthetic surfaces"]
    fn sync_batch_live(){unsafe{
        let mut g=Genie::new();
        for n in [1,1,2,3,5,10]{
            let items=(0..n).map(|i|{
                let mut pm=Pixmap::new(320,220).unwrap();
                pm.fill(tiny_skia::Color::from_rgba8(20*i,100,160,255));
                Item{h:0,img:Arc::new(pm),win:R{x:40.+55.*i as f64,y:120.,w:320.,h:220.}}
            }).collect();
            let t=Instant::now();
            assert!(g.play_set(items,R{x:320.,y:540.,w:44.,h:44.},false,Then::Nothing,Then::Nothing,Pour::Down));
            let mut count=0;
            while g.anim.is_some() && t.elapsed()<Duration::from_secs(3){
                g.frame();count+=1;
                let _=windows::Win32::Graphics::Dwm::DwmFlush();
            }
            assert!(g.anim.is_none());
            println!("n={n} frames={count} elapsed={:?} gpu={}",t.elapsed(),g.gpu.is_some());
        }
        let _=DestroyWindow(g.hwnd);
    }}
    #[test]
    #[ignore="100 native minimize/restore cycles on private test windows"]
    fn native_cycles_live(){unsafe{
        let handles:Vec<_>=(0..5).map(|i|CreateWindowExW(WS_EX_TOOLWINDOW,w!("STATIC"),w!("cycle"),
            WS_OVERLAPPEDWINDOW,50+100*i,80,180,130,HWND::default(),HMENU::default(),GetModuleHandleW(None).unwrap(),None).unwrap()).collect();
        for &h in &handles{let _=ShowWindow(h,SW_SHOWNOACTIVATE);}
        let pump=|minimized:bool|{
            let t=Instant::now();
            loop{
                let mut m=MSG::default();
                while PeekMessageW(&mut m,HWND::default(),0,0,PM_REMOVE).as_bool(){DispatchMessageW(&m);}
                if handles.iter().all(|&h|IsIconic(h).as_bool()==minimized){break;}
                assert!(t.elapsed()<Duration::from_secs(2));
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        for _ in 0..100{
            minimize_all(&handles);pump(true);
            restore_all(handles[0],&handles);pump(false);
        }
        for h in handles{let _=DestroyWindow(h);}
    }}
    #[test]
    fn reverse_preserves_position_and_velocity() {
        for hz in [60, 120, 144, 240, 300] {
            let mut h = Playhead::new();
            assert!(!h.advance(0.24, 0.5));
            h.backwards = true;
            assert!(!h.advance(0.24, 0.5));
            assert_eq!((h.time, h.speed), (0.24, 1.0));
            let mut ended = false;
            for i in 1..=hz {
                if h.advance(0.24 + i as f64 / hz as f64, 0.5) { ended = true; break; }
            }
            assert!(ended && h.time == 0.0);
        }
    }

    #[test]
    fn delayed_present_does_not_skip_or_repay_frames() {
        let mut h = Playhead::new();
        for i in 1..=30 { h.present(i as f64 / 300.0, 0.5); }
        h.present(0.20, 0.5);
        assert!((h.time - 0.109).abs() < 1e-8);
        h.present(0.204, 0.5);
        assert!((h.time - 0.113).abs() < 1e-8);
        h.backwards = true;
        for i in 1..=100 { h.present(0.204 + i as f64 * 0.004, 0.5); }
        assert_eq!(h.time, 0.0);
    }

    #[test]
    fn animated_workday_with_stalls_and_reversals() {
        for hz in [60, 90, 120, 144, 165, 240] {
            for n in 0..2000 {
                let mut head = Playhead::new();
                let mut now = 0.0;
                let mut done = false;
                for i in 1..=hz*2 {
                    now += if i == hz / 5 { 0.150 } else { 1.0 / hz as f64 };
                    if i == hz / 4 || (n % 2 == 0 && i == hz / 4 + 2) { head.backwards = !head.backwards; }
                    let before = head.time;
                    done = head.present(now, 0.5);
                    assert!((head.time - before).abs() <= 0.04001);
                    if done { break; }
                }
                assert!(done);
                assert_eq!(head.time, if n % 2 == 0 { 0.5 } else { 0.0 });
            }
        }
    }

    #[test]
    fn rapid_clicks_settle_at_last_target() {
        for n in [10000, 10001] {
            let mut h = Playhead::new();
            h.advance(0.25, 0.5);
            for _ in 0..n {
                h.backwards = !h.backwards;
                let old = h.time;
                h.advance(h.last + 0.004, 0.5);
                assert!((h.time - old).abs() < 0.00401);
            }
            assert!(h.advance(h.last + 1.0, 0.5));
            assert_eq!(h.time, if n % 2 == 1 { 0.0 } else { 0.5 });
        }
    }

    #[test]
    fn mesh_survives_overlap_and_negative_monitor_origins() {
        let icon = R { x: -760.0, y: 960.0, w: 44.0, h: 44.0 };
        for height in [1.0, 350.0, 860.0, 940.0] {
            let win = R { x: -1900.0, y: 100.0, w: 1100.0, h: height };
            let first = shape(win, icon, 0.0);
            assert_eq!(first[ROWS], (win.x, win.right(), win.bottom()));
            for frame in 0..=150 {
                let rows = shape(win, icon, frame as f64 / 150.0);
                assert!(rows.windows(2).all(|r| r[0].2 <= r[1].2));
                assert!(rows.iter().all(|&(l,r,y)| l <= r && y.is_finite()));
                if frame == 150 {
                    let (l, r, y) = rows[0];
                    assert_eq!(y, icon.y);
                    assert!((l + r - icon.x - icon.right()).abs() < 1e-6);
                    assert!((r - l - 0.48 * icon.w).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn reversible_stream_has_no_pinches() {
        let icon=R{x:-628.,y:980.,w:42.,h:42.};
        for (w,h) in [(3800.,160.),(500.,1150.),(2100.,900.),(48.,44.)] {
            let win=R{x:-2200.,y:14.,w,h};
            let mut prev=shape(win,icon,0.);
            for frame in 1..=240 {
                let p=frame as f64/240.;
                let mesh=shape(win,icon,p);
                let back=shape(win,icon,1.-(1.-p));
                for (k,&(l,r,y)) in mesh.iter().enumerate(){
                    assert!(r-l>=0.48*icon.w-1e-6);
                    assert!((l-back[k].0).abs()<1e-7 && (y-back[k].2).abs()<1e-7);
                    assert!((l-prev[k].0).abs()<0.045*w+45.);
                }
                prev=mesh;
            }
        }
    }

    #[test]
    fn neck_meets_the_icon_without_a_wide_cut() {
        let icon = R { x: 1350., y: 1000., w: 44., h: 44. };
        for h in [60.,400.,850.,899.] {
            let win = R {x:50.,y:100.,w:1600.,h};
            let (l,r,_) = (0..=180).map(|i| shape(win,icon,i as f64/180.)[ROWS])
                .find(|row| row.2>=icon.y).unwrap();
            assert!((r-l-0.48*icon.w).abs()<1e-5);
        }
    }

    #[test]
    fn side_funnel_lands_on_the_inward_edge() {
        let win = R { x: 500.0, y: 200.0, w: 800.0, h: 500.0 };
        let left = R { x: 40.0, y: 420.0, w: 64.0, h: 64.0 };
        let rows = shape_toward(win, left, 1.0, Pour::Left);
        let edge = left.x + left.w;
        assert!(rows.iter().all(|r| (r.2 - edge).abs() < 2.0), "left dock should reach the icon's right edge, got {:?}", rows.last());
        assert!(rows.iter().all(|r| (r.2 - left.bottom()).abs() > 20.0));

        let right = R { x: 1800.0, y: 420.0, w: 64.0, h: 64.0 };
        let win = R { x: 200.0, y: 180.0, w: 900.0, h: 600.0 };
        let rows = shape_toward(win, right, 1.0, Pour::Right);
        assert!(rows.iter().all(|r| (r.2 - right.x).abs() < 2.0), "right dock should reach the icon's left edge, got {:?}", rows.last());
        assert!(rows.iter().all(|r| (r.2 - right.bottom()).abs() > 20.0));
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// cargo test --release genie_bench -- --ignored --nocapture
    #[test]
    #[ignore]
    fn genie_bench() {
        let tex = Pixmap::new(1024, 640).unwrap();
        let win = R { x: 200.0, y: 100.0, w: 1800.0, h: 1100.0 };
        let icon = R { x: 1200.0, y: 1500.0, w: 64.0, h: 64.0 };
        let area = win.union(&icon);
        let (w, h) = (area.w as usize + 2, area.h as usize + 2);
        let mut buf = vec![0u8; w * h * 4];
        let frames = 60;
        let mut worst = 0.0f64;
        let t0 = Instant::now();
        for f in 0..frames {
            let p = f as f64 / (frames - 1) as f64;
            let rows = shape(win, icon, p);
            let s = Instant::now();
            raster(&mut buf, w, area.x, area.y, w, h, &rows, &tex);
            worst = worst.max(s.elapsed().as_secs_f64() * 1000.0);
        }
        let avg = t0.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        println!("raster avg {avg:.2} ms, worst {worst:.2} ms");
    }

    /// Cost of a shrunk and a full snapshot of a 1920x1040 area. cargo test --release grab_bench -- --ignored --nocapture
    #[test]
    #[ignore]
    fn grab_bench() {
        let r = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        for w in [1024, SNAP_W] {
            let _ = grab(r, w);
            let t = Instant::now();
            let n = 10;
            let mut px = 0;
            for _ in 0..n {
                px = grab(r, w).unwrap().width();
            }
            println!("max {w}: {px} px wide, {:.1} ms", t.elapsed().as_secs_f64() * 1e3 / n as f64);
        }
    }

    /// PrintWindow snapshots of every Windows Terminal window, covered or not; saves them to $OUT_DIR_SNAPS.
    /// cargo test --release window_grab -- --ignored --nocapture
    #[test]
    #[ignore]
    fn window_grab() {
        let out = std::env::var("OUT_DIR_SNAPS").unwrap_or(".".into());
        let mut wins: Vec<HWND> = Vec::new();
        unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows::Win32::Foundation::BOOL {
            let v = &mut *(l.0 as *mut Vec<HWND>);
            let mut c = [0u16; 64];
            let n = GetClassNameW(h, &mut c);
            if IsWindowVisible(h).as_bool() && String::from_utf16_lossy(&c[..n as usize]) == "CASCADIA_HOSTING_WINDOW_CLASS" {
                v.push(h);
            }
            true.into()
        }
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut wins as *mut _ as isize));
        }
        for (i, h) in wins.iter().enumerate() {
            let Some(r) = window_rect(*h) else { continue };
            let t = Instant::now();
            let img = grab_window(*h, r, SNAP_W);
            let ms = t.elapsed().as_secs_f64() * 1e3;
            match img {
                Some(p) => {
                    let f = format!("{out}/term{i}.png");
                    crate::gfx::save_png(&f, p.width(), p.height(), p.data());
                    println!("{i}: {}x{} in {ms:.1} ms -> {f}", p.width(), p.height());
                }
                None => println!("{i}: no image ({ms:.1} ms)"),
            }
        }
    }

    /// Several real Windows Terminal windows mid-genie in one GPU frame (as a dock minimize of the app draws
    /// them), shown for a moment and grabbed off the screen to $SHOT.
    /// cargo test --release multi_shot -- --ignored --nocapture
    #[test]
    #[ignore]
    fn multi_shot() {
        let mut wins: Vec<HWND> = Vec::new();
        unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows::Win32::Foundation::BOOL {
            let v = &mut *(l.0 as *mut Vec<HWND>);
            let mut c = [0u16; 64];
            let n = GetClassNameW(h, &mut c);
            if IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() && String::from_utf16_lossy(&c[..n as usize]) == "CASCADIA_HOSTING_WINDOW_CLASS" {
                v.push(h);
            }
            true.into()
        }
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut wins as *mut _ as isize));
        }
        let order: Vec<isize> = front_first(&wins).iter().rev().map(|h| h.0 as isize).collect();
        let got = grab_windows(&order);
        let items: Vec<(Arc<Pixmap>, R)> = order
            .iter()
            .filter_map(|k| got.iter().find(|g| g.0 == *k).map(|g| (Arc::new(g.1.clone()), g.2)))
            .collect();
        println!("{} windows grabbed", items.len());
        let icon = R { x: 900.0, y: 1000.0, w: 64.0, h: 64.0 };
        let area = items.iter().fold(icon, |a, it| a.union(&it.1)).grow(MARGIN_MAX);
        let mut g = Gpu::new().expect("gpu");
        g.set_area(area.x as i32, area.y as i32, area.w as u32 + 2, area.h as u32 + 2).unwrap();
        let ps = [0.15, 0.4, 0.65];
        let ps = std::env::var("PS").ok().and_then(|v| v.parse::<f64>().ok()).map_or(ps, |v| [v; 3]);
        let looks: Vec<Look> = items.iter().map(|it| look_of(it.1)).collect();
        let rows: Vec<_> =
            items.iter().zip(&looks).enumerate().map(|(i, (it, k))| shape(it.1.grow(k.margin as f64), icon, ps[i % 3])).collect();
        let meshes: Vec<(&Arc<Pixmap>, &[(f64, f64, f64)], Look)> =
            items.iter().zip(&rows).zip(&looks).map(|((it, r), &k)| (&it.0, r.as_slice(), k)).collect();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(400) {
            g.draw_many(&meshes, (area.x, area.y), 1.0, false).unwrap();
            unsafe {
                let _ = ShowWindow(g.hwnd, SW_SHOWNOACTIVATE);
                let _ = windows::Win32::Graphics::Dwm::DwmFlush();
            }
        }
        let rc = RECT { left: area.x as i32, top: area.y as i32, right: area.right() as i32, bottom: area.bottom() as i32 };
        let shot = grab(rc, 4096).unwrap();
        let out = std::env::var("SHOT").unwrap_or("multi_shot.png".into());
        crate::gfx::save_png(&out, shot.width(), shot.height(), shot.data());
        println!("{}x{} -> {out}", shot.width(), shot.height());
    }

    /// A white window with a grey 1 px border over a light backdrop, dressed (corners, shadow) at progress
    /// $PS, grabbed off the screen to $SHOT, to look at the corners and the shadow up close.
    #[test]
    #[ignore]
    fn look_shot() {
        let solid = |w: u32, h: u32, c: u8, border: bool| {
            let mut pm = Pixmap::new(w, h).unwrap();
            let d = pm.data_mut();
            for y in 0..h {
                for x in 0..w {
                    let e = border && (x == 0 || y == 0 || x == w - 1 || y == h - 1);
                    let v = if e { 150 } else { c };
                    let i = ((y * w + x) * 4) as usize;
                    d[i..i + 4].copy_from_slice(&[v, v, v, 255]);
                }
            }
            Arc::new(pm)
        };
        let win = R { x: 400.0, y: 200.0, w: 800.0, h: 500.0 };
        let icon = R { x: 760.0, y: 1000.0, w: 64.0, h: 64.0 };
        let area = win.union(&icon).grow(MARGIN_MAX);
        let (bg, img) = (solid(area.w as u32, area.h as u32, 225, false), solid(800, 500, 255, true));
        let p = std::env::var("PS").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        let k = look_of(win);
        println!("{k:?}");
        let back = vec![(area.x, area.right(), area.y), (area.x, area.right(), area.bottom())];
        let rows = shape(win.grow(k.margin as f64), icon, p);
        let mut g = Gpu::new().expect("gpu");
        g.set_area(area.x as i32, area.y as i32, area.w as u32, area.h as u32).unwrap();
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(400) {
            g.draw_many(&[(&bg, &back, Look::flat(area.w, area.h)), (&img, &rows, k)], (area.x, area.y), 1.0, false).unwrap();
            unsafe {
                let _ = ShowWindow(g.hwnd, SW_SHOWNOACTIVATE);
                let _ = windows::Win32::Graphics::Dwm::DwmFlush();
            }
        }
        let rc = RECT { left: area.x as i32, top: area.y as i32, right: area.right() as i32, bottom: area.bottom() as i32 };
        let shot = grab(rc, 4096).unwrap();
        let out = std::env::var("SHOT").unwrap_or("look_shot.png".into());
        crate::gfx::save_png(&out, shot.width(), shot.height(), shot.data());
        println!("{}x{} -> {out}", shot.width(), shot.height());
    }

    /// Frame steps of the DWM refresh clock against Instant::now(), both sampled after DwmFlush plus some
    /// uneven work, as the main loop does. cargo test --release vblank_steps -- --ignored --nocapture
    #[test]
    #[ignore]
    fn vblank_steps() {
        let (mut vs, mut is) = (Vec::new(), Vec::new());
        for i in 0..240 {
            unsafe {
                let _ = windows::Win32::Graphics::Dwm::DwmFlush();
            }
            let spin = Instant::now();
            while spin.elapsed() < Duration::from_micros((i * 7919 % 2500) as u64) {}
            vs.push(next_vblank().unwrap().0);
            is.push(Instant::now());
        }
        let per = next_vblank().unwrap().1 * 1e3;
        let dev = |d: Vec<f64>| {
            let m = d.iter().map(|x| (x - per).abs()).fold(0.0, f64::max);
            let skips = d.iter().filter(|x| **x > per * 1.5).count();
            (m, skips)
        };
        let v = dev(vs.windows(2).map(|w| (w[1] - w[0]) * 1e3).collect());
        let i = dev(is.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1e3).collect());
        println!("refresh {per:.3} ms; vblank clock: max step error {:.3} ms ({} skips); Instant: {:.3} ms ({} skips)", v.0, v.1, i.0, i.1);
    }

    /// Puts a GPU genie frame (p = 0.35) on screen for a moment and saves a screen grab of it.
    /// cargo test --release gpu_shot -- --ignored --nocapture
    #[test]
    #[ignore]
    fn gpu_shot() {
        let mut tex = Pixmap::new(512, 320).unwrap();
        for (i, px) in tex.data_mut().chunks_mut(4).enumerate() {
            let (x, y) = (i % 512, i / 512);
            let check = ((x / 32 + y / 32) % 2) as u8 * 120;
            px.copy_from_slice(&[(x / 2) as u8, check + 60, (y * 255 / 320) as u8, 255]);
        }
        let img = Arc::new(match std::env::var("SNAP") {
            Ok(f) => unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
                crate::gfx::image_file(&f, 4096).unwrap()
            },
            Err(_) => tex,
        });
        let win = R { x: 0.0, y: 29.0, w: 2560.0, h: 1473.0 };
        let icon = R { x: 1100.0, y: 1500.0, w: 80.0, h: 80.0 };
        let area = win.union(&icon);
        let mut g = Gpu::new().expect("gpu");
        g.set_area(area.x as i32, area.y as i32, area.w as u32 + 2, area.h as u32 + 2).unwrap();
        let t = Instant::now();
        let mut n = 0;
        while t.elapsed() < Duration::from_millis(400) {
            g.draw(&img, &shape(win, icon, 0.35), (area.x, area.y), 1.0).unwrap();
            unsafe {
                let _ = ShowWindow(g.hwnd, SW_SHOWNOACTIVATE);
                let _ = windows::Win32::Graphics::Dwm::DwmFlush();
            }
            n += 1;
        }
        println!("{n} frames in 400 ms");
        let rc = RECT { left: area.x as i32, top: area.y as i32, right: area.right() as i32, bottom: area.bottom() as i32 };
        let shot = grab(rc, 4096).unwrap();
        let out = std::env::var("SHOT").unwrap_or("gpu_shot.png".into());
        std::fs::write(&out, shot.data()).unwrap();
        println!("{}x{}", shot.width(), shot.height());
        println!("saved {out}");
    }

    /// At p = 0 the mesh is the window itself: output must match the texture scaled 1:1.
    #[test]
    fn identity_matches_texture() {
        let mut tex = Pixmap::new(64, 32).unwrap();
        for (i, px) in tex.data_mut().chunks_mut(4).enumerate() {
            px.copy_from_slice(&[(i % 64 * 4) as u8, (i / 64 * 8) as u8, 77, 255]);
        }
        let win = R { x: 10.0, y: 20.0, w: 64.0, h: 32.0 };
        let icon = R { x: 30.0, y: 200.0, w: 16.0, h: 16.0 };
        let rows = shape(win, icon, 0.0);
        let (w, h) = (100usize, 80usize);
        let mut buf = vec![0u8; w * h * 4];
        raster(&mut buf, w, 0.0, 0.0, w, h, &rows, &tex);
        for (x, y) in [(10usize, 20usize), (40, 30), (73, 51), (20, 45)] {
            let o = (y * w + x) * 4;
            let t = ((y - 20) * 64 + (x - 10)) * 4;
            for c in 0..4 {
                assert!((buf[o + c] as i32 - tex.data()[t + c] as i32).abs() <= 1, "({x},{y}) c{c}: {} vs {}", buf[o + c], tex.data()[t + c]);
            }
        }
        assert_eq!(&buf[(19 * w + 40) * 4..(19 * w + 40) * 4 + 4], &[0, 0, 0, 0]);
    }
}

#[cfg(test)]
mod restore_guard {
    use super::*;

    #[test]
    #[ignore = "interactive Windows desktop"]
    fn mixed_placement() {
        fn flush() {
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                    let _ = DispatchMessageW(&msg);
                }
            }
        }
        unsafe {
            let [a, b] = [80, 470].map(|x| {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    w!("STATIC"),
                    w!("Placement test"),
                    WS_OVERLAPPEDWINDOW,
                    x,
                    120,
                    340,
                    240,
                    HWND::default(),
                    HMENU::default(),
                    GetModuleHandleW(None).unwrap(),
                    None,
                )
                .unwrap()
            });
            let _ = ShowWindow(a, SW_MAXIMIZE);
            let _ = ShowWindow(b, SW_SHOW);
            let _ = ShowWindow(b, SW_MINIMIZE);
            let _ = ShowWindow(a, SW_MINIMIZE);
            assert!(IsIconic(a).as_bool() && IsIconic(b).as_bool());
            shell::take_restore_counts();
            restore_all(a, &[a, b, a]);
            flush();
            let counts = shell::take_restore_counts();
            assert!(IsZoomed(a).as_bool(), "calls, commands: {counts:?}");
            assert!(!IsIconic(b).as_bool() && !IsZoomed(b).as_bool());
            let _ = ShowWindow(a, SW_RESTORE);
            let mut before = RECT::default();
            GetWindowRect(a, &mut before).unwrap();
            let _ = ShowWindow(b, SW_MINIMIZE);
            restore_all(a, &[b]);
            flush();
            assert_eq!(shell::take_restore_counts(), (2, 1));
            assert!(!IsIconic(b).as_bool());
            let _ = ShowWindow(a, SW_MINIMIZE);
            restore_all(a, &[a]);
            flush();
            let mut after = RECT::default();
            GetWindowRect(a, &mut after).unwrap();
            assert_eq!(before, after);
            for h in [a, b] {
                let _ = DestroyWindow(h);
            }
            assert_eq!(counts, (2, 2));
        }
    }
}
