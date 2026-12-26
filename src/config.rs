//! Preview settings use %APPDATA%\MacDock-Preview-V2\config.json, separate from the installed app.

use serde_json::{json, Map, Value};

#[derive(Clone)]
pub struct Config {
    pub pinned: Vec<String>,
    pub icon_size: f64,
    pub windows_logo: bool,
    pub glass: [u8;5],
    pub magnify: f64,
    /// Gap between the dock and the screen edge it sits on, in DIPs (0: the plate touches the edge).
    pub dock_gap: f64,
    /// Which screen edge the dock sits on: "left", "bottom" or "right".
    pub dock_position: String,
    pub hide_taskbar: bool,
    pub menu_bar: bool,
    pub genie: bool,
    /// Put every app icon on a macOS-style squircle tile.
    pub icon_tiles: bool,
    /// Slide the dock away until the pointer touches the bottom edge (no space reserved for it).
    pub auto_hide: bool,
    pub hide_maximized: bool,
    /// Red unread badges from window titles and Action Center toasts.
    pub badges: bool,
    /// Host the notification-area icons behind a ^ item in the menu bar.
    pub tray_icons: bool,
    /// A maximized window under the menu bar turns the bar solid (dark or light by theme), as macOS does; off keeps
    /// the bar as it is over every window.
    pub menu_bar_solid: bool,
    /// Claude Code / Codex token burn and limits in the menu bar, read from their local logs.
    pub ai_usage: bool,
    /// Tokens per 5-hour Claude block that count as 100% (Claude Code logs no limit itself). None = no %.
    pub claude_limit_5h: Option<u64>,
    /// Ask Anthropic's usage endpoint (with Claude Code's own login) for Claude's real 5-hour / weekly limits.
    pub claude_usage_oauth: bool,
    /// Dock item key → image or exe the user picked as its icon (right-click → Change Icon…).
    pub icon_overrides: Map<String, Value>,
    /// Up to 3 apps that ran unpinned and quit, newest first, shown after a divider like macOS
    /// ({Key, Launch, Exe, Aumid, Name}).
    pub recent: Vec<Value>,
    pub show_recents: bool,
    /// Ask GitHub for a newer MacDock release at start and every 6 hours (nothing installs without a click).
    pub update_check: bool,
    /// Hovering an app with two or more windows fans their snapshots out above its icon.
    pub window_fan: bool,
    /// A tap of the Windows key opens Spotlight instead of Start.
    pub win_spotlight: bool,
    pub win_launchpad: bool,
    pub win_fullscreen: bool,
    pub dock_status:bool,
    pub music_controls:bool,
    pub right_actions:[bool;4],
    /// Alt+Space opens Spotlight. On by default as it always was; off leaves the key to launchers such as Flow Launcher.
    pub spotlight_hotkey: bool,
    /// Christmas touches (snow, festive dock dots, calendar countdown): "auto" (December only), "on", "off"
    pub seasonal: String,
    /// snow drifting through the menu bar while the Christmas theme is on
    pub snow: bool,
    pub precipitation: String,
    /// A Downloads folder item before the Trash; click lists the newest files.
    pub downloads_stack: bool,
    /// A Batteries tile before Downloads: the charge of wireless mice, keyboards and headsets (wireless.rs).
    pub dock_batteries: bool,
    /// The battery percentage next to the battery icon (off like macOS; still shown at 20% or less).
    pub battery_percent: bool,
    /// Show a dock on secondary monitors, in addition to the primary monitor.
    pub secondary_docks: bool,
    pub stage_manager: bool,
    pub quick: crate::dock::quick::Prefs,
    pub stage_sidebar: bool,
    /// macOS-style widgets on the desktop (clock, date, battery, system).
    pub desktop_widgets: bool,
    // the widget layout is its own "Widgets" object (widget_cfg.rs), written by the widget window
    /// macOS-style Alt+Tab: one icon per app in a frosted panel (replaces the Windows switcher).
    pub app_switcher: bool,
    /// Alt+Tab lists only the windows on the monitor it opens on (and the current virtual desktop always).
    pub switcher_this_screen: bool,
    /// Alt+Tab lists each window on its own (titled, in Z-order) instead of one icon per app.
    pub switcher_per_window: bool,
    /// Alt+` cycles through the windows of the app in front while the Alt+Tab switcher is on (Alt+Shift+` goes back).
    pub alt_backtick: bool,
    /// How long the Genie minimize takes, in ms (restoring takes a little less).
    pub genie_ms: f64,
    /// Multiplier on how fast icons grow and shrink under the pointer.
    pub magnify_speed: f64,
    /// How long a hidden dock lingers after the pointer leaves, in ms.
    pub hide_delay_ms: f64,
    /// Multiplier on how fast an auto-hiding dock slides in and out.
    pub hide_speed: f64,
    /// Snap instead of animating: magnification, auto-hide and a very short minimize.
    pub reduce_motion: bool,
    /// The dock's glass shows the app windows behind it, captured live (backdrop.rs). Off: the wallpaper only,
    /// for GPUs or drivers that struggle with window capture.
    pub live_glass: bool,
    /// An app's icon bounces while it starts, as on macOS (#18: some want it still).
    pub launch_bounce: bool,
    /// An app asking for attention (a new message) keeps bouncing until it is opened, instead of five times (#32).
    pub attention_repeat: bool,
    /// A colour laid over the dock's glass: "none" (clear, the default), "auto" (dark in Windows dark mode,
    /// light otherwise), "dark", "light" or "color" (dock_tint_color).
    pub dock_tint: String,
    /// For "color": blue, purple, pink, orange, green, or any "#RRGGBB".
    pub dock_tint_color: String,
    /// How strong the tint is, 0 to 1.
    pub dock_tint_strength: f64,
    /// Interface language: "auto" (follow Windows), "en", "id" or "zh-CN".
    pub language: String,
    pub interface_font: String,
    /// All apps: "apps" (the macOS 26 Apps window, the default) or "classic" (the full-screen Launchpad).
    pub launchpad_style: String,
    pub dock_hidden: bool,
    /// What hovering an app with several windows shows: "fan" (the hand of cards, the default) or "picker" (a row
    /// of live previews with titles and close buttons).
    pub window_preview: String,
    /// An app with two windows gets two running dots, with three or more three (off, the default: always one, as
    /// on macOS).
    pub window_dots: bool,
    /// Clicking the icon of the app in front goes to its next window when it has several (off, the default: the
    /// click minimizes them all, as it does for an app with one window).
    pub click_cycles: bool,
    /// The menu bar stays where it is, on top, while a full-screen app is in front (off, the default: it goes
    /// away with the dock until that app leaves). Exclusive full screen, which nothing can be drawn over, still
    /// sends it away.
    pub menu_bar_fullscreen: bool,
    /// Keys we don't know (written by a newer build) survive a save.
    extra: Map<String, Value>,
    // Each clone has its own last-successful view. Share the immutable bytes
    // until that clone writes, never the dirty state of a different editor.
    saved: std::cell::RefCell<Option<std::sync::Arc<Value>>>,
}

