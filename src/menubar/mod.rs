//! macOS-style menu bar (port of MenuBarWindow.cs): Windows logo menu, the active app's name, generic app
//! menus that send real shortcuts to it, then status items (tray chevron, battery, network, search, Control
//! Center) and the clock. One layered window across the top of the primary screen with an acrylic accent
//! behind it, reserved as an AppBar so maximized windows stop under it. Drawn only when something changes.

mod app_menu;
mod appbar;
pub(crate) mod fly_ai;
pub(crate) mod fly_battery;
pub(crate) mod fly_cal;
pub(crate) mod fly_cc;
pub(crate) mod fly_wifi;
mod foreground;
mod glyphs;
mod paint;
mod status;
mod system_actions;

pub(crate) use glyphs::{draw_bang, draw_battery, draw_cc, draw_wifi, draw_wifi_slashed, draw_wired, WINDOWS_LOGO};
pub(crate) use status::{dock_net, net, net_now, power, Net};
pub(crate) use system_actions::{key, login_command, matches_login, startup_flag};

use app_menu::AppMenu;
use appbar::TIMER_EDGE;
use foreground::AppNames;
use status::{clock_text, read_net, watch_net};

use std::time::Duration;

#[cfg(test)]
use tiny_skia::Color;
use tiny_skia::{FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, TrackMouseEvent, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Surface};
use crate::shell::{self, Shell};
use crate::{push, Ev};

const H: f64 = 30.0;
const FONT_PX: f64 = 13.75;
const GLYPH_PX: f64 = 15.0;
const PAD_X: f64 = 9.5; // inside each button
const GAP: f64 = 1.0; // between buttons
const SIDE: f64 = 10.0; // from the screen edges
const CB_APPBAR: u32 = WM_APP + 21;

const TIMER_TICK: usize = 1;
const TIMER_DISPLAY: usize = 2;
/// a new wallpaper has faded in: read the desktop again
const TIMER_WALLPAPER: usize = 3;
/// the solid-menu-bar crossfade (about 150 ms of 16 ms steps)
const TIMER_SOLID: usize = 4;
const SOLID_STEP: f32 = 16.0 / 150.0;
const WM_MOUSELEAVE: u32 = 0x02A3;

const VK_CONTROL: u8 = 0x11;
const VK_SHIFT: u8 = 0x10;
const VK_LWIN: u8 = 0x5B;
const VK_F11: u8 = 0x7A;

pub enum BarEv {
    Wheel(i32, i16),

    Move(i32, i32),
    Down(i32),
    Leave,
    Up(i32),
    RightUp(i32),
    Timer(usize),
    AppBar(usize),
    Display,
    Wallpaper,
}

/// What the bar asks the app to do.
pub enum BarAct {
    Overview,
    Quit,

    ToggleAutoHide,
    Fullscreen,

