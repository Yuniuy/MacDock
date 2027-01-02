//! Event-driven Stage Manager. The collapsed edge has no timer, thumbnail or retained bitmap.
//! Only ordinary, user-restorable top-level windows are ever minimized.
use crate::{display, gfx, shell};
use std::{cell::RefCell, time::Instant};
use windows::core::w;
#[cfg(test)]
use windows::Win32::Foundation::{HANDLE, LPARAM, WPARAM};
use windows::Win32::Foundation::{HWND, POINT, RECT};
#[cfg(test)]
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

mod input;
#[cfg(test)]
use input::{blank, click, PICK};
pub(crate) use input::{event, from_switcher, tap, TRACK_TAP};
use input::{pick_host, proc};
use std::sync::atomic::Ordering;

const LIMIT: usize = 5;
const CLOSE: usize = 1;
const FOLLOW: usize = 3;
const EDGE: usize = 4;
const START: usize = 6;
const RETURN: usize = 7;
const SETTLE: usize = 8;

const RESTORE_CHECK: usize = 10;
// Keep the submitted image until an asynchronous SW_SHOWNOACTIVATE takes effect.
// A hung app must never leave an overlay covering the rest of the desktop.
const MAX_RESTORE_WAIT: std::time::Duration = std::time::Duration::from_millis(1100);