/// Allowed ranges (min, max) of the numeric settings.
pub const ICON_SIZE: (f64, f64) = (16.0, 128.0);
pub const MAGNIFY: (f64, f64) = (1.0, 3.0);
pub const GENIE_MS: (f64, f64) = (150.0, 1500.0);
pub const HIDE_DELAY_MS: (f64, f64) = (0.0, 2000.0);
pub const SPEED: (f64, f64) = (0.25, 4.0);
/// Settings slider range for the gap under the dock, in DIPs
pub const DOCK_GAP: (f64, f64) = (0.0, 24.0);

/// `DockPosition` values, in the order Settings shows them.
pub const POSITIONS: [&str; 3] = ["left", "bottom", "right"];

/// Screen edge the dock sits on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DockEdge {
    Left,
    Bottom,
    Right,
}

impl DockEdge {
    pub fn parse(s: &str) -> Self {
        match s {
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Bottom,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Bottom => "bottom",
            Self::Right => "right",
        }
    }

    /// Icons stack vertically on a side edge.
    pub fn vertical(self) -> bool {
        !matches!(self, Self::Bottom)
    }

    /// Which way magnification grows: left is +X, right is −X, bottom is −Y (up).
    pub fn cross_sign(self) -> f64 {
        match self {
            Self::Left => 1.0,
            Self::Right | Self::Bottom => -1.0,
        }
    }
}

/// Centers of items laid out along the dock, in DIPs from the start of the content.
pub fn along_centers(widths: &[f64], gap: f64) -> Vec<f64> {
    let mut x = 0.0;
    let mut out = Vec::with_capacity(widths.len());
    for &w in widths {
        out.push(x + w / 2.0);
        x += w + gap;
    }
    out
}

/// Cross-axis position of an icon's top-left (x on a side dock, y on the bottom).
/// `outer` is the plate edge that touches the screen side: the bottom, the left, or the right.
/// A larger icon stays on that edge and grows inward (`cross_sign`).
pub fn icon_cross(edge: DockEdge, outer: f64, pad: f64, size: f64, bounce: f64) -> f64 {
    match edge {
        DockEdge::Left => outer + pad + bounce,
        DockEdge::Right | DockEdge::Bottom => outer - pad - size - bounce,
    }
}

impl Config {
    /// Per-frame smoothing factor for a rate (1/s) scaled by a speed setting; 1 = jump there now.
    pub fn ease(&self, dt: f64, rate: f64, speed: f64) -> f64 {
        if self.reduce_motion {
            1.0
        } else {
            1.0 - (-dt * rate * speed).exp()
        }
    }

    /// Genie length in seconds for a minimize (false) or a restore (true).
    /// The Christmas theme is on now: always, never, or (auto) through December.
    pub fn festive(&self) -> bool {
        match self.seasonal.as_str() {
            "on" => true,
            "off" => false,
            _ => unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }.wMonth == 12,
        }
    }

    /// Resolved mode shared by all displays.
    pub fn snowing(&self) -> bool {
        !self.reduce_motion && crate::snow::snowing()
    }

    pub fn genie_secs(&self, _restore: bool) -> f64 {
        if self.reduce_motion { 0.15 } else { self.genie_ms / 1000.0 }
    }
}

pub fn dir() -> String {
    // A test build keeps to a folder of its own: Config::from_value saves a config that has no AppsInDock yet, so
    // a round-trip test would otherwise replace the config.json of whoever runs `cargo test`, and the dock they
    // have running would pick that up (seen.json, the logs and the widget notes live here too).
    if cfg!(test) {
        return std::env::temp_dir().join(format!("macdock-test-{}", std::process::id())).to_string_lossy().into_owned();
    }
    format!("{}\\MacDock-Preview-V2", std::env::var("APPDATA").unwrap_or_default())
}

pub fn path() -> String {
    format!("{}\\config.json", dir())
}

/// The dock's Apps item (macOS 26's Launchpad icon): opens the Apps window, or the full-screen Launchpad.
pub const APPS_ITEM: &str = "macdock:apps";

/// Values of DockTint, in the order Settings shows them.
pub const TINTS: [&str; 5] = ["none", "auto", "dark", "light", "color"];
/// Named DockTintColor values, in the order Settings shows them (macOS accent colours).
pub const TINT_COLORS: [(&str, (u8, u8, u8)); 5] =
    [("blue", (10, 132, 255)), ("purple", (191, 90, 242)), ("pink", (255, 55, 95)), ("orange", (255, 159, 10)), ("green", (48, 209, 88))];

#[cfg(test)]
mod tint_tests {
    use super::*;
    #[test]
    fn tint_defaults_clear_and_parses_colours() {
        let mut c = Config::default();
        assert_eq!(c.dock_tint_rgba(true), None, "clear glass by default, as in 0.7.0");
        c.dock_tint = "auto".into();
        assert_eq!(c.dock_tint_rgba(true), Some((36, 31, 28, 89)));
        assert_eq!(c.dock_tint_rgba(false), Some((249, 247, 245, 89)));
        c.dock_tint = "color".into();
        c.dock_tint_color = "#FF8000".into();
        c.dock_tint_strength = 1.0;
        assert_eq!(c.dock_tint_rgba(false), Some((255, 128, 0, 255)));
        c.dock_tint_strength = 0.0;
        assert_eq!(c.dock_tint_rgba(false), None);
        assert_eq!(tint_rgb("Purple"), Some((191, 90, 242)));
        assert_eq!(tint_rgb("#12345"), None);
        assert_eq!(tint_rgb("nope"), None);
        let v = Config::from_value(Some(serde_json::json!({"DockTint": "dark", "DockTintColor": "#00ff00", "DockTintStrength": 3.0, "AppsInDock": true}))).unwrap();
        assert_eq!((v.dock_tint.as_str(), v.dock_tint_color.as_str(), v.dock_tint_strength), ("dark", "#00ff00", 1.0));
        let back = Config::from_value(Some(v.to_value())).unwrap();
        assert_eq!(back.dock_tint, "dark");
    }
}

/// A DockTintColor as RGB: a name from TINT_COLORS or "#RRGGBB".
pub fn tint_rgb(s: &str) -> Option<(u8, u8, u8)> {
    if let Some(&(_, c)) = TINT_COLORS.iter().find(|(n, _)| n.eq_ignore_ascii_case(s)) {
        return Some(c);
    }
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some((p(0)?, p(2)?, p(4)?))
}