    /// open (or close, if it is the open one) a menu bar extra under the item spanning these screen px
    Flyout(Extra, i32),
    OpenSettings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarOpt {
    BatteryPercent,
    AiUsage,
    TrayIcons,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Extra {
    Tray,
    Ai,
    Battery,
    Wifi,
    ControlCenter,
    Calendar,
    Notifications,
    Settings,
    Launchpad,
    Spotlight,
}

impl Extra {
    /// A panel of its own in the middle of the screen, not a drop-down under its menu bar item.
    pub fn centred(self) -> bool {
        matches!(self, Extra::Settings | Extra::Launchpad | Extra::Spotlight)
    }

    /// A window of its own (traffic lights, stays open, can be dragged), not a drop-down.
    pub fn is_window(self) -> bool {
        self == Extra::Settings
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Logo,
    App,
    Menu(&'static str),
    Chevron,
    Ai,
    Battery,
    Net,
    Apps,
    Search,
    Cc,
    Clock,
    Notices,
}

const TIMER_LIGHT: usize = 5;
#[derive(Default)]
struct BarLight {
    base: Option<Pixmap>,
    capsule: Option<(f32, f32)>,
    pointer: (f32, f32),
    down: bool,
    ticking: bool,
}

struct Slot {
    item: Item,
    x: f64, // DIPs, button left
    w: f64, // button width (with padding)
}

// ------------------------------------------------------------------ window

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let x = (l.0 & 0xFFFF) as i16 as i32;
    match msg {
        WM_MOUSEWHEEL => {
            let mut pt = POINT { x, y: 0 };
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(h, &mut pt);
            }
            push(Ev::Bar(BarEv::Wheel(pt.x, (w.0 >> 16) as i16)));
        }
        WM_MOUSEMOVE => push(Ev::Bar(BarEv::Move(x, (l.0 >> 16) as i16 as i32))),
        WM_LBUTTONDOWN => push(Ev::Bar(BarEv::Down(x))),
        WM_MOUSELEAVE => push(Ev::Bar(BarEv::Leave)),
        WM_LBUTTONUP => push(Ev::Bar(BarEv::Up(x))),
        WM_RBUTTONUP => push(Ev::Bar(BarEv::RightUp(x))),
        WM_TIMER => push(Ev::Bar(BarEv::Timer(w.0))),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_DISPLAYCHANGE => push(Ev::Bar(BarEv::Display)),
        WM_POWERBROADCAST if matches!(w.0, 7 | 18) => {
            push(Ev::Bar(BarEv::Display));
            return LRESULT(1);
        }
        WM_SETTINGCHANGE if w.0 == SPI_SETDESKWALLPAPER.0 as usize => push(Ev::Bar(BarEv::Wallpaper)),
        WM_DPICHANGED => {
            push(Ev::Bar(BarEv::Display));
            return LRESULT(0); // we place ourselves
        }
        CB_APPBAR => push(Ev::Bar(BarEv::AppBar(w.0))),

        _ => {}
    }
    DefWindowProcW(h, msg, w, l)
}

pub(crate) fn try_create_window() -> windows::core::Result<HWND> {
    use crate::platform::window::{layered, LayerKind};
    // SAFETY: 类名、标题和窗口过程均为静态，窗口过程在初始化期间只投递事件。
    unsafe { layered(w!("MacDockMenuBar"), w!("Menu Bar"), Some(wndproc), LayerKind::Pointer) }
}

#[cfg(test)]
pub(crate) fn create_window() -> HWND {
    try_create_window().expect("MacDockMenuBar test host")
}

// ------------------------------------------------------------------ the bar

pub struct MenuBar {
    pub hwnd: HWND,
    shell: Shell,
    dpi: f64,
    screen_w: f64,
    screen_h: f64,
    appbar: bool,
    reserved: Option<crate::taskbar::Reservation>,
    hidden: bool,
    auto_hide: bool,
    // 窗口侵入保留区时临时让出边缘，不修改设置或撤销 AppBar。
    yielding: bool,
    overlaps: bool,
    frost: Option<Pixmap>,
    seconds: bool,
    suppressed: bool,
    last_inside: std::time::Instant,
    /// 用户选择在非独占全屏时保留顶栏。
    over_app: bool,
    tray: bool,
    ai: bool,
    battery_pct: bool,
    ai_gen: u64,

    ai_pct: Option<f64>,
    ai_available: bool,
    ai_active: bool,
    surface: Option<Surface>,
    dark_text: bool, // the wallpaper behind the bar is bright, so the content is drawn black
    slots: Vec<Slot>,
    hover: Option<usize>,
    light: BarLight,
    open: Option<usize>, // its menu or flyout is up
    target: HWND,        // the last foreground window that isn't ours
    app_name: String,
    profile: AppMenu,
    target_pid: u32,
    names: AppNames,
    clock: String,

    battery: Option<(u8, bool, bool)>,
    net: Net,
    tracking: bool,
    dirty: bool,
    pub auto_hide_dock: bool,
    pub dock_hidden: bool,
    pub effect: usize,
    solid_opt: bool,     // Settings: go solid while a maximized window is under the bar
    covered: bool,       // such a window is under the bar now
    solid_mix: f32,      // 0 = the usual bar, 1 = solid; crossfades to `covered`
    solid_dark: bool,    // the colour the solid bar takes: dark in Windows dark mode
    reduce_motion: bool, // snap instead of crossfading
}

impl MenuBar {
    pub fn new(hwnd: HWND, tray: bool, ai: bool, battery_pct: bool) -> MenuBar {
        let (sw, sh, dpi) = crate::dock::primary_screen();
        let b = power();
        let n = read_net();
        watch_net();
        MenuBar {
            hwnd,
            shell: Shell::default(),
            dpi,
            screen_w: sw,
            screen_h: sh,
            appbar: false,
            reserved: None,
            hidden: false,
            auto_hide: false,
            yielding: false,
            overlaps: false,
            frost: None,
            seconds: false,
            suppressed: false,
            last_inside: std::time::Instant::now(),
            over_app: false,
            tray,
            battery_pct,
            ai,
            ai_gen: u64::MAX,
            ai_pct: None,
            ai_available: false,
            ai_active: false,
            surface: None,
            dark_text: false,
            slots: Vec::new(),
            light: BarLight::default(),
            hover: None,
            open: None,
            target: HWND::default(),
            profile: AppMenu::Generic,
            target_pid: 0,
            app_name: "File Explorer".into(),
            names: AppNames::default(),
            clock: clock_text(false),
            battery: b,
            net: n,
            tracking: false,
            dirty: true,
            auto_hide_dock: false,
            dock_hidden: false,
            effect: 0,
            solid_opt: false,
            covered: false,
            solid_mix: 0.0,
            solid_dark: false,
            reduce_motion: false,
        }
    }

    pub fn start(&mut self) {
        self.load_frost();
        self.hidden = true;
        self.sync_visibility();
        self.place();
        self.on_foreground(unsafe { GetForegroundWindow() });
        self.render();
    }

    pub fn shutdown(&mut self) {
        self.unreserve();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn px(&self, v: f64) -> i32 {
        (v * self.dpi).round() as i32
    }

    /// 在显示窗口之前一次提交背景和显隐策略，避免先露出上一帧的底色。
    pub(crate) fn apply_context(&mut self, suppressed: bool, overlay: bool, overlaps: bool, yielding: bool) -> bool {
        let entering = self.over_app != overlay;
        let sync = self.suppressed != suppressed || (self.yielding != yielding && !self.auto_hide);
        self.dirty |= entering || self.overlaps != overlaps;
        self.over_app = overlay;
        self.overlaps = overlaps;
        self.yielding = yielding;
        self.suppressed = suppressed;
        if sync {
            self.sync_visibility();
        }
        self.render();
        entering
    }

    /// Clock every second; battery too; the network every 5 s.
    fn tick(&mut self) {
        // The compositor owns the last presented frame. Recreate staging on demand.
        if !self.tracking && self.open.is_none() && !self.light.ticking && !self.dirty {
            self.surface = None;
        }
        let c = clock_text(self.seconds);
        if c != self.clock {
            self.clock = c;
            self.dirty = true;
        }

        let b = power();
        if b != self.battery {
            self.battery = b;
            self.dirty = true;
        }
        if self.ai {
            self.read_ai();
        }
        if let Some(n) = net_now().filter(|n| *n != self.net) {
            self.net = n;
            self.dirty = true;
        }
    }

    /// Pick up a new AI usage summary: ring = the limit closest to running out, text = burn rate while busy.
    fn read_ai(&mut self) {
        let g = crate::ai_usage::generation();
        if g == self.ai_gen {
            return;
        }
        self.ai_gen = g;
        let Some(s) = crate::ai_usage::summary() else { return };
        let rate = s.active_rate();
        let pct = s.worst_pct();

        let available = s.providers().next().is_some();
        if pct != self.ai_pct || available != self.ai_available || rate.is_some() != self.ai_active {
            self.ai_pct = pct;
            self.ai_available = available;
            self.ai_active = rate.is_some();
            self.dirty = true;
        }
    }

    pub fn handle(&mut self, e: BarEv) -> Option<BarAct> {
        match e {
            BarEv::Down(x) => {
                if self.light_slot(self.slot_at(x)).is_some() {
                    self.light.down = true;
                    self.hover = self.slot_at(x);
                    self.paint_light();
                }
            }
            BarEv::Move(x, y) => {
                if !self.tracking {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                    self.tracking = true;
                }
                let h = self.slot_at(x);
                let left = self.light_slot(h).is_some();
                let was_left = self.light_slot(self.hover).is_some();
                if h != self.hover && (!left || !was_left) {
                    self.dirty = true;
                }
                self.hover = h;
                if left {
                    self.light.pointer = (x as f32 / self.dpi as f32, y as f32 / self.dpi as f32);
                    if !self.light.ticking {
                        self.light.ticking = unsafe { SetTimer(self.hwnd, TIMER_LIGHT, 12, None) != 0 };
                        if !self.light.ticking {
                            self.dirty = true;
                        }
                    }
                } else {
                    self.end_light();
                }
            }
            BarEv::Timer(TIMER_LIGHT) => self.paint_light(),
            BarEv::Leave => {
                self.end_light();
                self.tracking = false;
                if self.hover.is_some() {
                    self.hover = None;
                    self.dirty = true;
                }
            }
            BarEv::Up(x) => {
                self.light.down = false;
                // A new app's foreground notification may still be queued.
                // Resolve the real target before the logo popup takes focus.
                if self.slot_at(x).is_some_and(|i| matches!(self.slots[i].item, Item::Logo)) {
                    let fg = unsafe { GetForegroundWindow() };
                    if fg != self.target {
                        self.on_foreground(fg);
                    }
                }
                let i = self.slot_at(x)?;
                return self.click(i);
            }
            BarEv::Wheel(x, d) => {
                if matches!(self.slots[self.slot_at(x)?].item, Item::Cc) {
                    crate::sysctl::wheel_volume(d);
                }
            }
            BarEv::RightUp(x) => {
                let i = self.slot_at(x)?;
                match self.slots[i].item {
                    Item::Cc => shell::launch("ms-settings:sound"),
                    Item::Battery => shell::launch("ms-settings:batterysaver"),
                    Item::Net => shell::launch("ms-settings:network-wifi"),
                    _ => {}
                }
            }
            BarEv::Timer(TIMER_EDGE) => {
                self.poll_edge();
                return None;
            }
            BarEv::Timer(TIMER_TICK) => self.tick(),
            BarEv::Timer(TIMER_DISPLAY) => {
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_DISPLAY);
                }
                self.place();
            }
            BarEv::Timer(TIMER_WALLPAPER) => {
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_WALLPAPER);
                }
                crate::gfx::forget_desktop();
                crate::flyout::forget_backdrop();
                self.load_frost();
            }
            BarEv::Timer(TIMER_SOLID) => self.step_solid(),
            BarEv::Timer(_) => {}
            BarEv::Display => unsafe {
                // let Windows settle (several messages arrive per change), then refit once
                SetTimer(self.hwnd, TIMER_DISPLAY, 400, None);
            },
            BarEv::AppBar(1 /* ABN_POSCHANGED */) => self.reserve(),
            BarEv::AppBar(2 /* ABN_FULLSCREENAPP */) => return Some(BarAct::Fullscreen),
            BarEv::AppBar(_) => {}

            BarEv::Wallpaper => {
                crate::gfx::forget_desktop();
                crate::flyout::forget_backdrop();
                self.load_frost();
                unsafe { SetTimer(self.hwnd, TIMER_WALLPAPER, 3500, None) };
                self.render();
            }
        }
        self.render();
        None
    }

    /// Settings: the solid mode is on or off. Off, a bar that is solid right now goes back to the usual look.
    pub fn set_solid_option(&mut self, on: bool) {
        self.solid_opt = on;
        if !on {
            self.set_covered(false);
            self.render();
        }
    }

    /// Settings: Reduce motion snaps the solid bar instead of crossfading it.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.reduce_motion = on;
    }

    // 实色模式需检查小窗口下方的覆盖者，与全屏共用遍历。
    pub(crate) fn coverage_height(&self) -> Option<i32> {
        self.solid_opt.then(|| self.px(H))
    }
    pub fn poll_covered(&mut self, under_bar: bool) {
        if !self.solid_opt {
            return;
        }
        // 真全屏的对比底与普通窗口实色设置独立。
        let covered = !self.over_app && under_bar;
        self.set_covered(covered);
        self.render();
    }

    fn set_covered(&mut self, on: bool) {
        if on == self.covered {
            return;
        }
        self.covered = on;
        if on {
            self.solid_dark = crate::sysctl::system_dark();
        }
        // 隐藏期间只更新下一帧的目标，避免触边时带出旧状态。
        if self.hidden || self.reduce_motion || unsafe { SetTimer(self.hwnd, TIMER_SOLID, 16, None) } == 0 {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_SOLID);
            }
            self.solid_mix = if on { 1.0 } else { 0.0 };
            self.dirty = true;
        }
    }

    /// One frame of the crossfade; the timer stops once the bar has reached its state.
    fn step_solid(&mut self) {
        let target = if self.covered { 1.0 } else { 0.0 };
        self.solid_mix = if self.solid_mix < target {
            (self.solid_mix + SOLID_STEP).min(target)
        } else {
            (self.solid_mix - SOLID_STEP).max(target)
        };
        self.dirty = true;
        if self.solid_mix == target {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_SOLID);
            }
        }
    }

    /// Draw again from scratch (the interface language changed).
    pub fn redraw(&mut self) {
        self.dirty = true;
        self.render();
    }

    /// A menu bar option changed in the Settings panel.
    pub fn set_option(&mut self, o: BarOpt, on: bool) {
        let f = match o {
            BarOpt::BatteryPercent => &mut self.battery_pct,
            BarOpt::AiUsage => &mut self.ai,
            BarOpt::TrayIcons => &mut self.tray,
        };
        if *f == on {
            return;
        }
        *f = on;
        if o == BarOpt::AiUsage && on {
            self.ai_gen = u64::MAX;
        }
        self.dirty = true;
        self.render();
    }

    /// The extra under this item has closed (or opened): keep its button lit while it is up.
    pub fn set_open_extra(&mut self, e: Option<Extra>) {
        let want = e.and_then(|e| {
            self.slots.iter().position(|s| {
                matches!(
                    (s.item, e),
                    (Item::Chevron, Extra::Tray)
                        | (Item::Ai, Extra::Ai)
                        | (Item::Battery, Extra::Battery)
                        | (Item::Net, Extra::Wifi)
                        | (Item::Cc, Extra::ControlCenter)
                        | (Item::Clock, Extra::Calendar)
                        | (Item::Notices, Extra::Notifications)
                        | (Item::Apps, Extra::Launchpad)
                        | (Item::Search, Extra::Spotlight)
                )
            })
        });
        if want != self.open {
            self.open = want;
            self.dirty = true;
            self.render();
        }
    }

    /// Screen px span of an extra's button, for placing its flyout.
    pub fn extra_span(&self, e: Extra) -> Option<(i32, i32)> {
        let item = match e {
            Extra::Tray => Item::Chevron,
            Extra::Ai => Item::Ai,
            Extra::Battery => Item::Battery,
            Extra::Wifi => Item::Net,
            Extra::ControlCenter => Item::Cc,
            Extra::Calendar => Item::Clock,
            Extra::Notifications => Item::Notices,
            Extra::Settings => Item::Logo,
            Extra::Launchpad => Item::Apps,
            Extra::Spotlight => Item::Search,
        };
        self.slots.iter().find(|s| s.item == item).map(|s| (self.px(s.x), self.px(s.x + s.w)))
    }

    pub fn dpi(&self) -> f64 {
        self.dpi
    }

    pub fn bottom_px(&self) -> i32 {
        self.px(H)
    }

    fn slot_at(&self, x_px: i32) -> Option<usize> {
        let x = x_px as f64 / self.dpi;
        self.slots.iter().position(|s| x >= s.x - GAP && x < s.x + s.w + GAP)
    }

    fn click(&mut self, i: usize) -> Option<BarAct> {
        let s = &self.slots[i];
        let r = self.px(s.x + s.w);
        match s.item {
            Item::Logo | Item::App | Item::Menu(_) => return self.show_menu(i),
            Item::Chevron => return Some(BarAct::Flyout(Extra::Tray, r)),
            Item::Ai => return Some(BarAct::Flyout(Extra::Ai, r)),
            Item::Battery => return Some(BarAct::Flyout(Extra::Battery, r)),
            Item::Net => return Some(BarAct::Flyout(Extra::Wifi, r)),
            Item::Cc => return Some(BarAct::Flyout(Extra::ControlCenter, r)),
            Item::Search => return Some(BarAct::Flyout(Extra::Spotlight, r)),
            Item::Apps => return Some(BarAct::Flyout(Extra::Launchpad, r)),
            Item::Clock => return Some(BarAct::Flyout(Extra::Calendar, r)),
            Item::Notices => return Some(BarAct::Flyout(Extra::Notifications, r)),
        }
    }
}