thread_local! {static LEFT_DOCK:std::cell::Cell<Option<(RECT,i32)>>=const{std::cell::Cell::new(None)};}
fn inset(screen: RECT) -> i32 {
    LEFT_DOCK.get().filter(|(s, _)| *s == screen).map_or(0, |(_, px)| px)
}
pub(crate) fn set_dock_inset(next: Option<(RECT, i32)>) {
    let old = LEFT_DOCK.replace(next);
    if old == next {
        return;
    }
    RAILS.with(|rails| {
        for r in rails.borrow_mut().iter_mut() {
            if [old, next].iter().flatten().any(|(s, _)| *s == r.screen) {
                if r.open {
                    r.paint();
                } else {
                    r.collapse();
                }
            }
        }
    });
}
thread_local! {static SIDEBAR:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
mod guard;
pub(crate) use guard::recover_interrupted;
thread_local! {static ICONS_ONLY:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
pub(crate) fn set_icons_only(on: bool) {
    if ICONS_ONLY.replace(on) == on {
        return;
    }
    if !on {
        // 用户明确切回实时预览。只在设置成功写入后清理此前的中断标记。
        guard::acknowledge_live_choice();
    }
    RAILS.with(|v| {
        let Ok(mut rails) = v.try_borrow_mut() else { return };
        for rail in rails.iter_mut() {
            rail.clear_previews();
            if !on {
                rail.probe = guard::Probe::default();
            }
            if rail.open {
                rail.paint();
            }
        }
    });
}
pub(crate) fn set_sidebar(on: bool) {
    SIDEBAR.set(on);

    RAILS.with(|v| {
        for rail in v.borrow_mut().iter_mut() {
            rail.sync_sidebar();
        }
    });
}
fn overlaps(a: RECT, b: RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}
thread_local! {static RAILS:RefCell<Vec<Rail>>=const{RefCell::new(Vec::new())};}
pub(crate) fn enabled() -> bool {
    RAILS.with(|v| v.try_borrow().is_ok_and(|v| !v.is_empty()))
}
fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}
fn width(r: RECT) -> i32 {
    r.right - r.left
}
fn height(r: RECT) -> i32 {
    r.bottom - r.top
}
fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}
fn local(mut r: RECT, s: RECT) -> RECT {
    r.left -= s.left;
    r.right -= s.left;
    r.top -= s.top;
    r.bottom -= s.top;
    r
}
fn contains(r: RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

mod groups;
mod window;
#[cfg(test)]
use groups::reconcile;
use groups::{select, split, Absent, Group};
#[cfg(test)]
use window::MARK;
use window::{eligible, Entry, Id};
pub(crate) use window::{parked, recover};

mod paint;
mod preview;
mod sidebar;
mod snap;
mod switching;
#[cfg(test)]
use preview::{band, valid_rect};
use preview::{order_previews, Fan, Scene, Thumb, BANDS};

mod motion;
use motion::{Axis, Pose};

#[cfg(test)]
fn tween(a: RECT, b: RECT, t: f32) -> RECT {
    Pose::new(a).sample(b, t, false).bounds
}
mod layout;
#[cfg(test)]
use layout::arc_zoom;
use layout::{RowMotion, Scroll, Spring};

mod card;
#[cfg(test)]
mod overdrive;
#[cfg(test)]
mod preview_tests;

#[test]
fn scroll_reversal_across_refresh_rates() {
    for hz in [60, 120, 144, 165, 240] {
        let mut s = Scroll::default();
        let dt = 1. / hz as f32;
        s.wheel(-240, 5);
        for _ in 0..hz / 10 {
            s.step(dt, false);
        }
        let prior = (s.at, s.velocity);
        s.wheel(240, 5);
        assert_eq!(prior, (s.at, s.velocity));
        for _ in 0..hz {
            s.step(dt, false);
            assert!((0.0..=2.0).contains(&s.at));
        }
        assert_eq!((s.at, s.velocity), (0., 0.));
        s.wheel(-120, 5);
        assert!(!s.step(dt, true));
        assert_eq!(s.at, 1.);
    }
}
const TRAVEL: f32 = 0.310;
mod flight;
use flight::{dock_pose, fit, Flight};

struct Rail {
    probe: guard::Probe,
    shell: shell::Shell,
    first: usize,
    full_owner: Option<Id>,
    monitor: windows::Win32::Graphics::Gdi::HMONITOR,
    expanded: bool,
    spread: Spring,
    flat: bool,
    scene: Option<Scene>,
    scroll: Scroll,
    host: HWND,
    overlay: Option<HWND>,
    badge_buf: Option<gfx::Surface>,
    screen: RECT,
    scale: f32,
    area: RECT,
    groups: Vec<Group>,
    thumbs: Vec<Fan>,
    rows: RowMotion,
    scratch: Option<gfx::Surface>,
    sidebar_dirty: bool,
    // Last painted icon rectangle and opacity, before applying its per-pixel alpha.
    badge_bounds: [Option<(RECT, f32)>; LIMIT],
    cards: [Option<(Id, Pose)>; LIMIT],
    painted: Option<Instant>,
    reveal: Spring,
    lift: [Spring; LIMIT],
    tick: Instant,
    closing: bool,
    icons: Vec<(Id, Option<tiny_skia::Pixmap>)>,
    sources: Vec<Id>,
    page: usize,
    visible: usize,
    hot: Option<usize>,
    drag: Option<(Id, POINT)>,
    intent: Option<(Id, bool)>,
    focus: shell::FocusRequest,
    animating: bool,
    // Only restores queued by this rail are eligible for an immediate re-park.
    restoring: Vec<(Id, u32)>,
    absent: Vec<Absent>,
    peek: Option<Id>,
    open: bool,
    blocked: bool,
    engaged: bool,
    flight: Option<Flight>,
    follow: Option<Id>,
    // 最近一次分屏落屏时刻。宽限期内 Snap Assist 的恢复只摘标记不动位置。
    snap_grace: Option<Instant>,
}
impl Drop for Rail {
    fn drop(&mut self) {
        self.clear_previews();
        self.flight = None;
        if let Some(o) = self.overlay.take() {
            unsafe {
                let _ = DestroyWindow(o);
            }
        }
        if !self.host.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.host);
            }
        }
    }
}
fn timer(h: HWND, id: usize, ms: u32) {
    unsafe {
        SetTimer(h, id, ms, None);
    }
}
fn cancel(h: HWND, id: usize) {
    unsafe {
        let _ = KillTimer(h, id);
    }
}
impl Rail {
    fn new(d: display::Display) -> Option<Self> {
        unsafe {
            let class = w!("MacDockStageEdge");
            let instance = GetModuleHandleW(None).ok()?;
            let wc = WNDCLASSW {
                hInstance: instance.into(),
                lpszClassName: class,
                lpfnWndProc: Some(proc),
                hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let host = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                class,
                w!("台前调度"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                instance,
                None,
            )
            .ok()?;
            let mut r = Self::for_host(host, d);
            r.collapse();
            Some(r)
        }
    }

    fn for_host(host: HWND, d: display::Display) -> Self {
        Self {
            sidebar_dirty: false,
            probe: guard::Probe::default(),
            shell: shell::Shell::default(),
            first: 0,
            full_owner: None,
            monitor: d.id,
            expanded: false,
            spread: Spring::default(),
            flat: false,
            scene: None,
            scroll: Scroll::default(),
            host,
            overlay: None,
            badge_buf: None,
            screen: d.rect,
            area: d.rect,
            scale: (d.scale as f32).clamp(0.8, 2.5),
            groups: vec![],
            thumbs: vec![],
            rows: RowMotion::default(),
            scratch: None,
            cards: [None; LIMIT],
            painted: None,
            badge_bounds: [None; LIMIT],
            reveal: Spring::default(),
            lift: Default::default(),
            tick: Instant::now(),
            closing: false,
            icons: vec![],
            sources: vec![],
            page: 0,
            visible: 0,
            hot: None,
            drag: None,
            intent: None,
            focus: Default::default(),
            animating: false,
            restoring: Vec::new(),
            absent: Vec::new(),
            peek: None,
            open: false,
            blocked: false,
            engaged: false,
            flight: None,
            follow: None,
            snap_grace: None,
        }
    }

    fn pending(&self) -> Option<Id> {
        self.intent.map(|v| v.0)
    }
    fn base(&self) -> usize {
        usize::from(
            self.engaged && self.groups.first().is_some_and(|g| self.pending() == Some(g[0].id) || !g[0].id.marked()),
        )
    }
    fn available(&self) -> usize {
        self.groups.len() - self.base()
    }
}
// Share the application's DWM-paced frame loop. No timer wakes an idle rail.
pub(crate) fn transitioning() -> bool {
    RAILS.with(|rails| rails.borrow().iter().any(|r| r.flight.is_some()))
}
pub(crate) fn animating() -> bool {
    RAILS.with(|rails| rails.borrow().iter().any(|r| r.needs_frame()))
}
pub(crate) fn frame() {
    RAILS.with(|rails| {
        for r in rails.borrow_mut().iter_mut() {
            if !r.blocked && (r.needs_frame()) {
                r.frame();
            }
        }
    });
}
pub(crate) fn off() {
    if !enabled() {
        return;
    }

    TRACK_TAP.store(false, Ordering::Relaxed);
    input::cancel_tap();
    pick_host(HWND::default());
    crate::genie::stage_edge(HWND::default());
    drop(RAILS.take());
    recover();
}
pub(crate) fn startup() {
    if !enabled() {
        toggle();
    }
    let (total, visible) = RAILS.with(|v| {
        let rails = v.borrow();
        let shown = rails.iter().filter(|r| unsafe { IsWindowVisible(r.host).as_bool() }).count();
        (rails.len(), shown)
    });
    let _ = std::fs::write(
        std::path::Path::new(&crate::config::dir()).join("stage-start.log"),
        format!(
            "pid={} screens={} visible={} icons_only={} recovered={}\n",
            std::process::id(),
            total,
            visible,
            ICONS_ONLY.get(),
            guard::recovered()
        ),
    );
}
pub(crate) fn toggle() {
    if enabled() {
        off();
        return;
    }
    let rails =
        std::iter::once(display::Display::primary()).chain(display::secondary()).filter_map(Rail::new).collect();
    RAILS.set(rails);
    TRACK_TAP.store(enabled(), Ordering::Relaxed);

    RAILS.with(|v| {
        if let Some(r) = v.borrow().first() {
            pick_host(r.host);
            crate::genie::stage_edge(r.host);
        }
    });
    RAILS.with(|v| {
        for r in v.borrow().iter() {
            timer(r.host, START, 100);
        }
    });
}
// A work-area change (including our own taskbar reservation) is not a
// request to disable Stage. Rebuild only after a real topology or DPI change.
// A scale notification or a change on a different display must not release
// every parked window. A flight's coordinates are physical pixels relative
// to its monitor, so the same monitor rectangle can keep its DWM host.
fn replace_displays(mut old: Vec<Rail>, screens: &[display::Display]) -> Vec<Rail> {
    let mut rails = Vec::with_capacity(screens.len());
    for &d in screens {
        if let Some(i) = old.iter().position(|r| r.screen == d.rect) {
            let mut r = old.swap_remove(i);
            r.monitor = d.id;
            let scale = (d.scale as f32).clamp(0.8, 2.5);
            if (r.scale - scale).abs() >= 0.001 {
                r.scale = scale;
                r.icons.clear();
                r.painted = None;
                if r.open {
                    r.paint();
                } else {
                    r.collapse();
                }
            }
            rails.push(r);
        } else if let Some(r) = Rail::new(d) {
            timer(r.host, START, 100);
            rails.push(r);
        }
    }
    if !old.is_empty() {
        for r in old {
            for e in r.groups.iter().flatten() {
                e.id.release();
            }
            for e in &r.absent {
                e.id.release();
            }
        }
        // Let Windows finish relocating applications from the removed screen.
        for r in &rails {
            timer(r.host, START, 150);
        }
    }
    rails
}

pub(crate) fn displays_settled() {
    if !enabled() {
        return;
    }
    let screens = std::iter::once(display::Display::primary()).chain(display::secondary()).collect::<Vec<_>>();
    let old = RAILS.take();
    let first = old.first().map(|r| r.host);
    let rails = replace_displays(old, &screens);
    let host = rails.first().map(|r| r.host);
    RAILS.set(rails);
    if host != first {
        input::cancel_tap();
        TRACK_TAP.store(host.is_some(), Ordering::Relaxed);
        pick_host(host.unwrap_or_default());
        crate::genie::stage_edge(host.unwrap_or_default());
    }
}
#[cfg(test)]
use crate::windowing::fullscreen::snapshot::covers_monitor;
pub(crate) fn block_all() {
    RAILS.with(|v| {
        for r in v.borrow_mut().iter_mut() {
            r.block(true);
        }
    });
}
pub(crate) fn fullscreen(snapshot: &crate::windowing::fullscreen::snapshot::Snapshot, exclusive: bool) {
    if !enabled() {
        return;
    }
    RAILS.with(|v| {
        for r in v.borrow_mut().iter_mut() {
            // 拓扑变化未稳定时不在旧屏幕上触发恢复或重新停放。
            if !snapshot.has_screen(r.monitor, r.screen) {
                r.block(true);
                continue;
            }
            let next =
                snapshot.owners().find(|o| o.monitor == r.monitor && o.rect == r.screen).map(|o| Id(o.hwnd, o.pid));
            if next.is_some_and(|id| !id.valid()) {
                r.block(true);
                continue;
            }
            r.full_owner = next;
            r.block(exclusive || r.full_owner.is_some());
            // Reuse the regular desktop refresh if a resize lost WM_MOUSELEAVE.
            if SIDEBAR.get()
                && !r.blocked
                && r.drag.is_none()
                && r.engaged
                && r.groups.iter().flatten().any(|e| !e.id.valid())
            {
                r.scan();
            }
            if !r.blocked && r.drag.is_none() && (r.open || SIDEBAR.get()) && (!r.open || r.outside(cursor())) {
                r.sync_sidebar();
            }
        }
    });
}
// A dock click should restore just the selected workspace, even when the
// dock icon owns several windows that were deliberately split apart.
pub(crate) fn activate_parked(h: HWND) -> bool {
    if !enabled() {
        return false;
    }
    activate_stage(Id(h, shell::window_pid(h)), None, || None)
}
pub(crate) fn activate_from_dock(h: HWND, icon: impl FnOnce() -> RECT) -> bool {
    if !enabled() {
        return false;
    }
    activate_stage(Id(h, shell::window_pid(h)), None, || Some(icon()))
}

fn activate_stage(id: Id, request: Option<shell::FocusRequest>, dock: impl FnOnce() -> Option<RECT>) -> bool {
    RAILS.with(|rails| {
        let mut rails = rails.borrow_mut();
        for rail in rails.iter_mut() {
            if rail.blocked || !rail.engaged {
                continue;
            }
            let reversing = rail.pending().is_some()
                && rail.flight.as_ref().is_some_and(|f| f.tracks.iter().any(|t| t.id == id && t.leaving));
            // The marker is removed when Windows accepts the asynchronous request.
            // A second click before the client processes it must not start Genie too.
            if rail.flight.as_ref().is_some_and(|f| f.restoring.is_some() && f.find(id).is_some())
                && rail.restoring.iter().any(|v| v.0 == id)
                && id.valid()
                && unsafe { IsIconic(id.0).as_bool() }
            {
                return true;
            }
            if !reversing && !id.marked() {
                continue;
            }
            if !rail.groups.iter().flatten().any(|e| e.id == id) {
                continue;
            }
            // The parked group already owns its layout. A fresh process
            // enumeration here can split it if a companion is transiently absent.
            rail.retain_live();
            let slot = rail.rows.ids.iter().position(|v| *v == Some(id));
            return rail.request_as(id, false, slot, request, dock());
        }
        false
    })
}
// A delayed minimize event can predate a restore already posted for the
// same window. Discard that event, not the user's newer restore.
// Once the real window is back, a new minimize gesture owns it. Relinquish
// only its settled cover, leaving in-flight switches and sibling windows intact.
pub(crate) fn release_cover(h: HWND) {
    if !enabled() {
        return;
    }
    RAILS.with(|rails| {
        for rail in rails.borrow_mut().iter_mut() {
            let Some(f) = &mut rail.flight else { continue };
            if f.restoring.is_none() && f.landed.is_none() {
                continue;
            }
            let Some(i) = f.tracks.iter().position(|t| !t.leaving && t.id.0 == h && t.id.valid()) else { continue };
            if i + 1 == f.tracks.len() {
                f.still = None;
            }
            f.tracks.remove(i);
            if f.tracks.iter().all(|t| t.leaving) {
                rail.flight = None;
                cancel(rail.host, RESTORE_CHECK);
            }
        }
    });
}

pub(crate) fn minimize_event(h: HWND, tick: u32) -> bool {
    if parked(h) {
        return true;
    }
    if !enabled() {
        return false;
    }
    let stale = RAILS.with(|rails| {
        let mut rails = rails.borrow_mut();
        for r in rails.iter_mut() {
            if let Some(i) = r.restoring.iter().position(|&(id, _)| id.0 == h) {
                let (id, at) = r.restoring[i];
                if id.valid() && (tick.wrapping_sub(at) as i32) < 0 {
                    return true;
                }
                r.restoring.swap_remove(i);
            }
        }
        false
    });
    if !stale {
        release_cover(h);
    }
    stale
}
pub(crate) fn foreground(h: HWND) {
    if !enabled() {
        return;
    }
    if crate::is_desktop(h) {
        RAILS.with(|v| {
            for r in v.borrow().iter() {
                if r.engaged {
                    timer(r.host, RETURN, 180);
                }
            }
        });
        return;
    }
    let mut b = RECT::default();
    unsafe {
        if !eligible(h) || IsIconic(h).as_bool() || GetWindowRect(h, &mut b).is_err() {
            return;
        }
    }
    let p = POINT { x: b.left + width(b) / 2, y: b.top + height(b) / 2 };
    RAILS.with(|v| {
        for r in v.borrow_mut().iter_mut() {
            // A new foreground window on a different screen does not enter
            // this rail's follow queue. It must still supersede its focus.
            if !contains(r.screen, p) && r.pending().is_some() && unsafe { GetForegroundWindow() } == h {
                if let Some((_, focus)) = &mut r.intent {
                    *focus = false;
                }
            }
            if !r.blocked
                && contains(r.screen, p)
                && r.drag.is_none()
                && !(r.engaged
                    && r.groups.first().is_some_and(|g| g[0].id.0 == h && g[0].id.valid() && !g[0].id.marked()))
            {
                r.follow = Some(Id(h, shell::window_pid(h)));
                timer(r.host, FOLLOW, 82);
            }
        }
    });
}
pub(crate) fn moved(h: HWND) {
    if !enabled() {
        return;
    }
    let p = cursor();
    // 拖动落点是 Windows 分屏磁贴时让位给系统分屏，不触发左缘拆组手势。
    let snapped = snap::window(h);
    if snapped {
        let mut b = RECT::default();
        if unsafe { GetWindowRect(h, &mut b) }.is_ok() {
            let c = POINT { x: (b.left + b.right) / 2, y: (b.top + b.bottom) / 2 };
            RAILS.with(|v| {
                for r in v.borrow_mut().iter_mut() {
                    if contains(r.screen, c) {
                        r.snap_grace = Some(Instant::now());
                    }
                }
            });
        }
    }
    RAILS.with(|v| {
        for r in v.borrow_mut().iter_mut() {
            if !r.blocked && (r.open || SIDEBAR.get()) {
                r.sync_sidebar();
            }
            if !snapped
                && r.engaged
                && !r.blocked
                && r.pending().is_none()
                && contains(r.screen, p)
                && p.x >= r.area.left
                && p.x < r.area.left + r.px(24.)
                && split(&mut r.groups, Id(h, shell::window_pid(h)))
            {
                r.apply(true);
                r.sync_sidebar();
            }
        }
    });
}

#[cfg(test)]
mod probes;

#[cfg(test)]
mod tests;