impl Config {
    /// The colour laid over the dock's glass (RGBA), or None for clear glass.
    pub fn dock_tint_rgba(&self, system_dark: bool) -> Option<(u8, u8, u8, u8)> {
        const DARK: (u8, u8, u8) = (36, 31, 28);
        const LIGHT: (u8, u8, u8) = (249, 247, 245);
        let rgb = match self.dock_tint.as_str() {
            "auto" => if system_dark { DARK } else { LIGHT },
            "dark" => DARK,
            "light" => LIGHT,
            "color" => tint_rgb(&self.dock_tint_color)?,
            _ => return None,
        };
        let a = (self.dock_tint_strength.clamp(0.0, 1.0) * 255.0).round() as u8;
        (a > 0).then_some((rgb.0, rgb.1, rgb.2, a))
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            pinned: [
                r"shell:AppsFolder\Microsoft.Windows.Explorer",
                APPS_ITEM,
                r"shell:AppsFolder\Chrome",
                r"shell:AppsFolder\Microsoft.OutlookForWindows_8wekyb3d8bbwe!Microsoft.OutlookforWindows",
                r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
                r"shell:AppsFolder\Microsoft.VisualStudioCode",
                r"shell:AppsFolder\com.squirrel.Discord.Discord",
                r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            icon_size: 38.0, windows_logo:false, glass:[50;5],
            magnify: 1.55,
            dock_gap: 5.0,
            dock_position: "bottom".into(),
            hide_taskbar: true,
            menu_bar: true,
            genie: true,
            icon_tiles: false,
            auto_hide: false,
            hide_maximized: false,
            badges: true,
            tray_icons: true,
            menu_bar_solid: false,
            ai_usage: false, // Local agent logs are opt-in.
            claude_limit_5h: None,
            claude_usage_oauth: false,
            icon_overrides: Map::new(),
            recent: Vec::new(),
            show_recents: true,
            update_check: false,
            window_fan: true,
            win_spotlight: false,
            win_launchpad:false,win_fullscreen:false,
            dock_status:false,
            music_controls:true,
            right_actions:[true;4],
            spotlight_hotkey: true, // as it has always been; Flow Launcher and the like can ask for the key off
            seasonal: "auto".into(),
            snow: true,
            precipitation: "weather".into(),
            downloads_stack: true,
            dock_batteries: true,
            desktop_widgets: true,
            app_switcher: true,
            switcher_this_screen: false, // opt in: existing multi-monitor setups keep the all-screens list
            switcher_per_window: false, // opt in: the one-icon-per-app list stays the default
            alt_backtick: true,
            battery_percent: false,
            secondary_docks: true,
            stage_manager: false,
            quick: Default::default(),
            stage_sidebar: false,
            genie_ms: 500.0,
            magnify_speed: 1.0,
            hide_delay_ms: 350.0,
            hide_speed: 1.0,
            reduce_motion: false,
            live_glass: true,
            launch_bounce: true,
            attention_repeat: false,
            dock_tint: "none".into(),
            dock_tint_color: "blue".into(),
            dock_tint_strength: 0.35,
            language: "auto".into(),
            interface_font: "auto".into(),
            launchpad_style: "apps".into(),
            // the window and full-screen options are opt in: an upgraded dock acts as it did until they are turned on
            dock_hidden: false,
            window_preview: "fan".into(),
            window_dots: false,
            click_cycles: false,
            menu_bar_fullscreen: false, // a full-screen video keeps the whole screen unless asked
            extra: Map::new(), saved: Default::default(),
        }
    }
}