#[test]
#[ignore = "private desktop, no work area reservation"]
fn auto_bar_live() {
    let mut b = MenuBar::new(create_window(), false, false, false);
    b.appearance(true, true, false);
    b.start();
    assert!(b.hidden && !b.appbar);
    let edge = POINT { x: 10, y: 0 };
    let away = POINT { x: 10, y: 300 };
    b.pointer_at(edge);
    assert!(!b.hidden && !b.appbar && unsafe { IsWindowVisible(b.hwnd).as_bool() });
    assert!(b.clock.matches(':').count() >= 2);
    b.pointer_at(away);
    assert!(!b.hidden);
    b.open = Some(0);
    b.last_inside -= std::time::Duration::from_secs(1);
    b.pointer_at(away);
    assert!(!b.hidden);
    b.open = None;
    b.last_inside -= std::time::Duration::from_secs(1);
    b.pointer_at(away);
    assert!(b.hidden && !unsafe { IsWindowVisible(b.hwnd).as_bool() });
    b.set_hidden(true);
    b.pointer_at(edge);
    assert!(b.hidden);
    b.set_hidden(false);
    b.pointer_at(edge);
    assert!(!b.hidden && !b.appbar);
    // 测试在私有桌面上执行，只操作夹具自己的非激活窗口，不向 Explorer 登记。
    let pixel = |bar: &mut MenuBar| bar.surface.as_mut().unwrap().pixmap().pixels_mut()[0];
    b.apply_context(false, false, false, false);
    assert!(pixel(&mut b).alpha() < 128, "desktop should remain transparent");
    let mut wallpaper = Pixmap::new(32, 2).unwrap();
    wallpaper.fill(Color::from_rgba8(76, 81, 140, 255));
    b.frost = Some(wallpaper);
    b.apply_context(false, false, true, false);
    assert_eq!(pixel(&mut b).alpha(), 255);
    // 自动隐藏时即使前台变成全屏，壁纸底色和悬停胶囊也要使用同一套对比度。
    b.dark_text = true;
    b.hover = Some(0);
    b.redraw();
    let hovered = b.surface.as_mut().unwrap().bytes().to_vec();
    b.apply_context(false, true, true, false);
    assert!(pixel(&mut b).alpha() == 255 && pixel(&mut b).blue() > 100);
    assert!(b.surface.as_mut().unwrap().bytes() == hovered, "hover tint changed in auto-hide fullscreen");
    b.hover = None;
    b.apply_context(false, false, true, false);
    b.solid_mix = 0.25;
    b.redraw();
    assert_eq!(pixel(&mut b).alpha(), 255, "title must not bleed through");
    b.solid_mix = 0.0;
    b.auto_hide = false;
    b.apply_context(false, false, true, true);
    assert!(b.hidden && !b.suppressed);
    b.pointer_at(edge);
    assert!(!b.hidden && pixel(&mut b).alpha() == 255);
    b.apply_context(true, false, true, false);
    b.pointer_at(edge);
    assert!(b.hidden);
    b.apply_context(false, false, false, false);
    assert!(!b.hidden && pixel(&mut b).alpha() < 128);
    b.shutdown();
}
