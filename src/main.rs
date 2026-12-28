//! MacDock in Rust: dock (and, as the port goes on, menu bar and genie) on plain Win32. Every window's
//! procedure only queues events; the App below handles them and runs one frame loop paced by DwmFlush
//! that sleeps in GetMessage once nothing moves.

#![windows_subsystem = "windows"]
// the json! in config.rs writes out the whole config object: one more key than the default limit allows
#![recursion_limit = "256"]

mod update;
mod backdrop;
mod badges;
mod compat;
mod config;
mod display;
mod dock;
mod dock_snow;
mod dropfiles;
mod fan;
mod ai_usage;
mod apps;
mod spotlight;
mod claude_oauth;
mod fly_ai;
mod fly_battery;
mod fly_cal;
mod fly_cc;
mod music;
mod fly_settings;
mod fly_tray;
mod launchpad;
mod fly_wifi;
mod flyout;
mod genie;
mod i18n;
mod icon_adjustments;
mod genie_gpu;
mod gfx;
mod menu;
mod menubar;
mod picker;
mod power;
mod shell;
mod snow;
mod switcher;
mod overview;
mod desktop_slide;
mod stage;
mod spaces;
mod support;
mod sysctl;
mod taskbar;
mod tile;
mod tray;

mod widget_cfg;
mod widget_data;
mod widgets;
mod wechat;
mod fly_widgets;
mod hang;
mod winkey;
#[cfg(test)]
mod switcher_probe;
mod notes;
mod pins;
mod app_alias;
mod wireless;

use std::cell::RefCell;

use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

use config::Config;
use dock::{Act, Dock, DockEv};

pub enum Ev {
    WinApps,
    Quick(HWND,u32,usize),
    Dock(HWND, DockEv),
    Genie(genie::GenieEv),
    Bar(menubar::BarEv),
    /// the flyout window it came from (a closing one still sends a deactivate)
    Fly(isize, flyout::FlyEv),
    Stage(HWND,u32,usize,Option<POINT>),
    Foreground(isize),
    MinimizeStart(isize),
    MoveSizeEnd(isize),
    Settings(fly_settings::Change),
    OverviewPick(HWND,u32),
    StageTap(i32,i32,bool),
    DesktopMenu(i32,i32),
    /// Alt+Space
    Spotlight,
    Notices,
}

thread_local! {
    static EVENTS: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
}

/// Which kind of event, for hang.log: 1 Dock .. 9 Spotlight.
fn ev_kind(e: &Ev) -> u32 {
    match e {
        Ev::Dock(..) => 1,
        Ev::Genie(_) => 2,
        Ev::Bar(_) => 3,
        Ev::Fly(..) => 4,
        Ev::StageTap(..)|Ev::Stage(..)=>13,
        Ev::Foreground(_) => 5,
        Ev::MinimizeStart(_) => 6,
        Ev::MoveSizeEnd(_) => 7,
        Ev::Settings(_) => 8,
        Ev::Quick(..) => 14,
        Ev::Spotlight | Ev::WinApps => 9,
        Ev::Notices=>11,
        Ev::DesktopMenu(..)=>12,
        Ev::OverviewPick(..) => 10,
    }
}

pub fn push(e: Ev) {
    EVENTS.with(|q| q.borrow_mut().push(e));
}

/// Our windows must never take focus from the user's app; a menu may have lifted the flag.
pub fn ensure_no_activate(h: HWND) {
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        if ex & WS_EX_NOACTIVATE.0 as isize == 0 {
            SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
        }
    }
}

const EVENT_SYSTEM_FOREGROUND: u32 = 3;
const EVENT_SYSTEM_MOVESIZEEND: u32 = 0xB;
const EVENT_SYSTEM_MINIMIZESTART: u32 = 0x16;
const WINEVENT_SKIPOWNPROCESS: u32 = 2;

// The Dock and its out-of-context WinEvent hook share the UI thread.
// Win+D raises a burst of MINIMIZESTART events, one for every visible window.
// Timestamp at the hook boundary so a queued event cannot start a late genie.
thread_local! {
    static SHOW_DESKTOP: std::cell::Cell<Option<(u32,std::time::Instant)>> = const { std::cell::Cell::new(None) };
}

fn toggle_desktop() {desktop_slide::toggle();}

fn system_desktop() {
    unsafe {
        let restore=is_desktop(GetForegroundWindow()) && (desktop_raised() || SHOW_DESKTOP.get().is_some());
        let tick=windows::Win32::System::SystemInformation::GetTickCount();
        SHOW_DESKTOP.set((!restore).then(|| (tick,std::time::Instant::now())));
    }
    menubar::key(&[0x5b,b'D']);
}

fn desktop_event(start:u32,event:u32,desktop:bool)->bool {
    let elapsed=event.wrapping_sub(start);
    elapsed<=120 || (elapsed<=750 && desktop)
}

#[test]
fn desktop_minimizes_have_a_bounded_window() {
    assert!(desktop_event(u32::MAX-20,12,false));
    assert!(desktop_event(100,490,true));
    assert!(!desktop_event(100,490,false));
    assert!(!desktop_event(100,99,true));
    assert!(!desktop_event(100,870,true));
}

unsafe extern "system" fn on_win_event(_: HWINEVENTHOOK, ev: u32, h: HWND, obj: i32, _: i32, _: u32, event_time: u32) {
    if obj != 0 || h.0.is_null() {
        return;
    }
    match ev {
        EVENT_SYSTEM_FOREGROUND => push(Ev::Foreground(h.0 as isize)),
        EVENT_SYSTEM_MINIMIZESTART => {
            // The stage may have released its marker before the queued event is drained.
            if stage::parked(h) {return;}
            if let Some((tick,at))=SHOW_DESKTOP.get() {
                if at.elapsed().as_secs()>=3 { SHOW_DESKTOP.set(None); }
                else if desktop_event(tick,event_time,is_desktop(GetForegroundWindow()))
                    || (at.elapsed().as_millis()<1100 && desktop_slide::participant(h)) { return; }
            }
            push(Ev::MinimizeStart(h.0 as isize));
        }
        EVENT_SYSTEM_MOVESIZEEND => push(Ev::MoveSizeEnd(h.0 as isize)),
        _ => {}
    }
}

struct App {
    dock: Dock,
    secondary: Vec<Dock>,
    genie: Option<genie::Genie>,
    bar: Option<menubar::MenuBar>,
    fly: Option<flyout::Flyout>,
    /// the Settings window, which lives beside the drop-down flyouts
    win: Option<flyout::Flyout>,
    /// the window in win is Edit Widgets, not Settings
    win_widgets: bool,
    fullscreen: bool,
    /// the full-screen window found at the last look (see fullscreen_window)
    fs_window: Option<isize>,
    /// the menu bar is out of the way for a full-screen app (it stays up over one with MenuBarFullscreen)
    bar_away: bool,
    explorer_pid: Option<u32>,
    /// menu bar, widgets, Alt+Tab, Claude login as this process started them (changing them needs a restart)
    started: [bool; 4],
    desktop_pending: bool,
}

impl App {
    fn awake(&self) -> bool {
        self.dock.awake || desktop_slide::active() || overview::awake() || overview::opening()
            || self.secondary.iter().any(|d| d.awake)
            || self.genie.as_ref().is_some_and(|g| g.busy())
            || self.fly.as_ref().is_some_and(|f| f.animating())
            || self.win.as_ref().is_some_and(|f| f.animating())
    }

    /// The dock icon a window belongs to, in screen pixels.
    fn icon_for(&mut self, h: HWND, source: Option<HWND>) -> (genie::R, genie::Pour) {
        use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
        let mon = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
        let dock = self.secondary.iter_mut().find(|d| source.map_or(d.display.id == mon, |src| d.hwnd == src)).unwrap_or(&mut self.dock);
        let pour = dock.pour();
        let (x, y, w, hh) = dock.icon_rect_for(h);
        let d = dock.dpi;
        (genie::R { x: x * d, y: y * d, w: w * d, h: hh * d }, pour)
    }

    /// Show desktop (Win+D, the three-finger swipe down) lifts the desktop window into the topmost band,
    /// above topmost windows that were lower in it: dock, menu bar and widgets vanish and only the wallpaper
    /// is left. Put ours back on top of it while the desktop is up, and the widgets back down after.
    fn keep_over_desktop(&mut self, fg: HWND) {
        // Explorer can announce Progman before it has actually moved above
        // the widgets. Rely on the explicit command during that transition.
        let desktop=is_desktop(fg);
        let requested=SHOW_DESKTOP.get().is_some_and(|(_,at)| at.elapsed().as_millis()<1200);
        let up = desktop && (requested || desktop_raised());
        if !desktop && !requested { SHOW_DESKTOP.set(None); }
        unsafe {
            if up {
                let f = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                for d in std::iter::once(&self.dock).chain(&self.secondary) {
                    let _ = SetWindowPos(d.hwnd, HWND_TOPMOST, 0, 0, 0, 0, f);
                }
                if let Some(b) = self.bar.as_ref() {
                    let _ = SetWindowPos(b.hwnd, HWND_TOPMOST, 0, 0, 0, 0, f);
                }
            }
        }
        widgets::set_raised(up);
    }