fn checked_read(file: &str) -> std::io::Result<Option<Value>> {
    use std::io::{Error, ErrorKind};
    let text = match std::fs::read_to_string(file) {
        Ok(s) => s,
        Err(e) if e.kind()==ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let v:Value=serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    if !v.is_object(){return Err(Error::new(ErrorKind::InvalidData,"invalid configuration root"));}
    Ok(Some(v))
}

// Never fall back to truncating a live file, including on sharing violations.
fn replace(target:&str, value:&Value)->std::io::Result<()> {
    use std::io::Write;
    static SERIAL:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
    let seq=SERIAL.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
    let tmp=format!("{target}.{}.{seq}.tmp",std::process::id());
    let mut file=std::fs::OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    let result=(||{
        file.write_all(&serde_json::to_vec_pretty(value)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp,target)
    })();
    if result.is_err(){let _=std::fs::remove_file(tmp);}
    result
}

fn transaction(change:impl FnOnce(Option<&Value>)->Value)->std::io::Result<()> {
    static WRITER:std::sync::Mutex<()>=std::sync::Mutex::new(());
    let _guard=WRITER.lock().unwrap_or_else(|e|e.into_inner());
    std::fs::create_dir_all(dir())?;
    let file=path();
    let lock=std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(format!("{file}.lock"))?;
    lock.try_lock().map_err(std::io::Error::from)?;
    let old=checked_read(&file)?;
    let next=change(old.as_ref());
    if old.as_ref()==Some(&next){return Ok(());}
    if let Some(previous)=old {replace(&format!("{file}.bak"),&previous)?;}
    replace(&file,&next)
}

fn warn_storage(){
    #[cfg(not(test))]
    {
        use std::sync::atomic::{AtomicBool,Ordering};
        static WARNED:AtomicBool=AtomicBool::new(false);
        if WARNED.swap(true,Ordering::Relaxed){return;}
        let msg=match crate::i18n::lang(){
            crate::i18n::Lang::ZhCn=>"无法读写设置，改动可能未保存。请检查文件权限和内容。若文件损坏，请先备份原件，再从 config.json.bak 恢复。",
            crate::i18n::Lang::Id=>"Pengaturan tidak dapat dibaca atau disimpan. Periksa izin dan isi berkas. Cadangkan berkas yang rusak sebelum memulihkan config.json.bak.",
            _=>"Settings could not be read or saved. Check permissions and file contents. Back up damaged files before restoring config.json.bak.",
        };
        let text=format!("{msg}\n{}",path());
        let _=std::thread::Builder::new().name("settings-warning".into()).spawn(move||unsafe{
            use windows::Win32::UI::WindowsAndMessaging::*;
            MessageBoxW(None,windows::core::PCWSTR(crate::shell::wide(&text).as_ptr()),windows::core::w!("MacDock"),MB_OK|MB_ICONWARNING);
        });
    }
}

impl Config {
    fn clean_visuals(v: &mut Value) {
        if let Some(m) = v.as_object_mut() {
            if !m.contains_key("WinKeyFullscreen") && m.get("LaunchpadStyle").and_then(Value::as_str)==Some("classic")
                && m.get("WinKeyLaunchpad").and_then(Value::as_bool)==Some(true) && m.get("WinKeySpotlight").and_then(Value::as_bool)!=Some(true) {
                m.insert("WinKeyFullscreen".into(),Value::Bool(true));
            }
            for key in ["IconSize","Magnify","DockGap","IconTiles","IconOverrides",
                "InterfaceFont","LaunchpadStyle","DockTint","DockTintColor","DockTintStrength",
                "LiveGlass","DockLiquidGlass","Seasonal","GenieDuration","MagnifySpeed",
                "AutoHideSpeed","AutoHideDelay","BounceUntilOpened","WindowDots","WindowPreview",
                "MenuBarSolidWhenMaximized"] { m.remove(key); }
        }
    }

    pub fn load() -> Config {
        let mut v=match checked_read(&path()) {
            Ok(Some(v))=>v,
            Ok(None)=>{
                let mut c=Config::default();
                c.extra.insert("AppsInDock".into(),Value::Bool(true));
                if transaction(|old|old.cloned().unwrap_or_else(||c.cleaned())).is_err(){warn_storage();}
                c.remember();
                return c;
            }
            Err(_)=>{
                warn_storage();
                checked_read(&format!("{}.bak",path())).ok().flatten().unwrap_or_else(||json!({"AppsInDock":true}))
            }
        };
        Self::clean_visuals(&mut v);
        let c=Self::from_value(Some(v)).unwrap_or_default();
        c.remember();
        c
    }

    fn cleaned(&self)->Value {
        let mut v=self.to_value();
        Self::clean_visuals(&mut v);
        v
    }
    fn remember(&self){self.saved.replace(Some(std::sync::Arc::new(self.cleaned())));}

    fn from_value(value: Option<Value>) -> Option<Config> {
        let mut c = Config::default();
        let Some(Value::Object(mut v)) = value else { return None };
        let classic=v.get("LaunchpadStyle").and_then(|x|x.as_str())==Some("classic");
        let mut b = |k: &str, d: &mut bool| {
            if let Some(x) = v.remove(k).and_then(|x| x.as_bool()) {
                *d = x;
            }
        };
        b("HideTaskbar", &mut c.hide_taskbar);
        b("DockStatus",&mut c.dock_status);
        b("MusicControls",&mut c.music_controls);
        b("MenuBar", &mut c.menu_bar);
        b("Genie", &mut c.genie);
        b("IconTiles", &mut c.icon_tiles);
        b("AutoHide", &mut c.auto_hide);
        b("HideDockWhenMaximized", &mut c.hide_maximized);
        b("Badges", &mut c.badges);
        b("TrayIcons", &mut c.tray_icons);
        b("MenuBarSolidWhenMaximized", &mut c.menu_bar_solid);
        b("AiUsage", &mut c.ai_usage);
        b("ClaudeUsageOAuth", &mut c.claude_usage_oauth);
        b("ShowRecents", &mut c.show_recents);
        b("YunineUpdateCheck", &mut c.update_check); // Never inherit opt-in for a different repository.
        b("WindowFan", &mut c.window_fan);
        b("WinKeySpotlight", &mut c.win_spotlight);
        for (i,name) in ["RightDesktop","RightOverview","RightSnip","RightLock"].iter().enumerate(){b(name,&mut c.right_actions[i]);}
        b("WinKeyLaunchpad", &mut c.win_launchpad);
        c.win_launchpad &= !c.win_spotlight;
        c.win_fullscreen=c.win_launchpad && classic;
        b("WinKeyFullscreen",&mut c.win_fullscreen);
        b("SpotlightHotkey", &mut c.spotlight_hotkey);
        b("Snow", &mut c.snow);
        b("DownloadsStack", &mut c.downloads_stack);
        b("DockBatteries", &mut c.dock_batteries);
        b("BatteryPercent", &mut c.battery_percent);
        b("SecondaryDocks", &mut c.secondary_docks);
        b("StageManager", &mut c.stage_manager);
        b("StageSidebar", &mut c.stage_sidebar);
        b("DesktopWidgets", &mut c.desktop_widgets);
        b("AppSwitcher", &mut c.app_switcher);
        b("SwitcherThisScreen", &mut c.switcher_this_screen);
        b("SwitcherPerWindow", &mut c.switcher_per_window);
        b("AltBacktick", &mut c.alt_backtick);
        b("ReduceMotion", &mut c.reduce_motion);
        // "DockLiquidGlass" is the name people guessed for it (#12); LiveGlass wins when both are there
        b("DockLiquidGlass", &mut c.live_glass);
        b("LiveGlass", &mut c.live_glass);
        b("LaunchBounce", &mut c.launch_bounce);
        b("BounceUntilOpened", &mut c.attention_repeat);
        b("WindowsLogo",&mut c.windows_logo);
        b("DockHidden", &mut c.dock_hidden);
        b("WindowDots", &mut c.window_dots);
        b("ClickCycles", &mut c.click_cycles);
        b("MenuBarFullscreen", &mut c.menu_bar_fullscreen);
        c.precipitation = v.remove("Precipitation").and_then(|v| v.as_str().map(String::from))
            .filter(|s| matches!(s.as_str(), "weather" | "rain" | "snow" | "off"))
            .unwrap_or_else(|| if c.snow { "weather".into() } else { "off".into() });
        if let Some(s) = v.remove("Seasonal").and_then(|x| x.as_str().map(String::from)) {
            if ["auto", "on", "off"].contains(&s.as_str()) {
                c.seasonal = s;
            }
        }
        let mut f = |k: &str, d: &mut f64, lo: f64, hi: f64| {
            if let Some(x) = v.remove(k).and_then(|x| x.as_f64()) {
                *d = x.clamp(lo, hi);
            }
        };
        f("GenieDuration", &mut c.genie_ms, GENIE_MS.0, GENIE_MS.1);
        f("MagnifySpeed", &mut c.magnify_speed, SPEED.0, SPEED.1);
        f("AutoHideDelay", &mut c.hide_delay_ms, HIDE_DELAY_MS.0, HIDE_DELAY_MS.1);
        f("AutoHideSpeed", &mut c.hide_speed, SPEED.0, SPEED.1);
        f("DockTintStrength", &mut c.dock_tint_strength, 0.0, 1.0);
        if let Some(Value::String(face)) = v.remove("InterfaceFont") {
            c.interface_font = face;
        }
        if let Some(l) = v.remove("Language").and_then(|x| x.as_str().map(String::from)) {
            if crate::i18n::LANGUAGES.iter().any(|&(code, _)| code == l) {
                c.language = l;
            }
        }
        if let Some(s) = v.remove("DockTint").and_then(|x| x.as_str().map(String::from)) {
            if TINTS.contains(&s.as_str()) {
                c.dock_tint = s;
            }
        }
        if let Some(s) = v.remove("DockTintColor").and_then(|x| x.as_str().map(String::from)) {
            if tint_rgb(&s).is_some() {
                c.dock_tint_color = s;
            }
        }
        if let Some(l) = v.remove("LaunchpadStyle").and_then(|x| x.as_str().map(String::from)) {
            if ["apps", "classic"].contains(&l.as_str()) {
                c.launchpad_style = l;
            }
        }
        if let Some(l) = v.remove("WindowPreview").and_then(|x| x.as_str().map(String::from)) {
            if ["picker", "fan"].contains(&l.as_str()) {
                c.window_preview = l;
            }
        }
        if let Some(l) = v.remove("DockPosition").and_then(|x| x.as_str().map(String::from)) {
            if POSITIONS.contains(&l.as_str()) {
                c.dock_position = l;
            }
        }
        if let Some(Value::Array(r)) = v.remove("Recent") {
            c.recent = r.into_iter().filter(|x| x["Key"].is_string() && crate::apps::recent_window(x)).take(3).collect();
        }
        c.claude_limit_5h = v.remove("ClaudeLimit5h").and_then(|x| x.as_u64()).filter(|x| *x > 0);
        if let Some(Value::Object(o)) = v.remove("IconOverrides") {
            c.icon_overrides = o;
        }
        if let Some(Value::Array(p)) = v.remove("Pinned") {
            c.pinned = p.iter().filter_map(|s| s.as_str().map(String::from)).collect();
        }
        if let Some(x) = v.remove("IconSize").and_then(|x| x.as_f64()) {
            c.icon_size = x.clamp(ICON_SIZE.0, ICON_SIZE.1);
        }
        if let Some(x) = v.remove("Magnify").and_then(|x| x.as_f64()) {
            c.magnify = x.clamp(MAGNIFY.0, MAGNIFY.1);
        }
        if let Some(x) = v.remove("DockBottomGap").and_then(|x| x.as_f64()) {
            c.dock_gap = x.round().clamp(DOCK_GAP.0, DOCK_GAP.1);
        }
        v.remove("FullscreenReveal");
        if let Some(size)=v.remove("DockSize").and_then(|v|v.as_f64()){c.icon_size=size.clamp(16.,128.);}
        if let Some(Ok(levels))=v.remove("GlassLevels").map(serde_json::from_value::<[u8;5]>){
            c.glass=levels.map(|x|x.min(100));
        }
        c.quick = crate::dock::quick::Prefs::read(v.remove("QuickSwitcher").unwrap_or_default());
        if c.quick.trigger != 0 { c.stage_manager = false; }
        c.extra = v;
        // docks set up before the Apps item existed get it once, after Finder (File Explorer) as on macOS;
        // removed later, it stays removed
        if !c.extra.contains_key("AppsInDock") {
            if !c.pinned.iter().any(|p| p == APPS_ITEM) {
                c.pinned.insert(c.pinned.len().min(1), APPS_ITEM.into());
            }
            c.extra.insert("AppsInDock".into(), Value::Bool(true));
            c.save();
        }
        Some(c)
    }

    /// A string setting this build has no field for (read-only, kept as it is on save).
    pub fn extra_str(&self, key: &str) -> Option<String> {
        self.extra.get(key).and_then(|v| v.as_str()).map(String::from)
    }

    fn to_value(&self) -> Value {
        let mut m = self.extra.clone();
        let fields = json!({
            "Pinned": self.pinned,
            "IconSize": self.icon_size, "DockSize": self.icon_size, "WindowsLogo":self.windows_logo,"GlassLevels":self.glass,
            "Magnify": self.magnify,
            "HideTaskbar": self.hide_taskbar,
            "MenuBar": self.menu_bar,
            "Genie": self.genie,
            "IconTiles": self.icon_tiles,
            "AutoHide": self.auto_hide,
            "HideDockWhenMaximized": self.hide_maximized,
            "Badges": self.badges,
            "TrayIcons": self.tray_icons,
            "AiUsage": self.ai_usage,
            "ClaudeLimit5h": self.claude_limit_5h,
            "ClaudeUsageOAuth": self.claude_usage_oauth,
            "IconOverrides": self.icon_overrides,
            "Recent": self.recent,
            "ShowRecents": self.show_recents,
            "YunineUpdateCheck": self.update_check,
            "WindowFan": self.window_fan,
            "WinKeySpotlight": self.win_spotlight,
            "DockStatus":self.dock_status,
            "WinKeyLaunchpad":self.win_launchpad,
            "WinKeyFullscreen":self.win_fullscreen,
            "RightDesktop":self.right_actions[0],
            "RightOverview":self.right_actions[1],
            "RightSnip":self.right_actions[2],
            "RightLock":self.right_actions[3],
            "SpotlightHotkey": self.spotlight_hotkey,
            "Seasonal": self.seasonal,
            "Snow": self.snow,
            "Precipitation": self.precipitation,
            "DownloadsStack": self.downloads_stack,
            "DockBatteries": self.dock_batteries,
            "BatteryPercent": self.battery_percent,
            "SecondaryDocks": self.secondary_docks,
            "StageManager": self.stage_manager,
            "QuickSwitcher": self.quick.json(),
            "StageSidebar": self.stage_sidebar,
            "DesktopWidgets": self.desktop_widgets,
            "AppSwitcher": self.app_switcher,
            "SwitcherThisScreen": self.switcher_this_screen,
            "SwitcherPerWindow": self.switcher_per_window,
            "AltBacktick": self.alt_backtick,
            "GenieDuration": self.genie_ms,
            "MagnifySpeed": self.magnify_speed,
            "AutoHideDelay": self.hide_delay_ms,
            "AutoHideSpeed": self.hide_speed,
            "ReduceMotion": self.reduce_motion,
            "LiveGlass": self.live_glass,
            "LaunchBounce": self.launch_bounce,
            "BounceUntilOpened": self.attention_repeat,
            "DockTint": self.dock_tint,
            "DockTintColor": self.dock_tint_color,
            "DockTintStrength": self.dock_tint_strength,
            "Language": self.language,
            "InterfaceFont": self.interface_font,
            "LaunchpadStyle": self.launchpad_style,
            "DockHidden": self.dock_hidden,
            "WindowPreview": self.window_preview,
            "WindowDots": self.window_dots,
            "ClickCycles": self.click_cycles,
            "MenuBarFullscreen": self.menu_bar_fullscreen,
        });
        if let Value::Object(f) = fields {
            m.extend(f);
        }
        // written apart: one more key in the json! above overflows the macro's recursion limit
        m.insert("DockBottomGap".into(), json!(self.dock_gap));
        m.insert("MusicControls".into(), json!(self.music_controls));
        m.insert("DockPosition".into(), json!(self.dock_position));
        m.insert("MenuBarSolidWhenMaximized".into(), json!(self.menu_bar_solid));
        Value::Object(m)
    }

    pub fn save(&self) {
        if self.try_save().is_err(){warn_storage();}
    }

    fn try_save(&self)->std::io::Result<()> {
        let view=self.cleaned();
        let base=self.saved.borrow().clone();
        transaction(|old|{
            let Some(old)=old else{return view.clone()};
            let mut next=old.clone();
            Self::clean_visuals(&mut next);
            let target=next.as_object_mut().unwrap();
            for (k,v) in view.as_object().unwrap() {
                if matches!(k.as_str(),"Widgets"|"WidgetItems"|"WidgetPosition"|"WidgetOffset"){continue;}
                if base.as_ref().is_some_and(|b|b.get(k)==Some(v)){continue;}
                target.insert(k.clone(),v.clone());
            }
            next
        })?;
        self.saved.replace(Some(std::sync::Arc::new(view)));
        Ok(())
    }
}

/// The Alt+Tab "this screen only" switch as it is on disk now (read per Alt+Tab, so it applies at once).
pub fn switcher_this_screen() -> bool {
    read_disk().and_then(|v| v.get("SwitcherThisScreen").and_then(Value::as_bool)).unwrap_or(Config::default().switcher_this_screen)
}

/// The Alt+Tab "one entry per window" switch as it is on disk now (read per Alt+Tab, so it applies at once).
pub fn switcher_per_window() -> bool {
    read_disk().and_then(|v| v.get("SwitcherPerWindow").and_then(Value::as_bool)).unwrap_or(Config::default().switcher_per_window)
}

/// config.json as it is on disk now.
pub fn read_disk() -> Option<Value> {
    std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')).ok())
}

/// Set one top-level key in config.json, leaving the rest as it is on disk.
pub fn save_key(key: &str, value: Value) {
    if transaction(|old|{
        let mut disk=old.cloned().unwrap_or_else(||Config::default().cleaned());
        disk[key]=value;
        disk
    }).is_err(){warn_storage();}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore="run alone in a test process, uses a PID-specific temporary configuration"]
    fn config_recovery_and_interleaved_saves() {
        use std::fs;
        fs::create_dir_all(dir()).unwrap();
        let file=path();
        assert!(file.contains("macdock-test-"));
        fs::write(&file,r#"{"AppsInDock":true,"WinKeyLaunchpad":true,"LaunchpadStyle":"classic","Future":{"x":1}}"#).unwrap();
        let mut first=Config::load();
        assert!(first.win_fullscreen);
        let mut second=first.clone();
        first.pinned=vec!["new.exe".into()];
        first.try_save().unwrap();
        second.auto_hide=!second.auto_hide;
        save_key("WidgetPosition",json!([34,56]));
        second.try_save().unwrap();
        let saved=read_disk().unwrap();
        assert_eq!(saved["WidgetPosition"],json!([34,56]));
        assert_eq!(saved["Pinned"],json!(["new.exe"]));
        assert_eq!(saved["Future"]["x"],1);
        assert_eq!(saved["WinKeyFullscreen"],true);
        assert_eq!(Config::load().auto_hide,second.auto_hide);
        let backup=fs::read(format!("{file}.bak")).unwrap();
        for bad in ["{broken","null","[]",""] {
            fs::write(&file,bad).unwrap();
            let cfg=Config::load();
            assert!(cfg.try_save().is_err());
            save_key("Widgets",json!([]));
            assert_eq!(fs::read_to_string(&file).unwrap(),bad);
            assert_eq!(fs::read(format!("{file}.bak")).unwrap(),backup);
        }
        fs::write(&file,serde_json::to_vec(&saved).unwrap()).unwrap();
        let mut c=Config::load();
        c.win_fullscreen=false;
        let mut perm=fs::metadata(&file).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&file,perm.clone()).unwrap();
        let failed=c.try_save().is_err();
        perm.set_readonly(false);
        fs::set_permissions(&file,perm).unwrap();
        assert!(failed);
        assert_eq!(read_disk().unwrap(),saved);
        c.try_save().unwrap();
        assert!(!Config::load().win_fullscreen);
    }

    #[test]
    fn fullscreen_migration_precedes_cleanup() {
        for (launch,spot,explicit,result) in [(true,false,None,true),(true,true,None,false),
            (false,false,None,false),(true,false,Some(false),false)] {
            let mut v=json!({"AppsInDock":true,"WinKeyLaunchpad":launch,"WinKeySpotlight":spot,"LaunchpadStyle":"classic"});
            if let Some(b)=explicit {v["WinKeyFullscreen"]=json!(b);}
            Config::clean_visuals(&mut v);
            assert!(v.get("LaunchpadStyle").is_none());
            assert_eq!(Config::from_value(Some(v)).unwrap().win_fullscreen,result);
        }
    }

    #[test]
    #[ignore="requires exclusive temporary test config"]
    fn dock_edge_disk_cycle(){
        let mut c=Config::default();
        for pos in ["left","right","bottom"]{
            c.dock_position=pos.into();
            c.save();
            assert_eq!(Config::load().dock_position,pos);
        }
    }

    #[test]
    fn ai_usage_is_opt_in_and_preserves_the_users_choice() {
        let fresh = Config::default();
        assert!(!fresh.ai_usage && !fresh.claude_usage_oauth);
        assert_eq!(fresh.to_value()["AiUsage"], Value::Bool(false));
        for settings in [
            json!({"AppsInDock": true}),
            json!({"AppsInDock": true, "AiUsage": null}),
            json!({"AppsInDock": true, "AiUsage": "true"}),
        ] {
            assert!(!Config::from_value(Some(settings)).unwrap().ai_usage);
        }
        for on in [false, true] {
            let cfg = Config::from_value(Some(json!({"AppsInDock": true, "AiUsage": on}))).unwrap();
            assert_eq!(cfg.ai_usage, on);
            let reloaded = Config::from_value(Some(cfg.to_value())).unwrap();
            assert_eq!(reloaded.ai_usage, on);
            assert!(!reloaded.claude_usage_oauth);
        }
    }

    #[test]
    fn spotlight_hotkey_and_alt_backtick_round_trip() {
        // a config from before these settings keeps Alt+Space and Alt+` on, as they were or as the feature's default
        let old = Config::from_value(Some(json!({ "AppsInDock": true }))).unwrap();
        assert!(old.spotlight_hotkey && old.alt_backtick);
        let saved = old.to_value();
        assert_eq!(saved["SpotlightHotkey"], Value::Bool(true));
        assert_eq!(saved["AltBacktick"], Value::Bool(true));

        let off = Config::from_value(Some(json!({ "SpotlightHotkey": false, "AltBacktick": false, "AppsInDock": true }))).unwrap();
        assert!(!off.spotlight_hotkey && !off.alt_backtick);
        let again = Config::from_value(Some(off.to_value())).unwrap();
        assert!(!again.spotlight_hotkey && !again.alt_backtick);
    }

    #[test]
    fn win_key_mode_upgrades_and_persists(){
        let mut c=Config::from_value(Some(json!({"AppsInDock":true,"WinKeyLaunchpad":true,"LaunchpadStyle":"classic"}))).unwrap();
        assert!(c.win_fullscreen&&c.win_launchpad);
        c.win_fullscreen=false;
        let c=Config::from_value(Some(c.to_value())).unwrap();
        assert!(!c.win_fullscreen&&c.win_launchpad);
    }
    #[test]
    fn feedback_settings_preserve_existing_wheel(){
        let mut c=Config::from_value(Some(json!({"AppsInDock":true,"MenuBar":false,"WinKeySpotlight":true,
            "QuickSwitcher":{"trigger":2,"apps":["","C:/apps/one.exe"]}}))).unwrap();
        assert!(c.win_spotlight&&!c.win_launchpad&&!c.dock_status);
        assert_eq!(c.right_actions,[true;4]);
        assert!(c.music_controls);
        c.music_controls=false;
        c.dock_status=true;c.right_actions=[false,true,true,false];
        let read=Config::from_value(Some(c.to_value())).unwrap();
        assert!(read.dock_status&&!read.menu_bar&&read.win_spotlight);
        assert_eq!(read.right_actions,c.right_actions);
        assert!(!read.music_controls);
        assert_eq!(read.quick.trigger,2);
        assert_eq!(read.to_value()["QuickSwitcher"]["apps"][1],"C:/apps/one.exe");
    }

    #[test]
    fn quick_switcher_excludes_stage_and_keeps_empty_slots() {
        let cfg=Config::from_value(Some(json!({"AppsInDock":true,"StageManager":true,
            "QuickSwitcher":{"trigger":2,"apps":["","C:/apps/one.exe"]}}))).unwrap();
        assert!(!cfg.stage_manager);
        assert_eq!(cfg.quick.trigger,2);
        assert_eq!(cfg.to_value()["QuickSwitcher"]["apps"][1],"C:/apps/one.exe");
        assert_eq!(Config::default().quick.trigger,0);
    }

    #[test]
    fn old_recents_drop_staged_update_but_keep_installed_app() {
        let c = Config::from_value(Some(json!({
            "AppsInDock": true,
            "Recent": [
                {"Key":"run:temp","Launch":r"C:\Users\Test\AppData\Local\antigravity-updater\pending\Antigravity-x64.exe"},
                {"Key":"run:app","Launch":r"C:\Programs\antigravity\Antigravity.exe"}
            ]
        }))).unwrap();
        assert_eq!(c.recent.len(), 1);
        assert_eq!(c.recent[0]["Key"], "run:app");
    }

    #[test]
    fn window_and_fullscreen_settings_default_off_and_round_trip() {
        // a config written before these existed (every 0.8.0 one) gets the defaults, which keep the dock as it was,
        // and keeps everything else
        let old = Config::from_value(Some(json!({ "AutoHide": true, "IconSize": 48.0, "AppsInDock": true }))).unwrap();
        assert!(!old.dock_hidden && !old.window_dots && !old.click_cycles && !old.menu_bar_fullscreen);
        assert_eq!(old.window_preview, "fan");
        assert!(old.auto_hide);
        assert!(!old.hide_maximized);
        assert_eq!(old.icon_size, 48.0);
        let saved = old.to_value();
        assert_eq!(saved["DockHidden"], Value::Bool(false));
        assert_eq!(saved["WindowDots"], Value::Bool(false));
        assert_eq!(saved["ClickCycles"], Value::Bool(false));
        assert_eq!(saved["MenuBarFullscreen"], Value::Bool(false));
        assert_eq!(saved["WindowPreview"], Value::String("fan".into()));

        // each one turned on survives a save and a load
        let set = Config::from_value(Some(json!({
            "DockHidden": true, "WindowPreview": "picker", "WindowDots": true, "ClickCycles": true,
            "MenuBarFullscreen": true, "AppsInDock": true,
        }))).unwrap();
        assert!(set.dock_hidden && set.window_dots && set.click_cycles && set.menu_bar_fullscreen);
        assert_eq!(set.window_preview, "picker");
        let again = Config::from_value(Some(set.to_value())).unwrap();
        assert!(again.dock_hidden && again.window_dots && again.click_cycles && again.menu_bar_fullscreen);
        assert_eq!(again.window_preview, "picker");
        // a value this build does not know falls back to the default instead of breaking the hover
        let odd = Config::from_value(Some(json!({ "WindowPreview": "grid", "AppsInDock": true }))).unwrap();
        assert_eq!(odd.window_preview, "fan");
    }

    #[test]
    fn tests_never_write_the_real_config() {
        let real = format!("{}\\MacDock", std::env::var("APPDATA").unwrap_or_default()).to_ascii_lowercase();
        assert!(!dir().to_ascii_lowercase().starts_with(&real));
        assert!(path().starts_with(&dir()));
    }

    #[test]
    fn interface_font_round_trips() {
        let mut cfg = Config::default();
        assert_eq!(cfg.interface_font, "auto");
        cfg.interface_font = "测试字体".into();
        assert_eq!(Config::from_value(Some(cfg.to_value())).unwrap().interface_font, "测试字体");
    }

    #[test]
    fn language_choices_round_trip() {
        for &(code, _) in crate::i18n::LANGUAGES {
            let mut cfg = Config::default();
            cfg.language = code.into();
            assert_eq!(Config::from_value(Some(cfg.to_value())).unwrap().language, code);
        }
    }

    #[test]
    fn fork_updates_require_separate_consent(){
        let mut value=Config::default().to_value();
        value["AppsInDock"]=Value::Bool(true);
        value["UpdateCheck"]=Value::Bool(true);
        assert!(!Config::from_value(Some(value.clone())).unwrap().update_check);
        value["YunineUpdateCheck"]=Value::Bool(true);
        let cfg=Config::from_value(Some(value)).unwrap();
        assert!(cfg.update_check && cfg.to_value()["YunineUpdateCheck"]==true);
    }
    #[test]
    fn stage_is_opt_in_and_survives_clean_save(){
        assert!(!Config::default().stage_manager);
        for on in [true,false]{
            let mut c=Config::default();
            c.stage_manager=on; c.stage_sidebar=on;
            let mut v=c.to_value();
            v["AppsInDock"]=Value::Bool(true);
            Config::clean_visuals(&mut v);
            let saved=Config::from_value(Some(v)).unwrap();
            assert_eq!((saved.stage_manager,saved.stage_sidebar),(on,on));
        }
    }
    #[test]
    fn secondary_docks_default_true_and_round_trip() {
        let default = Config::default();
        assert!(default.secondary_docks);
        assert_eq!(default.to_value()["SecondaryDocks"], Value::Bool(true));

        let parsed = Config::from_value(Some(json!({ "SecondaryDocks": false, "AppsInDock": true }))).unwrap();
        assert!(!parsed.secondary_docks);
        let legacy = Config::from_value(Some(json!({ "MenuBar": true, "AppsInDock": true }))).unwrap();
        assert!(legacy.secondary_docks);
        assert_eq!(Config::from_value(Some(json!({ "SecondaryDocks": "false", "AppsInDock": true }))).unwrap().secondary_docks, true);
        let legacy_saved = legacy.to_value();
        assert_eq!(legacy_saved["SecondaryDocks"], Value::Bool(true));
    }

    #[test]
    fn menu_bar_solid_is_off_by_default_and_saved_under_its_name() {
        assert!(!Config::default().menu_bar_solid);
        let on = Config::from_value(Some(json!({ "MenuBarSolidWhenMaximized": true, "AppsInDock": true }))).unwrap();
        assert!(on.menu_bar_solid);
        assert_eq!(on.to_value()["MenuBarSolidWhenMaximized"], Value::Bool(true));
    }

    #[test]
    fn dock_position_round_trips_and_unknown_falls_back() {
        assert_eq!(Config::default().dock_position, "bottom");
        assert_eq!(DockEdge::parse("bottom").as_str(), "bottom");
        assert_eq!(Config::default().to_value()["DockPosition"], Value::String("bottom".into()));
        for pos in ["left", "bottom", "right"] {
            let parsed = Config::from_value(Some(json!({ "DockPosition": pos, "AppsInDock": true }))).unwrap();
            assert_eq!(parsed.dock_position, pos);
            let mut disk=parsed.to_value();
            Config::clean_visuals(&mut disk);
            let again = Config::from_value(Some(disk)).unwrap();
            assert_eq!(again.dock_position, pos);
        }
        let odd = Config::from_value(Some(json!({ "DockPosition": "top", "AppsInDock": true }))).unwrap();
        assert_eq!(odd.dock_position, "bottom");
        let legacy = Config::from_value(Some(json!({ "IconSize": 40.0, "AppsInDock": true }))).unwrap();
        assert_eq!(legacy.dock_position, "bottom");
        assert_eq!(legacy.icon_size, 40.0);
    }

    #[test]
    fn cross_axis_grows_inward() {
        assert_eq!(DockEdge::Left.cross_sign(), 1.0);
        assert_eq!(DockEdge::Right.cross_sign(), -1.0);
        assert_eq!(DockEdge::Bottom.cross_sign(), -1.0);
        assert!(DockEdge::Left.vertical() && DockEdge::Right.vertical() && !DockEdge::Bottom.vertical());
        assert_eq!(along_centers(&[40.0, 40.0], 8.0), vec![20.0, 68.0]);
        // a bigger icon stays on the screen edge and extends inward
        let left_small = icon_cross(DockEdge::Left, 6.0, 8.0, 40.0, 0.0);
        let left_big = icon_cross(DockEdge::Left, 6.0, 8.0, 70.0, 0.0);
        assert_eq!(left_small, left_big);
        assert!(left_big + 70.0 > left_small + 40.0);
        let right_small = icon_cross(DockEdge::Right, 200.0, 8.0, 40.0, 0.0);
        let right_big = icon_cross(DockEdge::Right, 200.0, 8.0, 70.0, 0.0);
        assert!(right_big < right_small);
        assert!((right_big + 70.0 - (200.0 - 8.0)).abs() < 0.01);
        let bottom_small = icon_cross(DockEdge::Bottom, 800.0, 8.0, 40.0, 0.0);
        let bottom_big = icon_cross(DockEdge::Bottom, 800.0, 8.0, 70.0, 0.0);
        assert!(bottom_big < bottom_small);
    }

    #[test]
    fn live_glass_default_on_and_takes_the_guessed_name() {
        assert!(Config::default().live_glass);
        let off = Config::from_value(Some(json!({ "LiveGlass": false, "AppsInDock": true }))).unwrap();
        assert!(!off.live_glass);
        // #12 wrote "DockLiquidGlass": it now works, and is saved back under the real name
        let guessed = Config::from_value(Some(json!({ "DockLiquidGlass": false, "AppsInDock": true }))).unwrap();
        assert!(!guessed.live_glass);
        let saved = guessed.to_value();
        assert_eq!(saved["LiveGlass"], Value::Bool(false));
        assert!(saved.get("DockLiquidGlass").is_none());
        let both = Config::from_value(Some(json!({ "DockLiquidGlass": false, "LiveGlass": true, "AppsInDock": true }))).unwrap();
        assert!(both.live_glass);
    }
}

#[test]
fn migration_keeps_dock_accessible() {
    for legacy in [false,true] {
        let mut v=json!({"FullscreenReveal":legacy,"AppsInDock":true,"IconSize":92});
        Config::clean_visuals(&mut v);
        let mut c=Config::from_value(Some(v)).unwrap();
        assert!(!c.dock_hidden);
        assert_eq!(c.icon_size,38.);
        c.dock_hidden=true;c.auto_hide=true;c.hide_maximized=true;c.windows_logo=true;c.icon_size=66.;c.glass=[10,25,55,65,98];
        let mut next=c.to_value();
        Config::clean_visuals(&mut next);
        let again=Config::from_value(Some(next)).unwrap();
        assert!(again.dock_hidden && again.auto_hide && again.hide_maximized && again.windows_logo);
        assert_eq!(again.glass,c.glass);
        assert_eq!(again.icon_size,c.icon_size);
        c.dock_gap=19.;
        assert_eq!(Config::from_value(Some(c.cleaned())).unwrap().dock_gap,19.);
    }
}
#[test]
fn clean_preset_preserves_features() {
    let mut v = json!({"FullscreenReveal":true,"IconSize":90,"IconTiles":true,"Magnify":2,"DockGap":25,
        "IconOverrides":{"test":"icon.png"},"Precipitation":"rain","AutoHide":true,"AppsInDock":true});
    Config::clean_visuals(&mut v);
    let c = Config::from_value(Some(v)).unwrap();
    assert_eq!((c.icon_size,c.magnify,c.dock_gap),(38.,1.55,5.));
    assert!(!c.dock_hidden);
    assert!(c.auto_hide && !c.icon_tiles && c.icon_overrides.is_empty());
    assert_eq!(c.precipitation,"rain");
}