    /// Returns false to quit.
    fn act(&mut self, a: Act, source: HWND) -> bool {
        match a {
            Act::DockClick { front, wins, active } => {
                if !active && stage::activate_parked(front){return true;}
                if self.genie.as_mut().is_some_and(|g| g.reverse_click(&wins)) {
                    return true;
                }
                let action = if active {
                    // Explicit window cycling has already been handled by Dock::click.
                    let mut open=Vec::new();
                    for h in wins {
                        if !open.contains(&h) && unsafe{IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool()} {open.push(h);}
                    }
                    if !open.contains(&front){return true;}
                    genie::remember_hidden(&open);
                    Act::Minimize { fg: front, wins: open }
                } else {
                    let hidden = genie::take_hidden(&wins);
                    if let Some(&first) = hidden.first() {
                        return self.act(Act::Restore { front: first, minimized: hidden }, source);
                    }
                    if let Some(&visible) = wins.iter().find(|&&h| !unsafe { IsIconic(h) }.as_bool()) {
                        shell::activate(visible);
                        return true;
                    }
                    let minimized: Vec<_> = wins.into_iter().filter(|&h| unsafe { IsIconic(h).as_bool() }).collect();
                    if minimized.is_empty() {
                        shell::activate(front);
                        return true;
                    }
                    Act::Restore { front, minimized }
                };
                return self.act(action, source);
            }
            Act::Quit => return false,
            Act::RecallWeChat(session) => {
                if !session.restore() {
                    self.close_flyout();
                    let right = unsafe { GetSystemMetrics(SM_CXSCREEN) } - 10;
                    let top = self.bar.as_ref().map_or(8, |b| b.bottom_px());
                    let content = Box::new(fly_tray::TrayFly::for_wechat(session));
                    self.fly = Some(flyout::Flyout::open(menubar::Extra::Tray, content, right, top, self.dock.dpi));
                }
            }
            Act::DockPanel(kind,bottom)=>self.panel_at(kind,0,Some(bottom)),
            Act::OpenSettings => self.open_settings(),
            Act::OpenLaunchpad => self.open_launchpad(),
            Act::Fullscreen => self.update_fullscreen(),
            Act::Minimize { fg, wins } => {
                let (icon, pour) = self.icon_for(fg, Some(source));
                match self.genie.as_mut() {
                    Some(g) => g.minimize_from_dock(fg, wins, icon, pour),
                    None => genie::minimize_all(&wins),
                }
            }
            Act::Restore { front, minimized } => {
                let (icon, pour) = self.icon_for(front, Some(source));
                match self.genie.as_mut() {
                    Some(g) => g.restore(front, minimized, icon, pour),
                    None => genie::restore_async(front, minimized),
                }
            }
        }
        true
    }

    fn update_fullscreen(&mut self) {
        let primary_mon = display::Display::primary().rect;
        let last = self.fs_window.map(|h| HWND(h as *mut _));
        let primary_fs = fullscreen_on_monitor(primary_mon, last);
        let dock_mon = self.dock.display.rect;
        let dock_fs = if dock_mon == primary_mon {
            primary_fs
        } else {
            fullscreen_on_monitor(dock_mon, last)
        };
        let mut active_fs = dock_fs.or(primary_fs);
        let mut full_rect = dock_fs.map(|_| dock_mon);
        // each dock steps aside for a full-screen app on its own screen (and can be brought up over it from
        // that screen's bottom edge: Dock::set_fullscreen)
        for d in &mut self.secondary {
            let sec_fs = fullscreen_on_monitor(d.display.rect, last);
            d.set_fullscreen(sec_fs.is_some());
            if full_rect.is_none() && sec_fs.is_some() {
                full_rect = Some(d.display.rect);
                active_fs = sec_fs;
            }
        }
        self.fs_window = active_fs.map(|h| h.0 as isize);
        stage::fullscreen(full_rect);
        let on = dock_fs.is_some();
        self.dock.set_fullscreen(on);
        if on != self.fullscreen {
            self.fullscreen = on;
            if let Some(g) = self.genie.as_mut() {
                g.pause(on); // game mode: nothing of ours in the input path
            }
            snow::pause(on);
            widgets::pause(on);
            if !on {
                taskbar::keep_hidden(); // Explorer re-shows it as the fullscreen app leaves
            }
        }
        // The menu bar lives on the primary monitor and stays up over a full-screen window only when
        // MenuBarFullscreen is enabled (except exclusive full screen, which always hides it).
        let bar_on = primary_fs.is_some();
        let bar_away = bar_on && (!self.dock.cfg.menu_bar_fullscreen || shell::exclusive_fullscreen());
        if bar_away != self.bar_away {
            self.bar_away = bar_away;
            ai_usage::set_paused(bar_away); // its numbers are only shown in the bar
            if let Some(b) = self.bar.as_mut() {
                b.set_hidden(bar_away);
            }
        }
        if let Some(b) = self.bar.as_mut() {
            b.set_over_app(bar_on && !bar_away);
            if bar_on && !bar_away {
                // a full-screen window can be topmost itself (a player kept on top): the bar goes above it
                unsafe {
                    let _ = SetWindowPos(b.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
            } else if !bar_on && !bar_away {
                align_top_appbar_window(primary_mon);
            }
        }
        // the same refresh asks whether a maximized window sits under the bar (its solid mode, if on)
        if let Some(b) = self.bar.as_mut() {
            b.poll_covered();
        }
    }

    fn close_flyout(&mut self) {
        if let Some(mut f) = self.fly.take() {
            f.close();
        }
        if let Some(b) = self.bar.as_mut() {
            b.set_open_extra(None);
        }
    }

    /// Open a menu bar extra under the item ending at `right_px`, or close it if it is the one open.
    fn toggle_flyout(&mut self, kind: menubar::Extra, right_px: i32) {
        self.panel_at(kind,right_px,None);
    }
    fn panel_at(&mut self,kind:menubar::Extra,right_px:i32,bottom:Option<i32>){
        let same = self.fly.as_ref().is_some_and(|f| f.kind == kind);
        if same {
            if let Some(f)=&self.fly {f.restore_focus();}
            self.close_flyout();
            return;
        }
        let origin=self.fly.as_ref().and_then(|f|f.active_origin());
        if let Some(mut f)=self.fly.take() { f.close(); }
        if kind==menubar::Extra::Settings {
            if let Some(b)=self.bar.as_mut() {b.set_open_extra(None);}
        }
        let content: Box<dyn flyout::Content> = match kind {
            menubar::Extra::Battery => Box::new(fly_battery::BatteryFly::new()),
            menubar::Extra::Wifi => Box::new(fly_wifi::WifiFly::new()),
            menubar::Extra::ControlCenter => Box::new(fly_cc::ControlCenter::new()),
            menubar::Extra::Tray => Box::new(fly_tray::TrayFly::new()),
            menubar::Extra::Ai => Box::new(fly_ai::AiFly::new()),
            menubar::Extra::Notifications =>Box::new(badges::Center::new()),
            menubar::Extra::Calendar => Box::new(fly_cal::CalFly::new()),
            menubar::Extra::Settings => return self.open_settings(),
            menubar::Extra::Launchpad => self.all_apps(),
            menubar::Extra::Spotlight => Box::new(spotlight::Spotlight::new(!self.dock.config().reduce_motion)),
        };
        if let Some(y)=bottom {
            let mut f=flyout::Flyout::above_dock(kind,content,y);
            f.inherit_origin(origin);self.fly=Some(f);return;
        }
        let Some(b) = self.bar.as_mut() else { return };
        b.set_open_extra(Some(kind));
        let top = b.bottom_px() + if kind.centred() { (40.0 * b.dpi()) as i32 } else { 0 };
        let mut f=flyout::Flyout::open(kind, content, right_px, top, b.dpi());
        f.inherit_origin(origin);
        self.fly=Some(f);
    }

    /// The Settings panel, centred near the top of the screen. It stays up until closed with Esc or a click
    /// outside, so the dock can be watched while sliders move.
    fn open_settings(&mut self) {
        if let Some(w) = self.win.as_mut().filter(|_| !self.win_widgets) {
            return w.raise();
        }
        if let Some(mut w) = self.win.take() {
            w.close();
        }
        self.win_widgets = false;
        self.close_flyout();
        let mut s = fly_settings::Settings::new(self.dock.config());
        s.set_started(self.started);
        let (top, dpi) = match self.bar.as_ref() {
            Some(b) => (b.bottom_px() + (40.0 * b.dpi()) as i32, b.dpi()),
            None => ((80.0 * self.dock.dpi) as i32, self.dock.dpi),
        };
        self.win = Some(flyout::Flyout::open(menubar::Extra::Settings, Box::new(s), 0, top, dpi));
    }

    /// Edit Widgets, in the window slot Settings uses (one of the two at a time).
    fn open_widget_editor(&mut self, sel: usize) {
        if let Some(w) = self.win.as_mut().filter(|_| self.win_widgets) {
            return w.raise();
        }
        if let Some(mut w) = self.win.take() {
            w.close();
        }
        self.close_flyout();
        let (top, dpi) = match self.bar.as_ref() {
            Some(b) => (b.bottom_px() + (40.0 * b.dpi()) as i32, b.dpi()),
            None => ((80.0 * self.dock.dpi) as i32, self.dock.dpi),
        };
        let content = Box::new(fly_widgets::EditWidgets::new(sel));
        self.win = Some(flyout::Flyout::open(menubar::Extra::Settings, content, 0, top, dpi));
        self.win_widgets = true;
        widgets::editing(true);
    }

    /// Spotlight from Alt+Space or the menu bar's magnifier (works without the menu bar too).
    fn open_spotlight(&mut self) {
        if self.bar.is_some() {
            return self.toggle_flyout(menubar::Extra::Spotlight, 0);
        }
        // the same key again closes it, as with the menu bar (a Windows key pressed by mistake is one more tap)
        let open = self.fly.as_ref().is_some_and(|f| f.kind == menubar::Extra::Spotlight);
        self.close_flyout();
        if open {
            return;
        }
        let content = Box::new(spotlight::Spotlight::new(!self.dock.config().reduce_motion));
        self.fly = Some(flyout::Flyout::open(menubar::Extra::Spotlight, content, 0, (80.0 * self.dock.dpi) as i32, self.dock.dpi));
    }

    /// Launchpad from the dock's menu (works without the menu bar too).
    fn open_launchpad(&mut self) {
        if self.bar.is_some() {
            return self.toggle_flyout(menubar::Extra::Launchpad, 0);
        }
        self.close_flyout();
        let dpi = self.dock.dpi;
        let content = self.all_apps();
        self.fly = Some(flyout::Flyout::open(menubar::Extra::Launchpad, content, 0, (80.0 * dpi) as i32, dpi));
    }

    /// Every app, in the style picked in Settings: the Apps window (macOS 26) or the full-screen Launchpad.
    fn all_apps(&self) -> Box<dyn flyout::Content> {
        self.apps_style(self.dock.config().launchpad_style=="classic")
    }
    fn apps_style(&self,fullscreen:bool)->Box<dyn flyout::Content>{
        let c=self.dock.config();
        if fullscreen {
            Box::new(launchpad::Launchpad::new(!c.reduce_motion))
        } else {
            Box::new(apps::Apps::new(!c.reduce_motion))
        }
    }

    fn on_settings(&mut self, ch: fly_settings::Change) -> bool {
        use fly_settings::{Change, Key};
        let old = self.dock.config().clone();
        let mut done = true;
        match ch {
            Change::Open => {
                self.open_settings();
                return true;
            }
            Change::EditWidgets(sel) => {
                self.open_widget_editor(sel);
                return true;
            }
            Change::Restart => {
                return !restart();
            }
            Change::ImportPins => {
                let items=pins::taskbar();
                let empty=items.is_empty();
                let count=self.dock.insert_pins(self.dock.cfg.pinned.len(),items);
                let msg=if empty {shell::wide(i18n::t("No readable Windows taskbar pins."))}
                    else if count==0 {shell::wide(i18n::t("All pins already exist or are unavailable."))}
                    else {shell::wide(&format!("{} {count}",i18n::t("New pins added:")))};
                unsafe{MessageBoxW(self.win.as_ref().map(|w|w.hwnd).unwrap_or_default(),windows::core::PCWSTR(msg.as_ptr()),w!("MacDock"),MB_OK);}
            }
            Change::OpenConfig => {
                shell::launch(&config::path());
                return true;
            }
            Change::ResetAnimations => {
                self.dock.update_config(fly_settings::reset_animations);
            }
            Change::Quick(row,owner,anchor) => {
                let editing = !matches!(row,dock::quick::editor::Edit::Trigger);
                dock::quick::edit(&mut self.dock,row,owner,anchor);
                if editing {
                    if let Some(w)=self.win.as_mut().filter(|w|!self.win_widgets && (owner.0.is_null() || w.hwnd==owner)){
                        w.quick_editor(dock::quick::editor_slots(&mut self.dock));
                    }
                }
                self.update_fullscreen();
            }
            Change::ResetAll => {
                dock::quick::disable(&mut self.dock);
                // one change at a time, so each gets the same follow-up as when it is set by hand
                for (k, v) in fly_settings::defaults_differing(self.dock.config()) {
                    self.on_settings(Change::Set(k, v, true));
                }
                return true;
            }
            Change::Set(k, v, d) => {
                if k==Key::Stage && v>=0.5 && self.dock.cfg.quick.trigger!=0 {
                    dock::quick::stage_blocked(self.dock.hwnd);
                    if let Some(win)=self.win.as_mut(){win.sync_settings(&self.dock.cfg);}
                    return true;
                }
                done = d;
                let changed=fly_settings::apply(&mut self.dock.cfg,k,v);
                self.dock.config_dirty=true;
                if done { self.dock.cfg.save(); }
                if old.glass!=self.dock.cfg.glass || old.windows_logo!=self.dock.cfg.windows_logo {
                    gfx::set_material(self.dock.cfg.glass);
                    menubar::WINDOWS_LOGO.store(self.dock.cfg.windows_logo,std::sync::atomic::Ordering::Relaxed);
                    if let Some(b)=self.bar.as_mut(){b.redraw();}
                }
                if done && matches!(k,Key::GlassStyle|Key::Transmission|Key::Blur|Key::Refraction|Key::Highlight|Key::Glow) && self.dock.cfg.desktop_widgets {widgets::reload();}
                if !changed && !done {
                    return true;
                }
                let c = self.dock.config().clone();
                match k {
                    Key::StageSidebar => stage::set_sidebar(c.stage_sidebar),
                    Key::Stage => {
                        if c.stage_manager!=stage::enabled(){stage::toggle();}
                        if c.stage_manager!=stage::enabled(){self.dock.update_config(|cfg|cfg.stage_manager=stage::enabled());}
                        self.update_fullscreen();
                    }
                    Key::UpdateCheck => update::enable(c.update_check),
                    Key::WinSpotlight => winkey::set(c.win_spotlight||c.win_launchpad),
                    Key::SpotlightHotkey => {
                        if old.spotlight_hotkey!=c.spotlight_hotkey && !set_spotlight_hotkey(c.spotlight_hotkey){
                            self.dock.update_config(|cfg|cfg.spotlight_hotkey=old.spotlight_hotkey);
                            let msg=shell::wide(i18n::t("Alt+Space is unavailable. Check other keyboard shortcuts."));
                            unsafe{MessageBoxW(self.win.as_ref().map(|w|w.hwnd).unwrap_or_default(),windows::core::PCWSTR(msg.as_ptr()),w!("MacDock"),MB_OK|MB_ICONWARNING);}
                        }
                    }
                    Key::AltBacktick => switcher::set_backtick(c.alt_backtick),
                    Key::MenuBarFullscreen => self.update_fullscreen(),
                    Key::Genie => {
                        if c.genie && self.genie.is_none() {
                            let mut g = genie::Genie::new();
                            g.start();
                            self.genie = Some(g);
                        } else if !c.genie {
                            if let Some(mut g) = self.genie.take() {
                                g.stop();
                            }
                        }
                    }
                    Key::InterfaceFont => {
                        gfx::set_interface_font(&c.interface_font);
                        if let Some(b) = self.bar.as_mut() { b.redraw(); }
                    }
                    Key::Language => {
                        i18n::set(&c.language);
                        if let Some(w) = &self.win {
                            let title = shell::wide(i18n::t("Dock Settings"));
                            unsafe { let _ = SetWindowTextW(w.hwnd, windows::core::PCWSTR(title.as_ptr())); }
                        }
                        if let Some(b) = self.bar.as_mut() {
                            b.redraw();
                        }
                    }
                    Key::HideTaskbar => {
                        if c.hide_taskbar {
                            taskbar::hide();
                        } else {
                            taskbar::restore(false);
                        }
                    }
                    Key::MenuBarSolid => {
                        if let Some(b) = self.bar.as_mut() { b.set_solid_option(c.menu_bar_solid); }
                    }
                    Key::ReduceMotion => {
                        widgets::reduce_motion(c.reduce_motion);
                        if let Some(b) = self.bar.as_mut() { b.set_reduce_motion(c.reduce_motion); }
                    }
                    Key::BatteryPct | Key::AiUsage | Key::TrayIcons => {
                        let (o, on) = match k {
                            Key::BatteryPct => (menubar::BarOpt::BatteryPercent, c.battery_percent),
                            Key::AiUsage => (menubar::BarOpt::AiUsage, c.ai_usage),
                            _ => (menubar::BarOpt::TrayIcons, c.tray_icons),
                        };
                        if let Some(b) = self.bar.as_mut() {
                            b.set_option(o, on);
                        }
                        if k == Key::AiUsage {
                            if on && c.menu_bar {
                                ai_usage::start(c.claude_limit_5h, c.claude_usage_oauth, || {});
                            } else {
                                ai_usage::disable();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        self.dock.settings_changed(&old, done);
        if old.secondary_docks != self.dock.cfg.secondary_docks || old.dock_position != self.dock.cfg.dock_position {
            self.reconcile_displays();
        }
        stage::set_dock_inset(self.dock.stage_inset());
        self.sync_config(self.dock.hwnd, done);
        if done {self.apply_genie_timing();snow::sync(&self.dock.cfg);}
        true
    }

    fn reconcile_displays(&mut self) {
        self.refresh_displays(false);
    }

    fn refresh_displays(&mut self, settled: bool) {
        // a side dock is one strip, on the monitor at that edge of the desktop. A bottom dock stays on
        // the primary, and SecondaryDocks adds the others.
        let edge = config::DockEdge::parse(&self.dock.cfg.dock_position);
        let primary = display::dock_monitor(edge);
        if settled && primary == self.dock.display {
            self.dock.apply_display();
        } else {
            self.dock.place_on(primary);
        }
        stage::set_dock_inset(self.dock.stage_inset());
        let wanted = if edge.vertical() || !self.dock.cfg.secondary_docks { Vec::new() } else { display::secondary() };
        self.secondary.retain_mut(|dock| {
            if let Some(d) = wanted.iter().find(|d| d.id == dock.display.id) {
                if settled || *d != dock.display { dock.display = *d; dock.apply_display(); }
                true
            } else {
                destroy_dock(dock);
                false
            }
        });
        for d in wanted {
            if self.secondary.iter().any(|dock| dock.display.id == d.id) { continue; }
            let hwnd = dock::create_window();
            dropfiles::register(hwnd);
            let mut dock = Dock::new(hwnd, self.dock.cfg.clone(), d);
            dock.start();
            self.secondary.push(dock);
        }
    }

    // Propagate a saved change before another screen handles input and saves its copy.
    fn sync_config(&mut self, source: HWND, relayout: bool) {
        let cfg = if source == self.dock.hwnd {
            if !std::mem::take(&mut self.dock.config_dirty) {return;}
            if self.secondary.is_empty() && (self.win.is_none() || self.win_widgets){return;}
            self.dock.cfg.clone()
        } else {
            let Some(d) = self.secondary.iter_mut().find(|d| d.hwnd == source) else { return };
            if !std::mem::take(&mut d.config_dirty) { return; }
            self.dock.mirror_config(&d.cfg, relayout);
            self.dock.cfg.clone()
        };
        if let Some(w)=self.win.as_mut().filter(|_| !self.win_widgets){w.sync_settings(&cfg);}
        for d in &mut self.secondary { if d.hwnd != source { d.mirror_config(&cfg, relayout); } }
    }

    fn apply_genie_timing(&mut self) {
        let c = self.dock.config();
        flyout::set_motion(!c.reduce_motion);
        crate::backdrop::PANEL_LIVE.store(c.live_glass && compat::desktop().borderless, std::sync::atomic::Ordering::Relaxed);
        let secs = (c.genie_secs(false), c.genie_secs(true));
        if let Some(g) = self.genie.as_mut() {
            g.secs = secs;
        }
    }

    fn handle(&mut self, e: Ev) -> bool {
        match e {
            Ev::Dock(source, de) => {
                // The periodic desktop render can stall the entire animation.
                // Leave explicit wallpaper changes alone.
                if matches!(de, DockEv::WallpaperCheck) {
                    if source == self.dock.hwnd && !desktop_slide::active() && self.fly.is_none() && !self.genie.as_ref().is_some_and(|g| g.busy()) {
                        let sig = gfx::wallpaper_sig();
                        gfx::wallpaper_probe(|| {
                            self.dock.check_wallpaper(sig);
                            for d in &mut self.secondary { d.check_wallpaper(sig); }
                        });
                    }
                    return true;
                }
                let primary = source == self.dock.hwnd;
                if !primary && matches!(de, DockEv::DisplayChanged) {
                    // A DPI change can be delivered only to the window on the affected monitor.
                    self.dock.handle(DockEv::DisplayChanged);
                    return true;
                }
                if primary && matches!(de, DockEv::DisplaySettled) {
                    desktop_slide::cancel();
                    self.dock.handle(de);
                    gfx::forget_desktop();
                    flyout::forget_backdrop();
                    picker::hide();
                    self.refresh_displays(true);
                    stage::displays_settled();
                    self.update_fullscreen();
                    return true;
                }
                if primary && matches!(de, DockEv::Backdrop(true)) {
                    for d in &mut self.secondary { d.handle(DockEv::Backdrop(true)); }
                }
                if primary && matches!(de, DockEv::Refresh) {
                    support::tick();
                    if self.fly.is_none() && self.win.is_none() {flyout::release_closed_panels();}

                    if let Some(pid) = taskbar::explorer_pid() {
                        if self.explorer_pid != Some(pid) {
                            self.explorer_pid = Some(pid);
                            if let Some(g) = &mut self.genie { g.handle(genie::GenieEv::Display); }
                            gfx::forget_desktop();
                            flyout::forget_backdrop();
                            if let Some(b) = self.bar.as_mut() {
                                b.shell_restarted();
                            }
                            self.dock.shell_restarted();
                            for d in &mut self.secondary { d.shell_restarted(); }
                        }
                        if let Some(b) = self.bar.as_mut() {
                            b.ensure_reservation();
                        }
                        self.dock.ensure_reservation();
                        for d in &mut self.secondary { d.ensure_reservation(); }
                    }
                    // Explorer's ABN_FULLSCREENAPP is unreliable with its taskbar hidden: ask on every refresh
                    self.update_fullscreen();
                    widgets::check_weather_animation();
                    // Share weather data with the first configured weather card.
                    if snow::sync(self.dock.config()) {
                        self.dock.wake();
                        for d in &mut self.secondary { d.wake(); }
                    }
                }
                let action = if primary { self.dock.handle(de) } else {
                    let Some(d) = self.secondary.iter_mut().find(|d| d.hwnd == source) else { return true };
                    d.handle(de)
                };
                self.sync_config(source, true);
                if let Some(a) = action { return self.act(a, source); }
            }
            Ev::Stage(h,msg,wp,_) if stage::geometry(h,msg,wp)=>self.update_fullscreen(),
            Ev::Stage(h,msg,wp,point)=>stage::event(h,msg,wp,point),
            Ev::Foreground(h) => {
                dock::quick::foreground(HWND(h as _));
                stage::foreground(HWND(h as *mut _));
                desktop_slide::foreground_changed(HWND(h as *mut _));
                // another window came to the front: a full-screen app arrived or was left. The refresh timer
                // asks too, but only every 3 s while the dock is away
                self.update_fullscreen();
                for d in &mut self.secondary { d.on_foreground(HWND(h as *mut _)); }
                // A foreground change can precede MINIMIZESTART in this same
                // batch. Don't raise desktop windows over an in-flight overlay.
                self.desktop_pending=is_desktop(HWND(h as *mut _));
                if !self.desktop_pending {self.keep_over_desktop(HWND(h as *mut _));}
                if !unsafe { IsIconic(HWND(h as *mut _)) }.as_bool() {
                    let _ = genie::take_hidden(&[HWND(h as *mut _)]);
                }
                self.dock.on_foreground(HWND(h as *mut _));
                if let Some(b) = self.bar.as_mut() {
                    b.on_foreground(HWND(h as *mut _));
                }
                if let Some(g) = self.genie.as_mut() {
                    g.on_foreground_or_moved(HWND(h as *mut _));
                }
            }
            Ev::MoveSizeEnd(h) => {
                stage::moved(HWND(h as *mut _));
                self.update_fullscreen();
                if let Some(g) = self.genie.as_mut() {
                    g.on_foreground_or_moved(HWND(h as *mut _));
                }
            }
            Ev::MinimizeStart(h) => {
                if stage::parked(HWND(h as *mut _)){return true;}
                if self.genie.is_some() {
                    let (icon, pour) = self.icon_for(HWND(h as *mut _), None);
                    self.genie.as_mut().unwrap().on_minimize_start(HWND(h as *mut _), icon, pour);
                }
            }
            Ev::Bar(be) => {
                let Some(b) = self.bar.as_mut() else { return true };
                b.auto_hide_dock = self.dock.auto_hide();
                b.dock_hidden=self.dock.cfg.dock_hidden;
                b.effect = fly_settings::EFFECTS.iter().position(|&s| s == self.dock.config().precipitation).unwrap_or(0);
                match b.handle(be) {
                    Some(menubar::BarAct::Quit) => return false,

                    Some(menubar::BarAct::ToggleAutoHide) => {
                        let on = !self.dock.auto_hide();
                        self.dock.set_auto_hide(on);
                    }
                    Some(menubar::BarAct::Fullscreen) => self.update_fullscreen(),
                    Some(menubar::BarAct::Option(o, on)) => {
                        let c = self.dock.update_config(|c| match o {
                            menubar::BarOpt::BatteryPercent => c.battery_percent = on,
                            menubar::BarOpt::AiUsage => c.ai_usage = on,
                            menubar::BarOpt::TrayIcons => c.tray_icons = on,
                        });
                        if o == menubar::BarOpt::AiUsage {
                            if on {
                                ai_usage::start(c.claude_limit_5h, c.claude_usage_oauth, || {});
                            } else {
                                ai_usage::disable();
                            }
                        }
                    }
                    Some(menubar::BarAct::Flyout(kind, _, r)) => self.toggle_flyout(kind, r),
                    Some(menubar::BarAct::Overview) => overview::open(),
                    Some(menubar::BarAct::OpenSettings) => self.open_settings(),
                    None => {}
                }
            }
            Ev::Fly(h, fe) if self.win.as_ref().is_some_and(|w| w.hwnd.0 as isize == h) => {
                // the Settings window: only its red light (or Esc) ends it
                if let Some(cmd) = self.win.as_mut().and_then(|w| w.handle(fe)) {
                    if matches!(cmd, flyout::Cmd::Close) {
                        if let Some(mut w) = self.win.take() {
                            w.close();
                        }
                    }
                }
            }
            Ev::Fly(h, fe) => {
                if let Some(cmd) = self.fly.as_mut().filter(|f| f.hwnd.0 as isize == h).and_then(|f| f.handle(fe)) {
                    if !matches!(cmd,flyout::Cmd::Manage(..)|flyout::Cmd::Pin(_)){
                        self.close_flyout();
                    }
                    match cmd {
                        flyout::Cmd::Launch(t) => {
                            let mon=display::cursor_work_area().0;
                            let point=windows::Win32::Foundation::POINT{x:(mon.left+mon.right)/2,y:(mon.top+mon.bottom)/2};
                            let id=display::at_point(point).id;
                            self.secondary.iter_mut().find(|d|d.display.id==id).unwrap_or(&mut self.dock).library_start(&t);
                            shell::launch(&t);
                        }
                        flyout::Cmd::Overview => overview::open(),
                        flyout::Cmd::Stage => return self.on_settings(fly_settings::Change::Set(fly_settings::Key::Stage,if stage::enabled(){0.}else{1.},true)),
                        flyout::Cmd::Notices => push(Ev::Notices),
                        flyout::Cmd::Pin(t) => {self.dock.pin(&t);self.sync_config(self.dock.hwnd,true);},
                        flyout::Cmd::Manage(t, c) => {
                            let pinned=crate::pins::contains(&self.dock.cfg.pinned, &t);
                            if apps::manage(HWND(h as *mut _), &t, c,pinned) {
                                if pinned {self.dock.unpin_spec(&t);} else {self.dock.pin(&t);}
                                self.sync_config(self.dock.hwnd,true);
                            }
                        }
                        flyout::Cmd::Copy(s) => {
                            shell::copy_text(&s);
                        }
                        flyout::Cmd::Settings => self.open_settings(),
                        flyout::Cmd::OpenWifi => {
                            if let Some((_, r)) = self.bar.as_ref().and_then(|b| b.extra_span(menubar::Extra::Wifi)) {
                                self.toggle_flyout(menubar::Extra::Wifi, r);
                            }else if self.dock.cfg.dock_status{
                                let (r,_)=display::cursor_work_area();
                                self.panel_at(menubar::Extra::Wifi,0,Some(r.bottom));
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ev::Quick(h,m,w) => dock::quick::event(h,m,w),
            Ev::Settings(ch) => return self.on_settings(ch),
            Ev::OverviewPick(h,pid) => {
                if shell::window_pid(h)==pid {
                    if unsafe { IsIconic(h) }.as_bool() {
                        let (icon,pour)=self.icon_for(h,None);
                        if let Some(g)=self.genie.as_mut() { g.restore(h,vec![h],icon,pour); }
                        else { genie::restore_async(h,vec![h]); }
                    } else { shell::activate(h); }
                }
            }
            Ev::DesktopMenu(x,y)=>{
                self.close_flyout();
                let (_,dpi)=display::cursor_work_area();
                use menu::Entry;
                let entries=[Entry::named("桌面概览"),Entry::named("应用程序"),Entry::named("搜索").gesture("Alt+Space"),
                    Entry::Sep,Entry::named("编辑小组件…"),Entry::named("通知中心").gesture("Ctrl+Alt+N"),
                    Entry::Sep,Entry::named("程序坞设置…")];
                match menu::popup(self.dock.hwnd,&entries,menu::Anchor::Point(x,y),dpi) {
                    Some(0)=>overview::open(),
                    Some(1)=>self.open_launchpad(),
                    Some(2)=>self.open_spotlight(),
                    Some(4)=>self.open_widget_editor(0),
                    Some(5)=>push(Ev::Notices),
                    Some(7)=>self.open_settings(),
                    _=>{}
                }
            }
            Ev::Spotlight => self.open_spotlight(),
            Ev::WinApps => {
                let fullscreen=self.dock.cfg.win_fullscreen;
                let open=self.fly.as_ref().is_some_and(|f|f.kind==menubar::Extra::Launchpad);
                self.close_flyout();
                if !open {
                    let dpi=self.dock.dpi;
                    let content=self.apps_style(fullscreen);
                    self.fly=Some(flyout::Flyout::open(menubar::Extra::Launchpad,content,0,(80.*dpi) as i32,dpi));
                }
            },
            Ev::Notices=>{
                let right=unsafe{GetSystemMetrics(SM_CXSCREEN)}-10;
                if self.bar.is_some(){self.toggle_flyout(menubar::Extra::Notifications,right);}
                else {
                    let same=self.fly.as_ref().is_some_and(|f|f.kind==menubar::Extra::Notifications);
                    self.close_flyout();
                    if !same {self.fly=Some(flyout::Flyout::open(menubar::Extra::Notifications,Box::new(badges::Center::new()),right,8,self.dock.dpi));}
                }
            }
            Ev::StageTap(x,y,down)=>stage::tap(POINT{x,y},down),
            Ev::Genie(ge) => {
                if let genie::GenieEv::Down(x,y)=&ge {stage::tap(POINT{x:*x,y:*y},true);}
                if let Some(g) = self.genie.as_mut() {
                    g.handle(ge);
                }
            }
        }
        self.sync_config(self.dock.hwnd, true);
        true
    }
}

fn destroy_dock(d: &mut Dock) {
    d.shutdown();
    dropfiles::unregister(d.hwnd);
    unsafe { let _ = DestroyWindow(d.hwnd); }
}

#[cfg(test)]
mod monitor_tests {
    use super::*;

    #[test]
    #[ignore="isolated native application list and modal menu"]
    fn apps_context_live(){
        use windows::Win32::Foundation::{WPARAM,LPARAM};
        unsafe{
            let _=windows::Win32::System::Ole::OleInitialize(None);
            let hwnd=dock::create_window();
            let mut cfg=Config::default();
            cfg.auto_hide=true;cfg.hide_taskbar=false;cfg.live_glass=false;
            cfg.pinned=vec![config::APPS_ITEM.into()];
            cfg.launchpad_style="window".into();
            let mut app=App{dock:Dock::new(hwnd,cfg,display::Display::primary()),secondary:vec![],
                genie:None,bar:None,fly:None,win:None,win_widgets:false,fullscreen:false,fs_window:None,
                bar_away:false,explorer_pid:None,desktop_pending:false,started:[false;4]};
            let mut cursor=POINT::default();
            GetCursorPos(&mut cursor).unwrap();
            struct Reset(POINT);
            impl Drop for Reset{fn drop(&mut self){unsafe{let _=SetCursorPos(self.0.x,self.0.y);}}}
            let _reset=Reset(cursor);
            app.dock.aim_apps();
            let drain=|app:&mut App|{
                for _ in 0..12{
                    let events=EVENTS.with(|v|std::mem::take(&mut *v.borrow_mut()));
                    if events.is_empty(){break;}
                    for e in events{if matches!(e,Ev::Fly(..)|Ev::Dock(_,DockEv::Down|DockEv::Up)){app.handle(e);}}
                }
            };
            for mode in ["window","outside","classic"]{
                app.dock.cfg.launchpad_style=if mode=="classic"{"classic"}else{"window"}.into();
                app.dock.aim_apps();
                for m in [WM_LBUTTONDOWN,WM_LBUTTONUP]{
                    SendMessageW(hwnd,m,WPARAM(0),LPARAM(0));drain(&mut app);
                }
                let panel=app.fly.as_ref().expect("Dock Apps click").hwnd;
                let _=SetForegroundWindow(panel);
                let _=windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(panel);
                let mut msg=MSG::default();
                while PeekMessageW(&mut msg,panel,0,0,PM_REMOVE).as_bool(){DispatchMessageW(&msg);}
                eprintln!("opened {mode} panel={panel:?} foreground={:?}",GetForegroundWindow());
                let mut points=vec![];
                for _ in 0..60{
                    let f=app.fly.as_mut().unwrap();
                    f.handle(flyout::FlyEv::Data);
                    points=f.app_points(mode=="classic");
                    if points.len()>=12 {break;}
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                assert!(points.len()>=11,"{} cells",points.len());
                let base=app.dock.cfg.pinned.len();
                let steps=match mode{"window"=>12,"outside"=>1,_=>1};
                for i in 0..steps{
                    let (x,y)=points[i.min(10)];
                    let mut rect=RECT::default();
                    GetWindowRect(panel,&mut rect).unwrap();
                    SetCursorPos(rect.left+x,rect.top+y).unwrap();
                    let lp=LPARAM((x|(y<<16)) as isize);
                    for m in [WM_MOUSEMOVE,WM_RBUTTONDOWN,WM_RBUTTONUP]{SendMessageW(panel,m,WPARAM(0),lp);}
                    if mode=="outside"{menu::APP_PROBE.set(3);}
                    if mode=="window"{
                        if i==11{PostMessageW(panel,WM_KEYDOWN,WPARAM(27),LPARAM(0)).unwrap();}
                        else{menu::APP_PROBE.set(if i==10{2}else{1});}
                    }
                    drain(&mut app);
                    if mode=="outside"{assert!(app.fly.is_none());break;}
                    assert_eq!(app.fly.as_ref().expect("list remained open").hwnd,panel);
                    assert!(IsWindowVisible(panel).as_bool());
                    assert_eq!(GetForegroundWindow(),panel);
                    if mode=="window"{assert_eq!(app.dock.cfg.pinned.len(),base+(i+1).min(10));}
                }
                if mode!="outside"{SendMessageW(panel,WM_KEYDOWN,WPARAM(27),LPARAM(0));drain(&mut app);}
                assert!(app.fly.is_none());
                println!("{mode}: pins {}",app.dock.cfg.pinned.len());
            }
            DestroyWindow(hwnd).unwrap();
        }
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop with an extended display"]
    fn secondary_toggle_preserves_primary_and_does_not_quit() {
        let displays = display::secondary();
        assert!(!displays.is_empty(), "connect an extended display");
        unsafe { let _ = windows::Win32::System::Ole::OleInitialize(None); }
        let hwnd = dock::create_window();
        let mut cfg = Config::default();
        cfg.auto_hide = true; // do not reserve work area or alter the running shell in this test
        cfg.hide_taskbar = false;
        cfg.badges = false;
        let mut app = App { dock: Dock::new(hwnd, cfg, display::Display::primary()), secondary: Vec::new(),
            genie: None, bar: None, fly: None, win: None, win_widgets: false, fullscreen: false, fs_window: None, bar_away: false, explorer_pid: None, desktop_pending:false, started: [false; 4] };
        app.reconcile_displays();
        assert_eq!(app.secondary.len(), displays.len());
        let first = app.secondary[0].hwnd;
        app.reconcile_displays();
        assert_eq!(app.secondary[0].hwnd, first);
        app.dock.cfg.secondary_docks = false;
        app.reconcile_displays();
        assert!(app.secondary.is_empty());
        unsafe {
            assert!(!IsWindow(first).as_bool());
            assert!(IsWindow(hwnd).as_bool());
            assert!(!PeekMessageW(&mut MSG::default(), HWND::default(), WM_QUIT, WM_QUIT, PM_NOREMOVE).as_bool());
            DestroyWindow(hwnd).unwrap();
            windows::Win32::System::Ole::OleUninitialize();
        }
    }
}

/// Start a fresh copy that waits for this one to quit (the caller then returns false to end the loop).
fn restart()->bool {
    let Ok(exe)=std::env::current_exe() else{return false;};
    let mut cmd=std::process::Command::new(exe);
    cmd.arg("--restart");
    if stage::enabled(){cmd.arg("--stage");}
    cmd.spawn().is_ok()
}

/// Below medium integrity (a Low Mandatory Label on the exe or its folder carries over to the process).
fn low_integrity() -> bool {
    use windows::Win32::Security::{GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel, TOKEN_MANDATORY_LABEL, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut tok = windows::Win32::Foundation::HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut buf = [0u8; 128];
        let mut n = 0u32;
        let ok = GetTokenInformation(tok, TokenIntegrityLevel, Some(buf.as_mut_ptr() as *mut _), buf.len() as u32, &mut n).is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(tok);
        if !ok {
            return false;
        }
        let label = &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let count = *GetSidSubAuthorityCount(label.Label.Sid) as u32;
        *GetSidSubAuthority(label.Label.Sid, count - 1) < 0x2000
    }
}

fn class_of(h: HWND) -> String {
    let mut cls = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut cls) } as usize;
    String::from_utf16_lossy(&cls[..n])
}

fn is_desktop(h: HWND) -> bool {
    matches!(class_of(h).as_str(), "Progman" | "WorkerW")
}

/// The desktop sits above every app window (show desktop is on), not at the bottom as usual. The first
/// visible, uncloaked, non-topmost window from the top tells: the desktop itself, or an app.
fn desktop_raised() -> bool {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    unsafe {
        let me = std::process::id();
        let mut h = GetTopWindow(None).unwrap_or_default();
        while !h.0.is_null() {
            let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4);
            if IsWindowVisible(h).as_bool() && cloaked == 0 && shell::window_pid(h) != me {
                if is_desktop(h) {
                    // The last app was minimized: a normal bottom-band desktop
                    // is now first among visible windows. That isn't Win+D.
                    return ex & WS_EX_TOPMOST.0 as isize != 0;
                }
                if !IsIconic(h).as_bool() && ex & WS_EX_TOPMOST.0 as isize == 0 && ex & WS_EX_TOOLWINDOW.0 as isize == 0 {
                    return false;
                }
            }
            h = GetWindow(h, GW_HWNDNEXT).unwrap_or_default();
        }
        false
    }
}

fn visible_frame_rect(h: HWND) -> Option<(RECT, RECT)> {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(h, &mut wr).is_err() {
            return None;
        }
        let mut ef = RECT::default();
        let frame = if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ef as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
            && ef.right > ef.left
            && ef.bottom > ef.top
        {
            ef
        } else {
            wr
        };
        Some((wr, frame))
    }
}

fn covers_monitor(frame: RECT, mon: RECT) -> bool {
    frame.left <= mon.left + 2
        && frame.top <= mon.top + 2
        && frame.right >= mon.right - 2
        && frame.bottom >= mon.bottom - 2
}

fn is_fullscreen_candidate(frame: RECT, mon: RECT, work: RECT, has_caption: bool) -> bool {
    if !covers_monitor(frame, mon) {
        return false;
    }
    // When no AppBar reserves space on this monitor, a regular maximized window also fills rcMonitor.
    // Keep the WS_CAPTION guard there; when rcWork != rcMonitor, normal maximized windows stop at rcWork
    // while borderless/custom-chrome fullscreen apps (Chromium, Electron, Qt) extend over rcMonitor even
    // if they leave WS_CAPTION set.
    if work == mon && has_caption {
        return false;
    }
    true
}

/// Detect a maximized borderless window that sized itself to `work` (width and height)
/// but anchored its top-left at `mon.top` instead of `work.top` when a top AppBar exists
/// (e.g. Sunlogin / AweSun `OrayUI`: top overlaps the menu bar and bottom leaves a matching gap).
fn top_appbar_shifted_rect(frame: RECT, mon: RECT, work: RECT, zoomed: bool, has_caption: bool) -> Option<RECT> {
    if !zoomed || has_caption || work.top <= mon.top {
        return None;
    }
    let work_w = work.right - work.left;
    let work_h = work.bottom - work.top;
    let win_w = frame.right - frame.left;
    let win_h = frame.bottom - frame.top;
    let same = |a: i32, b: i32| (a - b).abs() <= 2;
    if same(frame.left, work.left)
        && same(frame.top, mon.top)
        && same(win_w, work_w)
        && same(win_h, work_h)
    {
        Some(work)
    } else {
        None
    }
}

fn monitor_work_area(h: HWND) -> Option<(RECT, RECT)> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONULL};
    unsafe {
        let mon = MonitorFromWindow(h, MONITOR_DEFAULTTONULL);
        if mon.0.is_null() {
            return None;
        }
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return None;
        }
        Some((mi.rcMonitor, mi.rcWork))
    }
}

fn is_ignored_fullscreen_window(h: HWND) -> bool {
    unsafe {
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let app_win = ex & WS_EX_APPWINDOW.0 != 0;
        let owned = GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if !app_win && (ex & WS_EX_TOOLWINDOW.0 != 0 || owned) {
            return true;
        }
        const OVERLAYS: [&str; 9] = [
            "ScreenClippingHost.exe", "SnippingTool.exe", "ScreenSketch.exe", "ShareX.exe", "Lightshot.exe",
            "Greenshot.exe", "PowerToys.ScreenRuler.exe", "PowerToys.PowerOCR.exe", "PowerToys.ColorPickerUI.exe",
        ];
        if shell::exe_name(shell::window_pid(h)).is_some_and(|n| OVERLAYS.iter().any(|o| shell::eq_ic(o, &n))) {
            return true;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(h, &mut cls) as usize;
        let cls = String::from_utf16_lossy(&cls[..n]);
        ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Windows.UI.Core.CoreWindow"].contains(&cls.as_str())
    }
}

fn is_fullscreen_on(h: HWND, target_mon: RECT) -> bool {
    if is_ignored_fullscreen_window(h) {
        return false;
    }
    let Some((_, frame)) = visible_frame_rect(h) else { return false };
    let Some((mon, work)) = monitor_work_area(h) else { return false };
    if mon != target_mon {
        return false;
    }
    let has_caption = unsafe { GetWindowLongPtrW(h, GWL_STYLE) & WS_CAPTION.0 as isize == WS_CAPTION.0 as isize };
    is_fullscreen_candidate(frame, mon, work, has_caption)
}

/// Find the topmost visible, uncloaked app window on `target_mon`, skipping MacDock's own windows,
/// tool windows and shell overlays. Stops immediately if the desktop is raised (Win+D).
fn topmost_app_on_monitor(target_mon: RECT) -> Option<HWND> {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    unsafe {
        let me = std::process::id();
        let mut h = GetTopWindow(None).unwrap_or_default();
        while !h.0.is_null() {
            if IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() {
                let mut cloaked = 0u32;
                let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4);
                if cloaked == 0 && shell::window_pid(h) != me {
                    let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
                    if is_desktop(h) && ex & WS_EX_TOPMOST.0 as isize != 0 {
                        return None;
                    }
                    if !is_ignored_fullscreen_window(h) {
                        if let Some((mon, _)) = monitor_work_area(h) {
                            if mon == target_mon {
                                return Some(h);
                            }
                        }
                    }
                }
            }
            h = GetWindow(h, GW_HWNDNEXT).unwrap_or_default();
        }
        None
    }
}

/// Full-screen window currently covering `target_mon`. Checking per-monitor Z-order keeps a fullscreen
/// app on the primary monitor covered properly even when focus moves to a window on another monitor.
fn fullscreen_on_monitor(target_mon: RECT, last: Option<HWND>) -> Option<HWND> {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.0.is_null() && shell::window_pid(fg) != std::process::id() {
            if is_fullscreen_on(fg, target_mon) {
                return Some(fg);
            }
            if !is_ignored_fullscreen_window(fg) && monitor_work_area(fg).is_some_and(|(m, _)| m == target_mon) {
                // Another non-fullscreen app is in front on this same monitor.
                return None;
            }
        } else if let Some(h) = last.filter(|&h| IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool()) {
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4);
            if cloaked == 0 && is_fullscreen_on(h, target_mon) {
                return Some(h);
            }
        }
        let top = topmost_app_on_monitor(target_mon)?;
        is_fullscreen_on(top, target_mon).then_some(top)
    }
}

/// Nudge a maximized borderless window whose top-left ignored the top AppBar (`work.top`) down into `work`.
fn align_top_appbar_window(target_mon: RECT) {
    let Some(h) = topmost_app_on_monitor(target_mon) else { return };
    unsafe {
        let zoomed = IsZoomed(h).as_bool();
        if !zoomed || IsHungAppWindow(h).as_bool() {
            return;
        }
        let has_caption = GetWindowLongPtrW(h, GWL_STYLE) & WS_CAPTION.0 as isize == WS_CAPTION.0 as isize;
        let Some((wr, frame)) = visible_frame_rect(h) else { return };
        let Some((mon, work)) = monitor_work_area(h) else { return };
        if mon != target_mon {
            return;
        }
        let Some(target) = top_appbar_shifted_rect(frame, mon, work, zoomed, has_caption) else { return };
        let left = target.left + (wr.left - frame.left);
        let top = target.top + (wr.top - frame.top);
        let width = (target.right - target.left) + ((wr.right - wr.left) - (frame.right - frame.left));
        let height = (target.bottom - target.top) + ((wr.bottom - wr.top) - (frame.bottom - frame.top));
        let _ = SetWindowPos(h, HWND::default(), left, top, width, height, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }
}

#[cfg(test)]
mod fullscreen_tests {
    use super::*;

    #[test]
    fn fullscreen_detection_handles_custom_chrome_and_appbar_work_area() {
        let mon = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let work = RECT { left: 0, top: 45, right: 2560, bottom: 1440 };
        // Regular maximized Chrome sits inside work area -> not fullscreen.
        assert!(!is_fullscreen_candidate(work, mon, work, true));
        // Sunlogin maximized shifted up to y=0 with height=1395 -> not fullscreen.
        let sunlogin = RECT { left: 0, top: 0, right: 2560, bottom: 1395 };
        assert!(!is_fullscreen_candidate(sunlogin, mon, work, false));
        // Borderless or custom-chrome fullscreen (even with WS_CAPTION still set) covers mon -> fullscreen.
        assert!(is_fullscreen_candidate(mon, mon, work, true));
        assert!(is_fullscreen_candidate(mon, mon, work, false));
        // Slight invisible border overhang or 1px DPI rounding still counts as fullscreen.
        let overhang = RECT { left: -8, top: -8, right: 2568, bottom: 1448 };
        assert!(is_fullscreen_candidate(overhang, mon, work, true));
        // On a secondary monitor with no AppBar (work == mon), a normal titled maximized window is not fullscreen.
        let sec = RECT { left: 2560, top: 0, right: 4480, bottom: 1080 };
        assert!(!is_fullscreen_candidate(sec, sec, sec, true));
        assert!(is_fullscreen_candidate(sec, sec, sec, false));
    }

    #[test]
    fn top_appbar_shift_matches_only_misaligned_borderless_maximized_windows() {
        let mon = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
        let work = RECT { left: 0, top: 45, right: 2560, bottom: 1440 };
        let sunlogin = RECT { left: 0, top: 0, right: 2560, bottom: 1395 };
        assert_eq!(top_appbar_shifted_rect(sunlogin, mon, work, true, false), Some(work));
        // Already aligned to work -> no adjustment needed.
        assert_eq!(top_appbar_shifted_rect(work, mon, work, true, false), None);
        // True fullscreen (height == mon) -> never nudge.
        assert_eq!(top_appbar_shifted_rect(mon, mon, work, true, false), None);
        // Non-maximized or titled windows -> never nudge.
        assert_eq!(top_appbar_shifted_rect(sunlogin, mon, work, false, false), None);
        assert_eq!(top_appbar_shifted_rect(sunlogin, mon, work, true, true), None);
        // Monitor without top AppBar -> never nudge.
        assert_eq!(top_appbar_shifted_rect(mon, mon, mon, true, false), None);
    }
}

/// Alt+Space opens Spotlight (macOS has Cmd+Space; Win+Space is taken by the keyboard layouts). A hotkey belongs to the
/// thread that registers it, so this runs on the main thread (at start and on each change), whose queue gets WM_HOTKEY.
/// Another app may already hold Alt+Space (Flow Launcher does): then the registration just fails and Spotlight is still on the menu bar.
fn set_spotlight_hotkey(on: bool)->bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_NOREPEAT, VK_SPACE};
    unsafe {
        if on {
            RegisterHotKey(HWND::default(), 1, MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32).is_ok()
        } else {
            UnregisterHotKey(HWND::default(), 1).is_ok()
        }
    }
}

fn main() {
    if std::env::args_os().nth(1).is_some_and(|v|v=="--gpu-meter-pipe") {
        power::serve_gpu();
        return;
    }
    if std::env::args_os().any(|a| a == "--restore") {
        // escape hatch if the dock was killed while the taskbar was hidden
        taskbar::restore(true);
        genie::restore_system_animation();
        return;
    }
    // no console in a windows-subsystem exe: keep the last panic where it can be read
    std::panic::set_hook(Box::new(|info| {
        hang::panic_report(info);
        taskbar::restore(true);
        genie::restore_system_animation();
    }));
    // one dock at a time; the C# build uses the same name, so the two never run together
    // after "Restart MacDock" the old process may still be shutting down: wait for it a few seconds
    let tries = if std::env::args_os().any(|a| a == "--restart") { 200 } else { 1 }; // up to 20 s
    // Owning the mutex is what counts, not its name existing: a copy stuck on its way out (one thread caught in a
    // driver, 25 Nov 2026) still holds the name open after the thread that owned it is gone, and that is
    // WAIT_ABANDONED here, free to take, where testing the name alone kept every new copy out until a reboot.
    let mut _single = None;
    for i in 0..tries {
        if let Ok(m) = unsafe { CreateMutexW(None, false, w!("MacDock.Singleton")) } {
            use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
            let w = unsafe { windows::Win32::System::Threading::WaitForSingleObject(m, 0) };
            if w == WAIT_OBJECT_0 || w == WAIT_ABANDONED {
                _single = Some(Ok::<_, windows::core::Error>(m));
                break;
            }
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(m);
            }
        }
        if i + 1 < tries {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    if _single.is_none() {
        // Keep settings reachable even when both the Dock and menu bar are off.
        if std::env::args_os().any(|s|s=="--settings"){
            unsafe{if let Ok(h)=FindWindowW(w!("MacDockRs"),w!("Dock")){
                let _=PostMessageW(h,WM_APP+814,windows::Win32::Foundation::WPARAM(0),windows::Win32::Foundation::LPARAM(0));
            }}
        }
        return;
    }
    stage::recover();
    menubar::heal_login();
    let cfg = Config::load();

    gfx::set_material(cfg.glass);
    menubar::WINDOWS_LOGO.store(cfg.windows_logo,std::sync::atomic::Ordering::Relaxed);
    i18n::set(&cfg.language);
    gfx::load_fonts();
    gfx::set_interface_font(&cfg.interface_font);
    if low_integrity() {
        // Explorer refuses AppBars from a low-integrity process and %APPDATA% is read-only to it: this happens
        // when the exe sits in a folder with a Low Mandatory Label (e.g. a sandboxed build folder)
        unsafe {
            MessageBoxW(
                None,
                windows::core::PCWSTR(shell::wide(i18n::t("MacDock is running at low integrity, so it cannot reserve screen space or save settings.

Copy macdock.exe to a normal folder (for example %LOCALAPPDATA%\\Programs\\MacDock) and start it from there.")).as_ptr()),
                w!("Dock"),
                MB_OK | MB_ICONWARNING,
            );
        }
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = windows::Win32::System::Ole::OleInitialize(None); // drag and drop onto the dock
    }
    if cfg.hide_taskbar {
        taskbar::hide();
    } else {taskbar::recover();}
    let hwnd = dock::create_window();
    dropfiles::register(hwnd);
    let genie = cfg.genie.then(genie::Genie::new);
    let bar = cfg.menu_bar.then(|| {
        let mut b = menubar::MenuBar::new(menubar::create_window(), cfg.tray_icons, cfg.ai_usage, cfg.battery_percent);
        b.set_solid_option(cfg.menu_bar_solid);
        b.set_reduce_motion(cfg.reduce_motion);
        b
    });
    if cfg.menu_bar && cfg.ai_usage {
        ai_usage::start(cfg.claude_limit_5h, cfg.claude_usage_oauth, || {});
    }
    let want_widgets = cfg.desktop_widgets;
    let want_switcher = cfg.app_switcher;
    let started = [cfg.menu_bar, want_widgets, want_switcher, cfg.claude_usage_oauth];
    let home=display::dock_monitor(config::DockEdge::parse(&cfg.dock_position));
    let mut app = App { dock: Dock::new(hwnd, cfg, home), secondary: Vec::new(), genie, bar, fly: None, win: None, win_widgets: false, fullscreen: false, fs_window: None, bar_away: false, explorer_pid: taskbar::explorer_pid(), desktop_pending:false, started };
    app.apply_genie_timing();
    if app.dock.config().launchpad_style == "classic" {
        flyout::warm_backdrop(); // only the full-screen Launchpad draws over it (~8 MB at 1080p)
    }
    if let Some(b) = app.bar.as_mut() {
        b.start(); // reserve the top strip before the dock measures the work area
    }
    app.dock.start();
    app.reconcile_displays();
    if want_widgets {
        widgets::reduce_motion(app.dock.cfg.reduce_motion);
        widgets::start(); // after the bar and dock reserved their strips, so the work area is final
    }
    if want_switcher {
        switcher::set_backtick(app.dock.config().alt_backtick);
        switcher::start();
    }
    // Hover previews belong to Dock, independently of Alt+Tab.
    fan::start();
    picker::start();
    winkey::set(app.dock.cfg.win_spotlight||app.dock.cfg.win_launchpad);
    snow::sync(app.dock.config());

    hang::watch(hwnd);
    support::start();
    update::start(app.dock.cfg.update_check);
    stage::set_sidebar(app.dock.cfg.stage_sidebar);
    dock::quick::startup(&mut app.dock);
    if app.dock.cfg.quick.trigger==0 && (app.dock.cfg.stage_manager || std::env::args_os().any(|a|a=="--stage")) {
        stage::startup();
        app.dock.cfg.stage_manager=stage::enabled();
        app.update_fullscreen();
    }
    if std::env::args_os().any(|a|a=="--quick-editor") {
        app.open_settings();
        if let Some(w)=app.win.as_mut().filter(|_|!app.win_widgets){
            w.quick_editor(dock::quick::editor_slots(&mut app.dock));
        }
    }else if std::env::args_os().any(|a| a == "--settings") {
        app.open_settings();
    }
    if let Some(g) = app.genie.as_mut() {
        g.start();
    }
    let hooks: Vec<HWINEVENTHOOK> = [EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MINIMIZESTART]
        .iter()
        .map(|&e| unsafe { SetWinEventHook(e, e, None, Some(on_win_event), 0, 0, WINEVENT_SKIPOWNPROCESS) })
        .collect();

    unsafe {
        if app.dock.cfg.spotlight_hotkey && !set_spotlight_hotkey(true){
            app.dock.cfg.spotlight_hotkey=false;
            if let Some(w)=app.win.as_mut().filter(|_|!app.win_widgets){w.sync_settings(&app.dock.cfg);}
        }
        // Optional target for Windows precision touchpad gesture mapping.
        use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey,MOD_CONTROL,MOD_ALT,MOD_NOREPEAT,VK_F3};
        let notices_key=RegisterHotKey(HWND::default(),3,MOD_CONTROL|MOD_ALT|MOD_NOREPEAT,b'N' as u32).is_ok();
        let overview_key=RegisterHotKey(HWND::default(),2,MOD_CONTROL|MOD_ALT|MOD_NOREPEAT,VK_F3.0 as u32).is_ok();
        let mut msg = MSG::default();
        let mut scans = Vec::new();
        'run: loop {
            let animating = desktop_slide::active() || app.genie.as_ref().is_some_and(|g|g.busy());
            widgets::window_motion(animating);
            // Run before blocking in GetMessage after the last animation frame.
            if app.desktop_pending && !animating && !app.genie.as_ref().is_some_and(|g|g.cover_armed()) {
                app.desktop_pending=false;
                app.keep_over_desktop(GetForegroundWindow());
            }
            if !scans.is_empty() && !animating {
                for source in scans.drain(..) {
                    if source == app.dock.hwnd || app.secondary.iter().any(|d| d.hwnd == source) {
                        push(Ev::Dock(source, DockEv::Refresh));
                    }
                }
            }
            if !app.awake() && EVENTS.with(|q|q.borrow().is_empty()) {
                // asleep: block until something happens
                hang::mark(hang::IDLE, 0, 0);
                if GetMessageW(&mut msg, HWND::default(), 0, 0).0 <= 0 {
                    break;
                }
                if msg.message == WM_HOTKEY {
                    if msg.wParam.0==1 {push(Ev::Spotlight);}
                    else if msg.wParam.0==winkey::SPOTLIGHT_TAP {
                        if app.dock.cfg.win_launchpad {push(Ev::WinApps)}
                        else if app.dock.cfg.win_spotlight {push(Ev::Spotlight)}
                    }
                    else if overview_key && msg.wParam.0==2 {overview::open();}
                    else if notices_key && msg.wParam.0==3 {push(Ev::Notices);}
                }
                hang::mark(hang::DISPATCH, msg.message, msg.hwnd.0 as isize);
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // Do not let a flood of window messages monopolize a display frame.
            // Never drop input or timer messages: resume the pump on the next frame.
            let pumping = animating.then(std::time::Instant::now);
            // Let a pending caption press prepare the overlay before draining
            // unrelated paint/timer messages. Keep the event order intact.
            while !EVENTS.with(|q|matches!(q.borrow().last(),Some(Ev::Genie(genie::GenieEv::Down(..)) | Ev::MinimizeStart(_))))
                && PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'run;
                }
                if msg.message == WM_HOTKEY {
                    if msg.wParam.0==1 {push(Ev::Spotlight);}
                    else if msg.wParam.0==winkey::SPOTLIGHT_TAP {
                        if app.dock.cfg.win_launchpad {push(Ev::WinApps)}
                        else if app.dock.cfg.win_spotlight {push(Ev::Spotlight)}
                    }
                    else if overview_key && msg.wParam.0==2 {overview::open();}
                    else if notices_key && msg.wParam.0==3 {push(Ev::Notices);}
                }
                hang::mark(hang::DISPATCH, msg.message, msg.hwnd.0 as isize);
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                if pumping.is_some_and(|t|t.elapsed().as_micros() >= 1800) { break; }
            }
            loop {
                let events: Vec<Ev> = EVENTS.with(|q| q.borrow_mut().drain(..).collect());
                if events.is_empty() {
                    break;
                }
                for e in events {
                    let busy = desktop_slide::active() || app.genie.as_ref().is_some_and(|g|g.busy());
                    // Defer shell enumeration until the entire animation burst ends.
                    if let Ev::Dock(source, DockEv::Refresh) = &e {
                        if busy {
                            if !scans.contains(source) { scans.push(*source); }
                            continue;
                        }
                    }
                    hang::event(ev_kind(&e));
                    hang::mark(hang::EVENT, ev_kind(&e), 0);
                    if !app.handle(e) {
                        break 'run;
                    }
                }
            }
            if app.desktop_pending && !desktop_slide::active() && !app.genie.as_ref().is_some_and(|g|g.busy() || g.cover_armed()) {
                app.desktop_pending=false;
                app.keep_over_desktop(GetForegroundWindow());
            }
            if app.awake() {
                let t0 = std::time::Instant::now();
                hang::mark(hang::FRAME, 0, 0);
                if app.dock.awake {
                    app.dock.frame();
                }
                for d in &mut app.secondary { if d.awake { d.frame(); } }
                // an opening or moving flyout steps with the screen too
                for f in [app.fly.as_mut(), app.win.as_mut()].into_iter().flatten() {
                    if f.animating() {
                        f.anim_tick();
                    }
                }
                if overview::opening(){overview::opening_frame(app.fullscreen || overview::awake() || app.genie.as_ref().is_some_and(|g|g.busy()));}
                if desktop_slide::active() {desktop_slide::frame(app.fullscreen || overview::awake());}
                overview::frame();
                let t1 = std::time::Instant::now();
                hang::mark(hang::GENIE, 0, 0);
                if let Some(g) = app.genie.as_mut() {
                    g.frame();
                }
                let t2 = std::time::Instant::now();
                hang::mark(hang::FLUSH, 0, 0);
                let _ = DwmFlush(); // pace to the compositor, one frame per refresh
                genie::loop_times((t1 - t0).as_secs_f64() * 1e3, t2.elapsed().as_secs_f64() * 1e3);
            }
        }
        notes::shutdown();
        desktop_slide::cancel();
        stage::off();
        overview::opening_frame(true);
        overview::close();
        for h in hooks {
            let _ = UnhookWinEvent(h);
        }
        if let Some(g) = app.genie.as_mut() {
            g.stop();
        }
        if let Some(b) = app.bar.as_mut() {
            b.shutdown();
        }
        for d in &mut app.secondary { destroy_dock(d); }
        dock::quick::stop();
        app.dock.shutdown();
        dropfiles::unregister(hwnd);
        taskbar::restore(false);
        let _ = DestroyWindow(hwnd);
    }
    // Our own clean-up is done (taskbar back, AppBars removed, config saved as it changed), so end here without the
    // DLL detach a return from main runs. On 25 Nov 2026 a quit for an update left this thread spinning at 100% of
    // a core in user mode after main returned, unkillable ("no running instance of the task") and holding the
    // mutex, so neither the update nor any later start could run until a reboot. ExitProcess kills the other
    // threads before DLL_PROCESS_DETACH, and a graphics driver's detach waiting on one of them is the usual way
    // that happens. Release the mutex first so a restart waiting on it starts at once.
    if let Some(Ok(m)) = _single {
        unsafe {
            let _ = windows::Win32::System::Threading::ReleaseMutex(m);
            let _ = windows::Win32::Foundation::CloseHandle(m);
        }
    }
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
}
